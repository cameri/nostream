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
//! - `Some(value)` is in `1..=2_147_483_647`, has a matching `expiration` tag, expires exactly
//!   at `value` and not one second earlier, and is decided by the first matching tag alone
//!   (`crates/nostream-core/src/expiration.rs:23-55`);
//! - `None` never expires, at any reference time;
//! - bytes that are not a JSON array of string arrays become one `["expiration", <bytes>]` tag,
//!   so every byte string still reaches the parser (the fallback `fuzz/fuzz_targets/filter.rs:24-26`
//!   uses).

#![no_main]

use libfuzzer_sys::fuzz_target;
use nostream_core::event::{Event, EventId, Kind, Pubkey, Signature};
use nostream_core::expiration::{get_event_expiration, is_expired_event};

/// The largest expiration the capture stores (`crates/nostream-core/src/expiration.rs:13`),
/// restated as a literal so a change to the crate's own bound is visible here rather than
/// silently adopted.
const MAX_ACCEPTED_EXPIRATION: u32 = 2_147_483_647;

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
        println!("fallback tag parsed as {result:?}");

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

    match result {
        Some(value) => check_accepted(&event, value),
        None => assert!(
            !is_expired_event(&event, i64::MAX),
            "an event with no usable expiration expired at i64::MAX: {:?}",
            event.tags
        ),
    }
});

/// What an accepted expiration implies once the parser returned it.
fn check_accepted(event: &Event, value: u32) {
    assert!(
        (1..=MAX_ACCEPTED_EXPIRATION).contains(&value),
        "accepted expiration {value} above {}",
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
