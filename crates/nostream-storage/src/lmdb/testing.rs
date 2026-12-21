//! Test fixtures shared by the storage rollback test and the services recovery test.
//! Only storage can stage events inside the backend's private write transaction.

use std::collections::HashMap;

use chrono::Utc;
use heed::types::Bytes;
use nostream_core::{Event, EventId, Kind, Pubkey, Signature};

use super::{LmdbBackend, encoding, events};
use crate::StorageError;
use crate::repositories::EventRecord;

/// `total` unsigned kind-1 rows (distinct ids, one second apart), which is all the clean-up
/// walk reads: kind, `created_at` and the id the key carries.
pub fn clean_rows(total: usize) -> Vec<EventRecord> {
    (0..total)
        .map(|step| {
            let mut id = [0u8; 32];
            id[..8].copy_from_slice(&(step as u64).to_be_bytes());
            EventRecord::from_event(&Event {
                id: EventId::from_byte_array(id),
                pubkey: Pubkey::from_byte_array([7; 32]),
                created_at: 1_700_000_000 + step as i64,
                kind: Kind(1),
                tags: Vec::new(),
                content: format!("row {step}"),
                sig: Signature::from_byte_array([0; 64]),
            })
        })
        .collect()
}

/// The unnamed database lists every index. Compare keys because replacing an index entry
/// can leave the count unchanged. Separately seeded events have different `first_seen` values.
pub async fn database_keys(
    backend: &LmdbBackend,
) -> Result<HashMap<String, Vec<Vec<u8>>>, StorageError> {
    let env = backend.env.clone();
    backend
        .read(move |txn, _| {
            let open = |name: Option<&str>| {
                env.open_database::<Bytes, Bytes>(txn, name)?
                    .ok_or(heed::Error::Mdb(heed::MdbError::NotFound))
            };
            let mut databases = HashMap::new();
            for entry in open(None)?.iter(txn)? {
                let (name, _) = entry?;
                let name = str::from_utf8(name).map_err(|_| StorageError::NotUtf8)?;
                let keys = open(Some(name))?
                    .iter(txn)?
                    .map(|entry| entry.map(|(key, _)| key.to_vec()))
                    .collect::<Result<Vec<_>, _>>()?;
                databases.insert(name.to_owned(), keys);
            }
            Ok(databases)
        })
        .await
}

/// Run the test's callback after the batch has been written but before the transaction commits.
pub async fn with_staged_events(
    backend: &LmdbBackend,
    records: Vec<EventRecord>,
    before_commit: impl FnOnce(u64) + Send + 'static,
) -> Result<(), StorageError> {
    backend
        .write(move |txn, databases| {
            let written =
                events::upsert_many(txn, databases, &records, encoding::micros(Utc::now()))?;
            before_commit(written);
            Ok(())
        })
        .await
}
