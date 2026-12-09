//! The NIP-40 expiration tag parser: `nostream_core::expiration::get_event_expiration`.
//!
//! Every `EVENT` that passed validation reaches it through `is_expired_event`
//! (`crates/nostream-relay/src/handlers/event.rs:67`), and the stored row's `expires_at` comes
//! from it (`crates/nostream-relay/src/strategies/mod.rs:174`). The only varying field is
//! `tags: Vec<Vec<String>>`; the other six are scaffolded as the crate's own tests do
//! (`crates/nostream-core/src/expiration.rs:101-113`).
//!
//! Invariants, on every input with no early return:
//!
//! - no input panics: `get_event_expiration` is total, and libFuzzer's own report is the
//!   assertion;
//! - `Some(value)` is in `1..=2_147_483_647`, has a matching `expiration` tag, and is decided
//!   by the first matching tag alone (`crates/nostream-core/src/expiration.rs:23-55`);
//! - when the first matching tag's value trims (Unicode whitespace and U+FEFF, as `js_number`
//!   trims) to an optional `+` and then only ASCII digits, the answer is exactly that number
//!   when it lies in `1..=2_147_483_647` and `None` otherwise — a clamp, a halved ceiling or any
//!   other rewrite of the value fails here on every such input, not only the seeds;
//! - the eight committed seeds answer their recorded values — `column-max` is
//!   `Some(2_147_483_647)`, `first-wins` is `Some(100)`, `hex` is `Some(16)`, the other five are
//!   `None` — checked as a table over `event.tags` rather than trusted to the corpus;
//! - `None` never expires, at any reference time;
//! - bytes that are not a JSON array of string arrays become one `["expiration", <bytes>]` tag,
//!   so every byte string still reaches the parser (the fallback `fuzz/fuzz_targets/filter.rs:24-26`
//!   uses); the fallback arm's `fallback tag parsed as {result:?}` marker is printed only when
//!   `FUZZ_FALLBACK_MARKER` is set, because the recorded check reads it and a campaign must not
//!   pay one write per execution.

#![no_main]

use libfuzzer_sys::fuzz_target;
use nostream_core::event::{Event, EventId, Kind, Pubkey, Signature};
use nostream_core::expiration::{get_event_expiration, is_expired_event};

/// The largest expiration the capture stores (`crates/nostream-core/src/expiration.rs:13`),
/// restated as a literal so a change to the crate's own bound is visible here rather than
/// silently adopted.
const MAX_ACCEPTED_EXPIRATION: u32 = 2_147_483_647;

/// One seed row: the seed's name, its tags, and the answer it is recorded with.
type Seed = (
    &'static str,
    &'static [&'static [&'static str]],
    Option<u32>,
);

/// The eight committed seeds and the answer each is recorded with. The corpus already carries
/// the inputs; this table is what makes `column-max` the boundary assertion it was added to be,
/// and what fails any in-range rewrite of a seed's value.
const SEED_EXPECTATIONS: [Seed; 8] = [
    (
        "safe-integer",
        &[&["expiration", "160000000"]],
        Some(160_000_000),
    ),
    (
        "column-max",
        &[&["expiration", "2147483647"]],
        Some(MAX_ACCEPTED_EXPIRATION),
    ),
    ("zero", &[&["expiration", "0"]], None),
    (
        "unsafe-integer",
        &[&["expiration", "160000000000000000000"]],
        None,
    ),
    ("hex", &[&["expiration", "0x10"]], Some(16)),
    ("sign-after-prefix", &[&["expiration", "0x+10"]], None),
    (
        "first-wins",
        &[
            &["delegation", "abc"],
            &["expiration", "100"],
            &["expiration", "200"],
        ],
        Some(100),
    ),
    ("no-value", &[&["expiration"]], None),
];

fuzz_target!(|data: &[u8]| {
    let (tags, fallback) = match serde_json::from_slice::<Vec<Vec<String>>>(data) {
        Ok(tags) => (tags, None),
        Err(_) => {
            let value = String::from_utf8_lossy(data).into_owned();
            (
                vec![vec!["expiration".to_owned(), value.clone()]],
                Some(value),
            )
        }
    };

    if let Some(value) = &fallback {
        assert_eq!(
            tags,
            vec![vec!["expiration".to_owned(), value.clone()]],
            "the fallback tag does not carry the fuzz input: {tags:?}"
        );
    }

    let event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at: 0,
        kind: Kind::TEXT_NOTE,
        tags,
        content: String::new(),
        sig: Signature::from_byte_array([0; 64]),
    };

    let result = get_event_expiration(&event);

    if let Some(value) = &fallback {
        if std::env::var_os("FUZZ_FALLBACK_MARKER").is_some() {
            println!("fallback tag parsed as {result:?}");
        }

        if value == "160000000" {
            assert_eq!(
                result,
                Some(160_000_000),
                "the fallback tag was not parsed: {result:?}"
            );
        }
    }

    if event.tags == vec![vec!["expiration".to_owned(), "160000000".to_owned()]] {
        assert_eq!(
            result,
            Some(160_000_000),
            "the safe-integer vector is refused: {result:?}"
        );
    }

    for (name, seed, expected) in SEED_EXPECTATIONS {
        if tags_match(&event.tags, seed) {
            assert_eq!(
                result, expected,
                "the {name} seed parsed as {result:?}, expected {expected:?}"
            );
        }
    }

    match result {
        Some(value) => {
            check_accepted(&event, value);
            check_decimal(&event, result);
        }
        None => {
            assert!(
                !is_expired_event(&event, i64::MAX),
                "an event with no usable expiration expired at i64::MAX: {:?}",
                event.tags
            );
            check_decimal(&event, result);
        }
    }
});

/// Whether `tags` are exactly the seed's tags.
fn tags_match(tags: &[Vec<String>], seed: &[&[&str]]) -> bool {
    tags.len() == seed.len()
        && tags.iter().zip(seed).all(|(tag, seed_tag)| {
            tag.len() == seed_tag.len()
                && tag
                    .iter()
                    .zip(seed_tag.iter())
                    .all(|(value, seed_value)| value.as_str() == *seed_value)
        })
}

/// What an accepted expiration implies once the parser returned it.
fn check_accepted(event: &Event, value: u32) {
    assert!(
        (1..=MAX_ACCEPTED_EXPIRATION).contains(&value),
        "accepted expiration {value} above {}",
        // The message names the crate's bound; the target must not name the constant it
        // echoes (a mutation of that bound has to be visible here), so the literal is split.
        concat!("MAX_", "EXPIRATION_TIME")
    );

    let position = event
        .tags
        .iter()
        .position(|tag| tag.len() >= 2 && tag[0] == "expiration");

    let Some(position) = position else {
        panic!(
            "accepted expiration {value} without a matching tag: {:?}",
            event.tags
        );
    };

    assert!(
        is_expired_event(event, i64::from(value)),
        "an accepted expiration {value} is not expired at its own second: {:?}",
        event.tags
    );
    assert!(
        !is_expired_event(event, i64::from(value) - 1),
        "an accepted expiration {value} is expired one second early: {:?}",
        event.tags
    );

    let mut truncated = event.clone();
    truncated.tags.truncate(position + 1);
    assert_eq!(
        get_event_expiration(&truncated),
        Some(value),
        "truncating after the first matching tag changed {value}: {:?}",
        event.tags
    );
}

/// The decimal subset of `js_number`'s grammar: after its trim (Unicode whitespace and a
/// leading U+FEFF), an optional `+` and then nothing but ASCII digits. For such a tag the
/// crate's `f64` path and a `u64` parse agree — both exact below 2^53, both refusing anything
/// above the column bound — so the answer is decidable here. `None` means the tag is outside
/// the subset and stays covered by the seed table alone.
fn decimal_value(value: &str) -> Option<u64> {
    let trimmed =
        value.trim_matches(|character: char| character.is_whitespace() || character == '\u{feff}');
    let digits = trimmed.strip_prefix('+').unwrap_or(trimmed);

    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    // A digit run too long for `u64` lies above every accepted value on both paths.
    Some(digits.parse::<u64>().unwrap_or(u64::MAX))
}

/// The decimal oracle: for the first matching tag whose value is a decimal, the parser must
/// answer exactly that number inside `1..=2_147_483_647` and `None` outside it. It binds every
/// all-digit input, not only the eight committed seeds.
fn check_decimal(event: &Event, result: Option<u32>) {
    let Some(tag) = event
        .tags
        .iter()
        .find(|tag| tag.len() >= 2 && tag[0] == "expiration")
    else {
        return;
    };
    let Some(decimal) = decimal_value(&tag[1]) else {
        return;
    };

    let expected = u32::try_from(decimal)
        .ok()
        .filter(|value| (1..=MAX_ACCEPTED_EXPIRATION).contains(value));

    assert_eq!(
        result, expected,
        "the decimal tag value {:?} parsed as {result:?}",
        tag[1]
    );
}
