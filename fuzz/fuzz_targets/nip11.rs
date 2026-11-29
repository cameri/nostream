//! The NIP-11 generator: `nostream_relay::nip11::parse_relay_pubkey` and
//! `nostream_relay::nip11::document`.
//!
//! The module's only byte-shaped entry is `parse_relay_pubkey` — the place an operator-written
//! `info.pubkey`/`info.self` becomes key material. `document` is a struct literal over typed
//! `Settings`, so it is fuzzed as a panic harness over settings derived from the same bytes.
//!
//! Invariants, on every input with no early return:
//!
//! - `parse_relay_pubkey` answers `Ok(Some(key))` only for 64 hex characters or an `npub1…`
//!   form, and the key round-trips through its own hex rendering;
//! - it answers `Ok(None)` for exactly `None`, `""`, and a string that is neither 64 hex nor
//!   `npub1…`; and `Err` only for an `npub1…` that does not decode, so a 64-hex string never
//!   errors (`crates/nostream-relay/src/nip11.rs:196-218`);
//! - `document` does not panic and serialises to JSON for settings derived from the input, and
//!   when adaptive proof-of-work is enabled the advertised `min_pow_difficulty` lies in
//!   `[floorBits, ceilingBits]` — `required_difficulty` at the zero rate
//!   (`crates/nostream-relay/src/nip11.rs:266`, `crates/nostream-core/src/adaptive_pow.rs:88-92`).

#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use serde_yaml::Value;

/// The version argument; the document tests its own caller's pin, so any constant will do.
const VERSION: &str = "0.0.0-fuzz";

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let value = (!text.is_empty()).then(|| text.as_ref());
    let parsed = nostream_relay::nip11::parse_relay_pubkey(value);
    let relay_pubkey = match &parsed {
        Ok(key) => *key,
        Err(_) => None,
    };

    check_outcome(&text, &parsed);

    // Every input still reaches `document`: the user's document is merged over the shipped
    // defaults, and a document that does not fit the typed schema leaves the defaults in place.
    let defaults = shipped_defaults();
    let user = serde_yaml::from_slice::<Value>(data).unwrap_or(Value::Null);
    let merged = nostream_config::merge(defaults, &user);
    let settings = nostream_config::fit(&merged, defaults).unwrap_or_else(|_| shipped_settings().clone());

    let document = nostream_relay::nip11::document(&settings, VERSION, relay_pubkey);

    assert!(
        serde_json::to_value(&document).is_ok(),
        "the document did not serialise: {document:?}"
    );

    if let Some(pow) = settings
        .limits
        .as_ref()
        .and_then(|limits| limits.event.as_ref())
        .and_then(|event| event.pow.as_ref())
        .filter(|pow| pow.enabled)
    {
        // `validate_document` refuses `floorBits > ceilingBits`, so settings the relay
        // actually loads always carry the interval; `fit` alone does not validate, and a fuzz
        // input can reach `document` with an interval it never accepts.
        if pow.floor_bits <= pow.ceiling_bits {
            match document.limitation.min_pow_difficulty {
                Some(difficulty) => assert!(
                    (u64::from(pow.floor_bits)..=u64::from(pow.ceiling_bits))
                        .contains(&difficulty),
                    "min_pow_difficulty {difficulty} outside [{}, {}]",
                    pow.floor_bits,
                    pow.ceiling_bits
                ),
                None => assert_eq!(
                    pow.floor_bits, 0,
                    "an enabled floor of {} bits advertised no difficulty",
                    pow.floor_bits
                ),
            }
        }
    }
});

/// The three outcomes of `parse_relay_pubkey`, each asserted against the input that produced it.
fn check_outcome(
    text: &str,
    parsed: &Result<Option<nostream_core::Pubkey>, nostream_relay::RelayError>,
) {
    let hex_key = text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let npub_form = text.to_lowercase().starts_with("npub1");

    match parsed {
        Ok(Some(key)) => {
            assert!(hex_key || npub_form, "accepted a key from {text:?}");

            let round_trip = nostream_relay::nip11::parse_relay_pubkey(Some(&key.to_string()));

            assert!(
                matches!(&round_trip, Ok(Some(again)) if again == key),
                "the accepted key {key} does not round-trip: {round_trip:?}"
            );
        }
        Ok(None) => assert!(!hex_key && !npub_form, "refused the key-shaped {text:?}"),
        Err(_) => assert!(
            npub_form && !hex_key,
            "errored on {text:?}, which is not a malformed npub"
        ),
    }
}

/// The shipped `resources/default-settings.yaml`, parsed once per process.
static DEFAULT_DOCUMENT: LazyLock<Value> = LazyLock::new(|| {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../resources/default-settings.yaml");
    let raw = std::fs::read_to_string(&path).expect("the shipped defaults are readable");
    serde_yaml::from_str(&raw).expect("the shipped defaults are YAML")
});

fn shipped_defaults() -> &'static Value {
    &DEFAULT_DOCUMENT
}

/// The shipped defaults as typed settings, parsed once per process.
static SHIPPED_SETTINGS: LazyLock<nostream_config::Settings> = LazyLock::new(|| {
    let document = shipped_defaults();
    nostream_config::fit(document, document).expect("the shipped defaults fit their schema")
});

fn shipped_settings() -> &'static nostream_config::Settings {
    &SHIPPED_SETTINGS
}
