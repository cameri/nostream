//! NIP-77 wire messages and the server-side frame values.
//!
//! The reconciliation engine is [`crate::negentropy`]; this module holds the four NIP-77
//! message payloads that cross the wire (`NEG-OPEN`, `NEG-MSG`, `NEG-CLOSE`, `NEG-ERR`) and
//! the client-side `NEG-OPEN` encoder. The request session state machine is the relay's
//! (`nostream_relay::negentropy_sessions`), which drives the engine with these values.

use crate::error::{CoreError, MessageError};
use crate::filter::Filter;

/// The payload bytes of one NIP-77 frame are hex-encoded with no separators.
pub fn decode_negentropy_hex(value: &str) -> Option<Vec<u8>> {
    if value.is_empty()
        || !value.len().is_multiple_of(2)
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }

    hex::decode(value).ok()
}

/// `["NEG-OPEN", <subscription id>, <filter>, <hex-encoded initial negentropy message>]`
/// (`src/@types/messages.ts` `NegOpenMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegOpenMessage {
    pub subscription_id: String,
    pub filter: Filter,
    /// Decoded bytes of the client's initial negentropy message.
    pub initial_message: Vec<u8>,
}

/// `["NEG-MSG", <subscription id>, <hex-encoded negentropy message>]`. Sent in both
/// directions (`src/@types/messages.ts` `NegMsgMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegMsgMessage {
    pub subscription_id: String,
    pub message: Vec<u8>,
}

/// `["NEG-CLOSE", <subscription id>]` (`src/@types/messages.ts` `NegCloseMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegCloseMessage {
    pub subscription_id: String,
}

/// `["NEG-ERR", <subscription id>, <reason>, <max records>?]`
/// (`src/@types/messages.ts` `NegErrMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegErrMessage {
    pub subscription_id: String,
    pub message: String,
    /// Present on `blocked:` replies, carrying the record cap the reason names.
    pub max_records: Option<u64>,
}

/// Encodes a `NEG-OPEN` message as its wire array. The subscription id and filter are
/// serialized by `serde_json`; the initial message is lowercase hex.
pub fn encode_neg_open(message: &NegOpenMessage) -> Result<String, CoreError> {
    let filter = serde_json::to_value(&message.filter).map_err(|error| {
        CoreError::InvalidMessage(MessageError::NegOpenEncoding {
            message: error.to_string(),
        })
    })?;

    serde_json::to_string(&(
        "NEG-OPEN",
        &message.subscription_id,
        filter,
        hex::encode(&message.initial_message),
    ))
    .map_err(|error| {
        CoreError::InvalidMessage(MessageError::NegOpenEncoding {
            message: error.to_string(),
        })
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::filter::Filter;

    #[test]
    fn neg_open_encodes_the_schema_array() {
        let message = NegOpenMessage {
            subscription_id: "sync1".to_owned(),
            filter: Filter {
                kinds: Some(vec![crate::Kind(1)]),
                ..Filter::default()
            },
            initial_message: vec![0x61, 0x00],
        };

        let text = encode_neg_open(&message).expect("the frame encodes");

        assert!(text.starts_with(r#"["NEG-OPEN","sync1",{"#), "{text}");
        assert!(text.ends_with(r#"},"6100"]"#), "{text}");
    }

    #[test]
    fn negentropy_hex_accepts_even_mixed_case_digits() {
        assert_eq!(
            decode_negentropy_hex("61Ab00"),
            Some(vec![0x61, 0xab, 0x00])
        );
        for invalid in ["", "6", "zz", "61 00"] {
            assert_eq!(decode_negentropy_hex(invalid), None, "{invalid:?}");
        }
    }
}
