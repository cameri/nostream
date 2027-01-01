//! Per-row encode and decode for the LMDB store: one format byte, the event's fixed header,
//! then `serde_json` of the row the seam already declares.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::encoding::{
    self, EVENT_HEADER_LEN, EventHeader, PEERING_PAYMENT_ROW_FORMAT_VERSION, ROW_FORMAT_VERSION,
};
use crate::error::StorageError;
use crate::repositories::{EventRecord, PeeringPayment, User};

/// One stored `users` row: the seam's [`User`] plus `tos_accepted_at`, which
/// `fromDBUser` omits from the read shape but a write still carries.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredUser {
    pub pubkey: nostream_core::Pubkey,
    pub is_admitted: bool,
    pub is_vanished: bool,
    pub balance: i64,
    pub tos_accepted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl StoredUser {
    /// A new row with the capture's column defaults.
    pub(crate) fn new(pubkey: nostream_core::Pubkey, now: DateTime<Utc>) -> Self {
        Self {
            pubkey,
            is_admitted: false,
            is_vanished: false,
            balance: 0,
            tos_accepted_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// The read shape the seam returns (`fromDBUser` drops `tos_accepted_at`).
    pub(crate) fn user(self) -> User {
        User {
            pubkey: self.pubkey,
            is_admitted: self.is_admitted,
            is_vanished: self.is_vanished,
            balance: self.balance,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// Encodes one value: the format byte, then the JSON document.
pub(crate) fn encode<T>(table: &'static str, row: &T) -> Result<Vec<u8>, StorageError>
where
    T: Serialize,
{
    encode_versioned(table, ROW_FORMAT_VERSION, row)
}

/// Encodes one value under an explicit format version.
fn encode_versioned<T>(table: &'static str, version: u8, row: &T) -> Result<Vec<u8>, StorageError>
where
    T: Serialize,
{
    let mut value = Vec::from([version]);
    value.extend(
        serde_json::to_vec(row).map_err(|error| StorageError::InvalidRow {
            table,
            column: "value",
            value: error.to_string(),
        })?,
    );
    Ok(value)
}

/// Decodes one value written by [`encode`].
pub(crate) fn decode<T>(table: &'static str, value: &[u8]) -> Result<T, StorageError>
where
    T: DeserializeOwned,
{
    decode_versions(table, value, &[ROW_FORMAT_VERSION])
}

/// Decodes one value accepting any of `accepted` format versions.
fn decode_versions<T>(table: &'static str, value: &[u8], accepted: &[u8]) -> Result<T, StorageError>
where
    T: DeserializeOwned,
{
    encoding::check_versions(table, value, accepted)?;
    serde_json::from_slice(&value[1..]).map_err(|error| StorageError::InvalidRow {
        table,
        column: "value",
        value: error.to_string(),
    })
}

/// Encodes a `peering_payments` row.
///
/// A row carrying settlement history uses format version 2 so an older writer refuses it
/// before saving a replacement without history. A row with empty history keeps version 1:
/// there is no history to lose if an older writer rewrites it, and older readers can still
/// inspect it.
pub(crate) fn encode_peering_payment(payment: &PeeringPayment) -> Result<Vec<u8>, StorageError> {
    let version = if payment.settled_invoice_ids.is_empty() {
        ROW_FORMAT_VERSION
    } else {
        PEERING_PAYMENT_ROW_FORMAT_VERSION
    };
    encode_versioned("peering_payments", version, payment)
}

/// Decodes a `peering_payments` row, reading the version-1 rows written before settlement
/// history existed as well as current version-2 rows.
pub(crate) fn decode_peering_payment(value: &[u8]) -> Result<PeeringPayment, StorageError> {
    decode_versions(
        "peering_payments",
        value,
        &[ROW_FORMAT_VERSION, PEERING_PAYMENT_ROW_FORMAT_VERSION],
    )
}

/// Encodes one event value: version byte, fixed header, JSON of the whole record.
pub(crate) fn encode_event(record: &EventRecord) -> Result<Vec<u8>, StorageError> {
    let kind = i32::try_from(record.event.kind.0).map_err(|_| StorageError::ValueOutOfRange {
        column: "event_kind",
        value: record.event.kind.0.to_string(),
    })?;
    let header = EventHeader {
        deleted: record.deleted_at.is_some(),
        created_at: record.event.created_at,
        kind,
        expires_at: record.expires_at,
        pubkey: *record.event.pubkey.as_bytes(),
    };
    let mut value = Vec::with_capacity(1 + EVENT_HEADER_LEN + 256);
    value.push(ROW_FORMAT_VERSION);
    value.extend_from_slice(&encoding::header_bytes(&header));
    value.extend(
        serde_json::to_vec(record).map_err(|error| StorageError::InvalidRow {
            table: "events",
            column: "value",
            value: error.to_string(),
        })?,
    );
    Ok(value)
}

/// Decodes one event value. `row_id` is backend-defined and this backend writes none.
pub(crate) fn decode_event(value: &[u8]) -> Result<EventRecord, StorageError> {
    #[cfg(test)]
    probes::decode();
    let body = encoding::body("events", value)?;
    let mut record: EventRecord =
        serde_json::from_slice(body).map_err(|error| StorageError::InvalidRow {
            table: "events",
            column: "value",
            value: error.to_string(),
        })?;
    record.row_id = None;
    Ok(record)
}

/// The body-decode counter the read tests assert on: every `serde_json` decode of an event body
/// passes through [`decode_event`], whatever reader asked for it.
///
/// The count is per thread, so a test reads its own read's decodes and not a sibling's write
/// path; the blocking-pool callers never assert on it.
#[cfg(test)]
pub(crate) mod probes {
    use std::cell::Cell;

    thread_local! {
        static DECODES: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn reset() {
        DECODES.with(|count| count.set(0));
    }

    pub(crate) fn decode() {
        DECODES.with(|count| count.set(count.get() + 1));
    }

    pub(crate) fn decodes() -> usize {
        DECODES.with(Cell::get)
    }
}

/// Decodes one event value's fixed header, without its JSON body.
pub(crate) fn event_header(value: &[u8]) -> Result<EventHeader, StorageError> {
    encoding::event_header("events", value)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use nostream_core::Event;

    fn event() -> Event {
        serde_json::from_value(serde_json::json!({
            "id": "0d684e8ec2431de586aa3cafbee2f6d308d19b28805e53deabcac3220e9136a5",
            "pubkey": "f43c1f9bff677b8f27b602725ea0ad51af221344f69a6b352a74991a4479bac3",
            "created_at": 1660407625i64,
            "kind": 3,
            "tags": [["p", "b34417513f66497d7b0e1a8406b6689ac32afb184027717e57d281ea19186315"]],
            "content": "hello",
            "sig": "ab".repeat(64)
        }))
        .expect("a wire event")
    }

    #[test]
    fn the_header_carries_the_live_state_without_decoding_the_body() {
        let mut record = EventRecord::from_event(&event()).with_expires_at(2_000_000_000);
        record.deleted_at = Some(DateTime::UNIX_EPOCH);
        let value = encode_event(&record).expect("an encoded event");
        let header = event_header(&value).expect("a header");
        assert!(header.deleted);
        assert_eq!(header.expires_at, Some(2_000_000_000));
        assert_eq!(header.created_at, 1_660_407_625);
        assert_eq!(header.kind, 3);
        assert_eq!(&header.pubkey, record.event.pubkey.as_bytes());
    }

    #[test]
    fn a_value_without_a_body_is_an_invalid_row() {
        let mut value = Vec::from([ROW_FORMAT_VERSION]);
        value.extend_from_slice(&[0u8; EVENT_HEADER_LEN]);
        let error = decode_event(&value).expect_err("no body");
        assert!(matches!(error, StorageError::InvalidRow { .. }));
    }

    #[test]
    fn a_tail_row_round_trips_behind_the_version_byte() {
        let user = StoredUser::new(event().pubkey, DateTime::UNIX_EPOCH);
        let value = encode("users", &user).expect("an encoded user");
        assert_eq!(value[0], ROW_FORMAT_VERSION);
        let decoded: StoredUser = decode("users", &value).expect("a decoded user");
        assert_eq!(decoded.pubkey, user.pubkey);
        assert!(!decoded.is_admitted);
    }

    #[test]
    fn a_bumped_version_is_refused_by_every_row_type() {
        let user = StoredUser::new(event().pubkey, DateTime::UNIX_EPOCH);
        let mut value = encode("users", &user).expect("an encoded user");
        value[0] = 2;
        let error = decode::<StoredUser>("users", &value).expect_err("version 2");
        match error {
            StorageError::InvalidRow { value, .. } => {
                assert_eq!(value, "unsupported format version 2");
            }
            other => panic!("expected InvalidRow, got {other:?}"),
        }
    }

    fn payment(history: Vec<String>) -> PeeringPayment {
        PeeringPayment {
            peer_pubkey: nostream_core::Pubkey::from_byte_array([7; 32]),
            direction: crate::repositories::PeeringPaymentDirection::Sell,
            status: crate::repositories::PeeringPaymentStatus::Active,
            current_invoice_id: None,
            renewal_invoice_id: None,
            period_start: Some(DateTime::UNIX_EPOCH),
            period_end: Some(DateTime::UNIX_EPOCH),
            term_amount_msats: Some(21_000),
            term_period_seconds: Some(2_592_000),
            last_settled_invoice_id: history.last().cloned(),
            last_settled_at: Some(DateTime::UNIX_EPOCH),
            last_checked_at: Some(DateTime::UNIX_EPOCH),
            last_error: None,
            created_at: DateTime::UNIX_EPOCH,
            updated_at: DateTime::UNIX_EPOCH,
            settled_invoice_ids: history,
        }
    }

    #[test]
    fn a_version_2_peering_payment_round_trips_and_the_format_1_decoder_refuses_it() {
        let row = payment(vec!["invoice-a".to_owned(), "invoice-b".to_owned()]);
        let value = encode_peering_payment(&row).expect("an encoded peering payment");
        assert_eq!(value[0], PEERING_PAYMENT_ROW_FORMAT_VERSION);
        assert_eq!(value[0], 2, "the format byte older builds refuse");
        assert_eq!(
            decode_peering_payment(&value).expect("the current decoder reads version 2"),
            row
        );

        // An older binary's decoder accepts only version 1: it refuses the value rather than
        // ignoring the history field and saving a replacement without it.
        let error = decode::<PeeringPayment>("peering_payments", &value)
            .expect_err("a merge-base decoder must refuse a version-2 row");
        match error {
            StorageError::InvalidRow { value, .. } => {
                assert_eq!(value, "unsupported format version 2");
            }
            other => panic!("expected InvalidRow, got {other:?}"),
        }
    }

    #[test]
    fn an_empty_history_peering_payment_stays_version_1_for_older_readers() {
        let row = payment(Vec::new());
        let value = encode_peering_payment(&row).expect("an encoded peering payment");
        assert_eq!(
            value[0], ROW_FORMAT_VERSION,
            "a row with no history does not need version 2"
        );
        assert_eq!(
            decode::<PeeringPayment>("peering_payments", &value)
                .expect("the version-1 decoder reads an empty-history row"),
            row
        );
    }

    #[test]
    fn a_version_1_peering_payment_without_history_decodes_with_empty_history() {
        let row = payment(Vec::new());
        let mut legacy = serde_json::to_value(&row).expect("the row serialises");
        legacy
            .as_object_mut()
            .expect("a JSON object")
            .remove("settled_invoice_ids");
        let mut value = vec![ROW_FORMAT_VERSION];
        value.extend(serde_json::to_vec(&legacy).expect("the legacy row serialises"));
        assert_eq!(
            decode_peering_payment(&value).expect("the current decoder reads version 1"),
            row
        );
    }
}
