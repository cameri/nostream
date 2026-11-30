//! The REQ/COUNT filter parser: `nostream_core::filter::validate_filter`.
//!
//! Invariants, on every input with no early return:
//!
//! - no input panics: `validate_filter` is total, and libFuzzer's own report is the assertion;
//! - an accepted filter's `ids` and `authors` entries are 4..=64 lowercase-hex characters —
//!   the prefix rule `validate_prefixes` enforces
//!   (`crates/nostream-core/src/filter.rs:362-410`);
//! - an accepted filter's tag keys are `#` followed by exactly one ASCII letter — the
//!   unknown-key arm and `is_generic_tag_query` refuse everything else
//!   (`crates/nostream-core/src/filter.rs:179-187`, `:281-285`);
//! - a refusal carries at least one issue: an empty `Err` would be an accepted filter the
//!   caller cannot distinguish from a bug.
//!
//! Bytes that are not JSON become a JSON string, so the parser is still called — and a string
//! is refused at the non-object arm, the same one `null` takes (`filter.rs:252-257`), with one
//! issue at `path: ""`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|data: &[u8]| {
    let value = serde_json::from_slice::<Value>(data)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(data).into_owned()));

    match nostream_core::filter::validate_filter(&value) {
        Ok(filter) => {
            for prefix in filter.ids.iter().chain(filter.authors.iter()).flatten() {
                assert!(
                    (4..=64).contains(&prefix.len())
                        && prefix
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')),
                    "accepted prefix {prefix:?}"
                );
            }

            for key in filter.tags.keys() {
                assert!(
                    key.len() == 2
                        && key.as_bytes()[0] == b'#'
                        && key.as_bytes()[1].is_ascii_alphabetic(),
                    "accepted tag key {key:?}"
                );
            }
        }
        Err(issues) => assert!(!issues.is_empty(), "a refusal with no issue: {value}"),
    }
});
