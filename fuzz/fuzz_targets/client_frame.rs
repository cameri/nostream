//! The NIP-01 client frame parser: `nostream_core::messages::decode`.
//!
//! Invariants, on every input with no early return:
//!
//! - no input panics: `decode` is total, and libFuzzer's own report is the assertion;
//! - an accepted `Subscribe`/`Count` carries a subscription id of `1..=256` UTF-16 code units and
//!   `1..=10` filters — the bounds `decode_request` enforces
//!   (`crates/nostream-core/src/messages.rs:465-506`), so a change that lets a 257-unit id or
//!   an eleventh filter through is a finding here.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);

    match nostream_core::messages::decode(&text) {
        Ok(nostream_core::messages::ClientMessage::Subscribe(message)) => {
            check(&message.subscription_id, message.filters.len());
        }
        Ok(nostream_core::messages::ClientMessage::Count(message)) => {
            check(&message.subscription_id, message.filters.len());
        }
        _ => {}
    }
});

/// The bounds a REQ/COUNT frame's parts must satisfy once `decode` accepted it.
fn check(subscription_id: &str, filters: usize) {
    let length = subscription_id.encode_utf16().count();

    assert!(
        (1..=256).contains(&length),
        "accepted subscription id of {length} UTF-16 code units: {subscription_id:?}"
    );
    assert!(
        (1..=10).contains(&filters),
        "accepted {filters} filters in one frame"
    );
}
