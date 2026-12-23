//! NIP-19: the bech32 forms a human types where a hex value belongs.
//!
//! Mirrors `fromBech32` (`src/utils/transform.ts`) and the one caller the CLI has for it:
//! `parseRelayPubkey` (`src/utils/nip43-invites.ts:29-47`) accepts an `npub1…` where a settings
//! file holds `info.self`, so an operator may write either form. Only the public key is decoded
//! here; `nsec`/`note`/`nprofile` are the relay's to add when a caller needs them, and adding one
//! without a caller would be a decoder nobody has exercised.

use crate::error::{CoreError, MessageError};

/// The 32 bytes a NIP-19 `npub` encodes.
///
/// A `bech32` failure, a foreign human-readable part and a payload of the wrong length are one
/// answer on purpose: the caller has one message for all three (`info.self npub did not decode to
/// a 32-byte pubkey`), and a caller that needs to tell them apart does not exist.
pub fn decode_npub(value: &str) -> Result<[u8; 32], CoreError> {
    let (hrp, data) = bech32::decode(value).map_err(|source| {
        CoreError::InvalidMessage(MessageError::Nip19NotBech32 {
            value: value.to_owned(),
            source: Box::new(source),
        })
    })?;

    if !hrp.as_str().eq_ignore_ascii_case("npub") {
        return Err(CoreError::InvalidMessage(MessageError::Nip19NotNpub {
            value: value.to_owned(),
            hrp: hrp.as_str().to_owned(),
        }));
    }

    data.try_into().map_err(|data: Vec<u8>| {
        CoreError::InvalidMessage(MessageError::Nip19WrongLength {
            value: value.to_owned(),
            actual: data.len(),
        })
    })
}

/// Decodes one `npub1…` to its lowercase hex form, the spelling the capture stores.
pub fn decode_npub_hex(value: &str) -> Result<String, CoreError> {
    Ok(hex::encode(decode_npub(value)?))
}

/// Encodes one lowercase hex pubkey as its `npub1…` form, the inverse of [`decode_npub_hex`].
pub fn encode_npub(pubkey_hex: &str) -> Result<String, CoreError> {
    let bytes: [u8; 32] = hex::decode(pubkey_hex)
        .map_err(|source| {
            CoreError::InvalidMessage(MessageError::Nip19NotHex {
                value: pubkey_hex.to_owned(),
                source,
            })
        })?
        .try_into()
        .map_err(|bytes: Vec<u8>| {
            CoreError::InvalidMessage(MessageError::Nip19WrongLength {
                value: pubkey_hex.to_owned(),
                actual: bytes.len(),
            })
        })?;
    let hrp = bech32::Hrp::parse("npub").map_err(|source| {
        CoreError::InvalidMessage(MessageError::Nip19Prefix {
            source: Box::new(source),
        })
    })?;

    bech32::encode::<bech32::Bech32>(hrp, &bytes).map_err(|source| {
        CoreError::InvalidMessage(MessageError::Nip19Encode {
            source: Box::new(source),
        })
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// The fixture pair the CLI's criterion names (`test/unit/utils/nip43-invites.spec.ts:29,75-89`).
    const NPUB: &str = "npub1yt5qf5nw694k3k6jt8ncgj0fdk4463jv3arshk37kxnsgeljc7fsmhwffw";
    const HEX: &str = "22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793";

    #[test]
    fn an_npub_decodes_to_its_hex_form() {
        assert_eq!(decode_npub_hex(NPUB).expect("the fixture decodes"), HEX);
    }

    #[test]
    fn the_hex_form_round_trips_through_bech32() {
        let bytes = decode_npub(NPUB).expect("the fixture decodes");
        let encoded =
            bech32::encode::<bech32::Bech32>(bech32::Hrp::parse("npub").expect("a hrp"), &bytes)
                .expect("the bytes encode");
        assert_eq!(encoded, NPUB);
    }

    #[test]
    fn an_npub_encodes_and_decodes() {
        let npub = encode_npub(HEX).expect("the fixture encodes");
        assert_eq!(npub, NPUB);
        assert_eq!(
            decode_npub_hex(&npub).expect("the npub decodes"),
            HEX,
            "the encoded form decodes back to the original hex"
        );
        assert!(matches!(
            encode_npub("not-hex"),
            Err(CoreError::InvalidMessage(MessageError::Nip19NotHex { .. }))
        ));
    }

    #[test]
    fn a_malformed_npub_is_refused() {
        for value in ["npub1invalid", "not-bech32"] {
            assert!(matches!(
                decode_npub(value),
                Err(CoreError::InvalidMessage(
                    MessageError::Nip19NotBech32 { .. }
                ))
            ));
        }
    }

    #[test]
    fn a_payload_of_the_wrong_length_is_refused() {
        let short = bech32::encode::<bech32::Bech32>(
            bech32::Hrp::parse("npub").expect("a hrp"),
            &[1u8; 16],
        )
        .expect("the bytes encode");
        assert!(matches!(
            decode_npub(&short),
            Err(CoreError::InvalidMessage(MessageError::Nip19WrongLength {
                actual: 16,
                ..
            }))
        ));
    }

    #[test]
    fn another_prefix_is_refused() {
        let note = bech32::encode::<bech32::Bech32>(
            bech32::Hrp::parse("note").expect("a hrp"),
            &[2u8; 32],
        )
        .expect("the bytes encode");
        assert!(matches!(
            decode_npub(&note),
            Err(CoreError::InvalidMessage(MessageError::Nip19NotNpub { hrp, .. }))
                if hrp == "note"
        ));
    }
}
