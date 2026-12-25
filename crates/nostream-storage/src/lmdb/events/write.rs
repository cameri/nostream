//! Event writes and the index updates that share their transaction.

use std::net::IpAddr;

use chrono::{DateTime, Utc};
use heed::RwTxn;

use super::kind_of;
use crate::error::StorageError;
use crate::lmdb::{Databases, encoding, rows, search};
use crate::records::{distinct_replacements, replaces_fields};
use crate::repositories::EventRecord;

/// `create`/`create_many`: an id that is already stored writes nothing and counts nothing.
pub(crate) fn create(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    records: &[EventRecord],
    now: DateTime<Utc>,
) -> Result<u64, StorageError> {
    let mut affected = 0;
    for record in records {
        if databases
            .events
            .get(txn, record.event.id.as_bytes())?
            .is_some()
        {
            continue;
        }
        let stored = EventRecord {
            row_id: None,
            event: record.event.clone(),
            first_seen: Some(now),
            deleted_at: None,
            expires_at: record.expires_at,
            // `INSERT_COLUMNS` omits the deduplication column, so the capture stores NULL.
            event_deduplication: None,
            remote_address: record.remote_address,
        };
        write_event(txn, databases, &stored)?;
        affected += 1;
    }
    Ok(affected)
}

/// `upsert`: a replaceable event merges through its pointer, and a stored id is a duplicate.
pub(crate) fn upsert(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
    now: DateTime<Utc>,
) -> Result<u64, StorageError> {
    Ok(u64::from(upsert_one(txn, databases, record, now, false)?))
}

/// `upsert_many`: one row per replaceable address, then the same merge, in one write
/// transaction. The capture's bulk merge list omits `remote_address`, so a replacement keeps
/// the address the stored row had, which `postgres/events.rs`'s `upsert_many` does too.
pub(crate) fn upsert_many(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    records: &[EventRecord],
    now: DateTime<Utc>,
) -> Result<u64, StorageError> {
    // A batch may hold several versions of one replaceable address: the conflict key's owner
    // picks the winner, as Postgres does before its one statement, so the count is rows
    // written rather than records passed.
    let mut affected = 0;
    for record in distinct_replacements(records) {
        if upsert_one(txn, databases, record, now, true)? {
            affected += 1;
        }
    }
    Ok(affected)
}

fn upsert_one(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
    now: DateTime<Utc>,
    keep_stored_address: bool,
) -> Result<bool, StorageError> {
    let kind = kind_of(record)?;
    let deduplication = record.deduplication();

    if databases
        .events
        .get(txn, record.event.id.as_bytes())?
        .is_some()
    {
        // A replaceable write conflicts on its address, not on its id: replaying one the store
        // already holds updates that row against itself and counts zero (`REPLACEABLE_MERGE`
        // never matches), and only an id naming another address violates
        // `events_event_id_unique`.
        if encoding::replaceable_kind(kind) {
            let pointer = encoding::replaceable_key(&record.event.pubkey, kind, &deduplication)?;
            if let Some(stored) = databases.replaceable.get(txn, &pointer)?
                && encoding::event_id_from(stored)? == record.event.id
            {
                return Ok(false);
            }
        }
        return Err(StorageError::DuplicateEvent);
    }

    let mut first_seen = None;
    let mut remote_address = record.remote_address;

    if encoding::replaceable_kind(kind) {
        let pointer = encoding::replaceable_key(&record.event.pubkey, kind, &deduplication)?;
        if let Some(stored) = databases.replaceable.get(txn, &pointer)? {
            let stored_id = encoding::event_id_from(stored)?;
            let Some(value) = databases.events.get(txn, stored_id.as_bytes())? else {
                // A pointer with no row: treat the incoming event as a plain insert.
                return write_upserted(
                    txn,
                    databases,
                    record,
                    now,
                    kind,
                    &deduplication,
                    None,
                    remote_address,
                );
            };
            let header = rows::event_header(value)?;
            if !replaces_fields(
                (record.event.created_at, record.event.id),
                (header.created_at, stored_id),
            ) {
                return Ok(false);
            }
            let stored_record = rows::decode_event(value)?;
            first_seen = stored_record.first_seen;
            if keep_stored_address {
                remote_address = stored_record.remote_address;
            }
            hard_delete(txn, databases, &stored_record)?;
            databases.replaceable.delete(txn, &pointer)?;
        }
    }

    write_upserted(
        txn,
        databases,
        record,
        now,
        kind,
        &deduplication,
        first_seen,
        remote_address,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_upserted(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
    now: DateTime<Utc>,
    kind: i32,
    deduplication: &[serde_json::Value],
    first_seen: Option<DateTime<Utc>>,
    remote_address: Option<IpAddr>,
) -> Result<bool, StorageError> {
    let stored = EventRecord {
        row_id: None,
        event: record.event.clone(),
        // `DO UPDATE` never writes `first_seen`, so a merged row keeps the one it had.
        first_seen: Some(first_seen.unwrap_or(now)),
        // The capture's merge list clears `deleted_at`.
        deleted_at: None,
        expires_at: record.expires_at,
        event_deduplication: Some(deduplication.to_vec()),
        remote_address,
    };
    write_event(txn, databases, &stored)?;
    if encoding::replaceable_kind(kind) {
        databases.replaceable.put(
            txn,
            &encoding::replaceable_key(&record.event.pubkey, kind, deduplication)?,
            record.event.id.as_bytes(),
        )?;
    }
    Ok(true)
}

/// Writes an event and every index entry it needs.
fn write_event(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
) -> Result<(), StorageError> {
    let kind = kind_of(record)?;
    let id = record.event.id;
    let created_at = record.event.created_at;

    put_value(txn, databases, record)?;
    databases
        .events_by_created_at
        .put(txn, &encoding::created_at_key(created_at, &id), &[])?;
    databases.events_by_author.put(
        txn,
        &encoding::author_key(&record.event.pubkey, kind, created_at, &id),
        &[],
    )?;
    for (name, value) in encoding::tag_entries(record) {
        databases
            .tags
            .put(txn, &encoding::tag_key(name, value, created_at, &id)?, &[])?;
    }
    if let Some(expires_at) = record.expires_at {
        databases
            .events_expiring
            .put(txn, &encoding::time_key(expires_at, &id), &[])?;
    }
    search::index_event(txn, databases, record)?;
    Ok(())
}

/// Writes one migrated event: every entry [`write_event`] writes, the `replaceable` pointer
/// [`write_upserted`] writes, and the `events_deleted` entry [`soft_delete`] writes when the row
/// carries `deleted_at`.
///
/// Nothing is stamped, cleared or defaulted: a migrated row keeps the `first_seen`,
/// `deleted_at`, `expires_at`, `event_deduplication` and `remote_address` the source carries. A
/// row that arrives soft-deleted or expired never passed through [`soft_delete`], so both tail
/// entries are this writer's own work.
pub(in crate::lmdb) fn write_migrated(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
) -> Result<(), StorageError> {
    write_event(txn, databases, record)?;
    let kind = kind_of(record)?;
    if encoding::replaceable_kind(kind) {
        let deduplication = record.deduplication();
        databases.replaceable.put(
            txn,
            &encoding::replaceable_key(&record.event.pubkey, kind, &deduplication)?,
            record.event.id.as_bytes(),
        )?;
    }
    if let Some(deleted_at) = record.deleted_at {
        databases.events_deleted.put(
            txn,
            &encoding::time_key(deleted_at.timestamp(), &record.event.id),
            &[],
        )?;
    }
    Ok(())
}

/// Writes only the `events` value, which is what a soft delete changes.
fn put_value(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
) -> Result<(), StorageError> {
    let value = rows::encode_event(record)?;
    databases
        .events
        .put(txn, record.event.id.as_bytes(), &value)?;
    Ok(())
}

/// Removes an event from every database, which is what a replacement and a retention pass do.
pub(super) fn hard_delete(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
) -> Result<(), StorageError> {
    let kind = kind_of(record)?;
    let id = record.event.id;
    let created_at = record.event.created_at;

    databases.events.delete(txn, id.as_bytes())?;
    databases
        .events_by_created_at
        .delete(txn, &encoding::created_at_key(created_at, &id))?;
    databases.events_by_author.delete(
        txn,
        &encoding::author_key(&record.event.pubkey, kind, created_at, &id),
    )?;
    if let Some(deleted_at) = record.deleted_at {
        databases
            .events_deleted
            .delete(txn, &encoding::time_key(deleted_at.timestamp(), &id))?;
    }
    if let Some(expires_at) = record.expires_at {
        databases
            .events_expiring
            .delete(txn, &encoding::time_key(expires_at, &id))?;
    }
    for (name, value) in encoding::tag_entries(record) {
        databases
            .tags
            .delete(txn, &encoding::tag_key(name, value, created_at, &id)?)?;
    }
    search::remove_event(txn, databases, record)?;
    if let Some(deduplication) = &record.event_deduplication
        && encoding::replaceable_kind(kind)
    {
        let pointer = encoding::replaceable_key(&record.event.pubkey, kind, deduplication)?;
        if let Some(stored) = databases.replaceable.get(txn, &pointer)?
            && stored == &id.as_bytes()[..]
        {
            databases.replaceable.delete(txn, &pointer)?;
        }
    }
    Ok(())
}

/// Marks one event soft-deleted: the header bit, the JSON field and the deleted index. Every
/// read index is left alone, which is what keeps the row reachable by `find_by_filters`.
pub(super) fn soft_delete(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let mut record = record.clone();
    record.deleted_at = Some(now);
    put_value(txn, databases, &record)?;
    databases.events_deleted.put(
        txn,
        &encoding::time_key(now.timestamp(), &record.event.id),
        &[],
    )?;
    Ok(())
}
