//! Storage-specific conversions shared by both backends and the migration seam.

use chrono::{DateTime, Utc};
use nostream_core::Pubkey;

use crate::repositories::PeeringPaymentDirection;

#[cfg(any(feature = "lmdb", feature = "postgres"))]
pub(crate) use nostream_keys::i32_from_key;
pub(crate) use nostream_keys::i32_key;

/// The instant a row carries, truncated to the microsecond precision every PostgreSQL
/// `timestamp` column has, so a value written by either backend reads back the same.
pub(crate) fn micros(value: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp_micros(value.timestamp_micros()).unwrap_or(value)
}

/// The `peering_payments` identity key, `peer_pubkey ‖ direction`, in the byte form the
/// LMDB primary database and the migration cursor use.
pub(crate) fn peering_payment_key(pubkey: &Pubkey, direction: PeeringPaymentDirection) -> Vec<u8> {
    let mut key = Vec::with_capacity(33);
    key.extend_from_slice(pubkey.as_bytes());
    key.push(peering_direction_byte(direction));
    key
}

/// The inverse of [`peering_payment_key`], and `None` when the bytes are not a 33-byte
/// identity key with a known direction byte.
#[cfg(feature = "postgres")]
pub(crate) fn peering_payment_key_parts(bytes: &[u8]) -> Option<(Pubkey, PeeringPaymentDirection)> {
    let raw: [u8; 33] = bytes.try_into().ok()?;
    let mut pubkey = [0u8; 32];
    pubkey.copy_from_slice(&raw[..32]);
    let direction = match raw[32] {
        0 => PeeringPaymentDirection::Sell,
        1 => PeeringPaymentDirection::Buy,
        _ => return None,
    };
    Some((Pubkey::from_byte_array(pubkey), direction))
}

const fn peering_direction_byte(direction: PeeringPaymentDirection) -> u8 {
    match direction {
        PeeringPaymentDirection::Sell => 0,
        PeeringPaymentDirection::Buy => 1,
    }
}
