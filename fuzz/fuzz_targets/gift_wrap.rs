//! The kind-1059 gift-wrap payload validator: `nostream_core::nip44::validate_payload`.
//!
//! Every kind-1059 `EVENT` reaches the validator with no settings gate
//! (`crates/nostream-relay/src/strategies/gift_wrap.rs:82`), so its input is the event's
//! `content` and nothing else. A NIP-44 v2 payload is
//! `base64(0x02 || nonce[32] || ciphertext || mac[32])` (`crates/nostream-core/src/nip44.rs:1-6`).
//!
//! Invariants, on every input with no early return:
//!
//! - no input panics: `validate_payload` is total, and libFuzzer's own report is the assertion;
//! - `None` — "the format looks valid" — implies a base64 length in `132..=5_726_623_156`, a
//!   four-character multiple, the standard alphabet with at most two trailing `=`, a decoded
//!   length in `99..=4_294_967_367` (`len / 4 * 3` less the padding), and a decoded first byte
//!   of exactly `2` (`crates/nostream-core/src/nip44.rs:185-216`, `:50-60`, `:64`);
//! - `Some(reason)` is one of the five refusals the validator returns, and never the
//!   "unsupported encryption version 2" form (`nip44.rs:186-211`);
//! - a payload the harness constructs by encrypting its own input validates, and decrypts back
//!   to that input unchanged.

#![no_main]

use libfuzzer_sys::fuzz_target;
use nostream_core::nip44::{decrypt, encrypt, validate_payload};

/// The published vector (`crates/nostream-core/src/nip44.rs:373`).
const KNOWN_PAYLOAD: &str = "AgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABee0G5VSK0/9YypIObAtDKfYEAjD35uVkHyB0F4DwrcNaCXlCWZKaArsGrY6M9wnuTMxWfp1RTN9Xga8no+kF5Vsb";

/// The smallest base64 payload length the validator accepts
/// (`crates/nostream-core/src/nip44.rs:53`), restated as a literal so a change to the crate's
/// own bound is visible here rather than silently adopted.
const MIN_ACCEPTED_LENGTH: usize = 132;

/// The largest base64 payload length, the format's ceiling in whole base64 groups
/// (`crates/nostream-core/src/nip44.rs:57`), restated for the same reason.
const MAX_ACCEPTED_LENGTH: usize = 5_726_623_156;

/// The smallest decoded payload length the validator accepts
/// (`crates/nostream-core/src/nip44.rs:60`), restated for the same reason: a 132-character
/// payload with two trailing `=` decodes to `132 / 4 * 3 - 2`, which is 97.
const MIN_ACCEPTED_DATA_LENGTH: usize = 99;

/// The largest decoded payload length: version, nonce, padded plaintext and MAC at the format's
/// `u32` ceiling (`crates/nostream-core/src/nip44.rs:63-64`), restated.
const MAX_ACCEPTED_DATA_LENGTH: usize = 4_294_967_367;

/// The version byte this format writes and accepts (`crates/nostream-core/src/nip44.rs:50`).
const ACCEPTED_VERSION: u8 = 2;

/// The conversation key and per-message nonce the round trip encrypts and decrypts with; only
/// the round trip can observe them.
const CONVERSATION_KEY: [u8; 32] = [0x11; 32];
const NONCE: [u8; 32] = [0x22; 32];

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);

    let result = validate_payload(&text);

    if text == KNOWN_PAYLOAD {
        assert!(
            result.is_none(),
            "the published vector is refused: {}",
            result.as_deref().unwrap_or_default()
        );
    }

    match &result {
        None => check_accepted(&text),
        Some(reason) => check_refusal(reason),
    }

    round_trip(&text);
});

/// What an accepted payload must look like, checked from the payload alone because the fuzz
/// crate has no base64 dependency.
fn check_accepted(payload: &str) {
    assert!(
        (MIN_ACCEPTED_LENGTH..=MAX_ACCEPTED_LENGTH).contains(&payload.len()),
        "accepted payload of {} characters outside 132..=5_726_623_156: {payload:?}",
        payload.len()
    );
    assert!(
        payload.len().is_multiple_of(4),
        "accepted payload whose length is not a multiple of 4: {}",
        payload.len()
    );

    let body = payload.trim_end_matches('=');
    let padding = payload.len() - body.len();
    assert!(
        padding <= 2
            && body
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/'),
        "accepted payload outside the base64 alphabet: {payload:?}"
    );

    let decoded = payload.len() / 4 * 3 - padding;
    assert!(
        (MIN_ACCEPTED_DATA_LENGTH..=MAX_ACCEPTED_DATA_LENGTH).contains(&decoded),
        "accepted payload of {decoded} decoded bytes outside 99..=4_294_967_367: {payload:?}"
    );

    let first = base64_index(payload.as_bytes()[0]);
    let second = base64_index(payload.as_bytes()[1]);
    let version = (first << 2) | (second >> 4);

    assert!(
        version == ACCEPTED_VERSION,
        "accepted payload whose decoded version byte is {version}: {payload:?}"
    );
}

/// The standard alphabet's index of one byte; an accepted payload has only alphabet bytes.
fn base64_index(byte: u8) -> u8 {
    match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("accepted payload with a non-alphabet character: {byte:#04x}"),
    }
}

/// What a refusal may say: the four fixed reasons, or a version byte other than the accepted
/// one. The "unsupported encryption version 2" form would be a validator that accepts a payload
/// it also calls unsupported.
fn check_refusal(reason: &str) {
    let fixed = matches!(
        reason,
        "unsupported encryption version"
            | "invalid payload size"
            | "payload is not valid base64"
            | "invalid decoded payload size"
    );
    let versioned = reason
        .strip_prefix("unsupported encryption version ")
        .and_then(|byte| byte.parse::<u8>().ok())
        .is_some_and(|byte| byte != ACCEPTED_VERSION);

    assert!(
        fixed || versioned,
        "refused with a reason outside the validator's: {reason:?}"
    );
}

/// Encrypt the same input, require the validator to accept the result, and require the
/// plaintext back. `encrypt` refuses only an empty plaintext at these input lengths.
fn round_trip(text: &str) {
    let payload = match encrypt(text, &CONVERSATION_KEY, &NONCE) {
        Ok(payload) => payload,
        Err(error) => {
            assert!(
                text.is_empty(),
                "encrypt refused a non-empty plaintext: {error}"
            );
            return;
        }
    };

    let refused = validate_payload(&payload);
    assert!(
        refused.is_none(),
        "the round trip's payload is refused: {}",
        refused.as_deref().unwrap_or_default()
    );

    match decrypt(&payload, &CONVERSATION_KEY) {
        Ok(recovered) => assert_eq!(
            recovered, text,
            "the round trip changed the plaintext: {recovered:?} != {text:?}"
        ),
        Err(error) => panic!(
            "decrypt refused a payload produced from {} bytes: {error}",
            text.len()
        ),
    }
}
