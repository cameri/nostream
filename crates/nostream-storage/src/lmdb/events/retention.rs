//! Retention, expiry and the batched scans and purges used by `clean-db`.

use std::collections::HashSet;
use std::ops::Bound;

use heed::{RoTxn, RwTxn};
use nostream_core::{EventId, Kind, KindSelector};

use super::write::hard_delete;
use super::{REQUEST_TO_VANISH, header_id, key_evaluated};
use crate::error::StorageError;
use crate::lmdb::{Databases, RETENTION_BATCH_SIZE, encoding, rows};
use crate::repositories::{
    EventCleanCriteria, EventPurgeCounts, EventRecord, EventRetentionOptions, ScanCursor,
};

/// `delete_expired_and_retained`: one hard-delete batch of at most
/// [`RETENTION_BATCH_SIZE`] rows, gathered in the capture's index order and classified
/// deleted, then expired, then over-retention.
// shortcut: retention takes its 1000 candidates in a fixed order (deleted, expiring,
// created_at) where Postgres' planner chooses; upgrade when a deployment exceeds 1000
// qualifying rows per pass and the mix, not the total, starts to matter (spec Assumption 10).
pub(crate) fn delete_expired_and_retained(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    options: &EventRetentionOptions,
    now: i64,
) -> Result<EventPurgeCounts, StorageError> {
    let Some(max_days) = options.max_days.filter(|days| *days > 0) else {
        return Ok(EventPurgeCounts::default());
    };
    let retention_limit = now.saturating_sub(max_days.saturating_mul(86_400));
    let kinds = retention_kinds(options.kind_whitelist.as_deref());
    let pubkeys: Vec<[u8; 32]> = options
        .pubkey_whitelist
        .iter()
        .flatten()
        .map(|pubkey| encoding::hex_bytes(&pubkey.0))
        .filter_map(|bytes| bytes.try_into().ok())
        .collect();

    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for entry in databases.events_deleted.iter(txn)? {
        let (key, _) = entry?;
        let id = header_id(key, 8, "events_deleted")?;
        gather(
            txn,
            databases,
            id,
            now,
            retention_limit,
            &kinds,
            &pubkeys,
            &mut candidates,
            &mut seen,
        )?;
        if candidates.len() >= RETENTION_BATCH_SIZE {
            break;
        }
    }
    if candidates.len() < RETENTION_BATCH_SIZE {
        // A row whose expiry has not passed cannot be classified expired, and one that
        // qualifies by age is the created-at pass's business: the index's own order lets this
        // walk stop at `now` instead of reading every future expiry under the writer.
        let lower = encoding::i64_key(i64::MIN).to_vec();
        let mut upper = encoding::i64_key(now.saturating_sub(1)).to_vec();
        upper.extend([0xff; 32]);
        let range = encoding::bounds(&lower, &upper);
        for entry in databases.events_expiring.range(txn, &range)? {
            let (key, _) = entry?;
            let id = header_id(key, 8, "events_expiring")?;
            gather(
                txn,
                databases,
                id,
                now,
                retention_limit,
                &kinds,
                &pubkeys,
                &mut candidates,
                &mut seen,
            )?;
            if candidates.len() >= RETENTION_BATCH_SIZE {
                break;
            }
        }
    }
    if candidates.len() < RETENTION_BATCH_SIZE {
        let lower = encoding::i64_key(i64::MIN).to_vec();
        let mut upper = encoding::i64_key(retention_limit.saturating_sub(1)).to_vec();
        upper.extend([0xff; 32]);
        let range = encoding::bounds(&lower, &upper);
        for entry in databases.events_by_created_at.range(txn, &range)? {
            let (key, _) = entry?;
            let id = header_id(key, 8, "events_by_created_at")?;
            if candidates.len() >= RETENTION_BATCH_SIZE {
                break;
            }
            gather(
                txn,
                databases,
                id,
                now,
                retention_limit,
                &kinds,
                &pubkeys,
                &mut candidates,
                &mut seen,
            )?;
        }
    }

    let mut counts = EventPurgeCounts::default();
    for id in candidates {
        let Some(value) = databases.events.get(txn, id.as_bytes())? else {
            continue;
        };
        let header = rows::event_header(value)?;
        if header.deleted {
            counts.deleted += 1;
        } else if header.expires_at.is_some_and(|expires_at| expires_at < now) {
            counts.expired += 1;
        } else if header.created_at < retention_limit {
            counts.retained += 1;
        } else {
            continue;
        }
        let record = rows::decode_event(value)?;
        hard_delete(txn, databases, &record)?;
    }
    Ok(counts)
}

/// Adds one retention candidate when it qualifies and is not protected, deduplicating.
#[allow(clippy::too_many_arguments)]
fn gather(
    txn: &RoTxn<'_>,
    databases: &Databases,
    id: EventId,
    now: i64,
    retention_limit: i64,
    kinds: &[KindSelector],
    pubkeys: &[[u8; 32]],
    candidates: &mut Vec<EventId>,
    seen: &mut HashSet<[u8; 32]>,
) -> Result<(), StorageError> {
    key_evaluated();
    let Some(value) = databases.events.get(txn, id.as_bytes())? else {
        return Ok(());
    };
    let header = rows::event_header(value)?;
    if whitelisted(header.kind, kinds) || pubkeys.contains(header.pubkey.as_bytes()) {
        return Ok(());
    }
    let qualifies = header.deleted
        || header.expires_at.is_some_and(|expires_at| expires_at < now)
        || header.created_at < retention_limit;
    if qualifies && seen.insert(*id.as_bytes()) {
        candidates.push(id);
    }
    Ok(())
}

/// The capture's deduplicated whitelist, which always keeps kind 62.
pub(super) fn retention_kinds(configured: Option<&[KindSelector]>) -> Vec<KindSelector> {
    let mut whitelist: Vec<KindSelector> = Vec::new();
    for selector in configured.unwrap_or_default() {
        if !whitelist.contains(selector) {
            whitelist.push(*selector);
        }
    }
    let vanish = KindSelector::Single(Kind(REQUEST_TO_VANISH as u64));
    if !whitelist.contains(&vanish) {
        whitelist.push(vanish);
    }
    whitelist
}

pub(super) fn whitelisted(kind: i32, selectors: &[KindSelector]) -> bool {
    selectors.iter().any(|selector| match selector {
        KindSelector::Single(selector) => i32::try_from(selector.0).unwrap_or(i32::MAX) == kind,
        KindSelector::Range([start, end]) => {
            let start = i32::try_from(start.0).unwrap_or(i32::MAX);
            let end = i32::try_from(end.0).unwrap_or(i32::MAX);
            kind >= start && kind <= end
        }
    })
}

// ---------------------------------------------------------------------------------------
// Clean-up paths: the full scan and the delete-by-predicate `clean-db` runs on.
// ---------------------------------------------------------------------------------------

/// Rows one `delete_by_criteria` batch holds before it deletes and resumes, so the run's memory
/// is a batch rather than a whole store's id list.
///
/// The size is the measured curve, not a guess. A `clean-db --older-than` over 160 001 rows costs
/// a commit per batch, and a commit's cost does not shrink with the batch: in one sweep, one
/// transaction finished in 17.94 s with the writer held throughout, 40 000 rows a batch took
/// 18.41–25.33 s in 5 commits (5.02 s mean hold), 10 000 took 28.15–31.52 s in 17 (1.83 s), and
/// 1 000 took 80.61–129.06 s in 161 (0.71–0.80 s). 10 000 is the point where the run is within
/// 1.6× of the one-transaction wall clock while the writer is released an order of magnitude
/// sooner; the price is written bytes, which ADR 0015's D13 records. The first cut's own run,
/// before the sweep, measured 19.46 s for that same one-transaction shape — D13 labels both.
pub(crate) const CLEAN_BATCH_ROWS: usize = 10_000;

/// The live rows after `after`, oldest first, at most `min(limit, MAX_PAGE_ROWS)` of them.
///
/// Every key in `events_by_created_at` is `created_at ‖ event_id`, so the range's own order is
/// the contract's order and the cursor is a key. A key whose row is gone, soft-deleted or
/// expired is skipped **without** spending a page slot: the caller reads a short page as the
/// end of the store, and a vanished or hidden row between two live ones must not say that.
pub(crate) fn scan_live(
    txn: &RoTxn<'_>,
    databases: &Databases,
    after: Option<ScanCursor>,
    limit: u64,
    now: i64,
) -> Result<Vec<EventRecord>, StorageError> {
    let limit = usize::try_from(limit.min(crate::MAX_PAGE_ROWS)).unwrap_or(0);
    let mut records = Vec::new();
    let start = after.map(|cursor| encoding::created_at_key(cursor.created_at, &cursor.event_id));
    let bounds = encoding::resume_bounds(start.as_deref(), &[], &[]);

    for entry in databases.events_by_created_at.range(txn, &bounds)? {
        if records.len() >= limit {
            break;
        }
        let (key, _) = entry?;
        let id = header_id(key, 8, "events_by_created_at")?;
        let Some(value) = databases.events.get(txn, id.as_bytes())? else {
            continue;
        };
        let header = rows::event_header(value)?;
        if header.deleted
            || header
                .expires_at
                .is_some_and(|expires_at| expires_at <= now)
        {
            continue;
        }
        records.push(rows::decode_event(value)?);
    }

    Ok(records)
}

/// The criteria's kind list in the store's own space: `None` is every kind, and a value the
/// header cannot hold is a refusal, with the error the Postgres arm returns for the same input
/// (`postgres/events.rs`'s `push_criteria`). Coercing it onto `i32::MAX` would select a row the
/// criteria never named.
fn selected_kinds(criteria: &EventCleanCriteria) -> Result<Option<Vec<i32>>, StorageError> {
    let Some(kinds) = &criteria.kinds else {
        return Ok(None);
    };

    let mut selected = Vec::with_capacity(kinds.len());
    for kind in kinds {
        selected.push(
            i32::try_from(kind.0).map_err(|_| StorageError::ValueOutOfRange {
                column: "event_kind",
                value: kind.0.to_string(),
            })?,
        );
    }

    Ok(Some(selected))
}

/// Whether one row's kind is in the criteria's kind list, which is a whitelist when set and an
/// empty selection when set to no kinds at all (`whereIn` over an empty list).
fn selected_kind(kind: i32, kinds: Option<&[i32]>) -> bool {
    kinds.is_none_or(|kinds| kinds.contains(&kind))
}

/// The range one criteria walks: every key, or every key whose `created_at` is below `before`.
///
/// The upper bound is exclusive at the eight-byte `created_at` prefix: a forty-byte key that
/// starts with the same prefix sorts after it, so every row at exactly `before` is left out.
fn criteria_upper(criteria: &EventCleanCriteria) -> Option<[u8; 8]> {
    criteria.before.map(encoding::i64_key)
}

/// `count_by_criteria`: the rows the delete would remove, soft-deleted rows included.
pub(crate) fn count_by_criteria(
    txn: &RoTxn<'_>,
    databases: &Databases,
    criteria: &EventCleanCriteria,
) -> Result<u64, StorageError> {
    let kinds = selected_kinds(criteria)?;
    let upper = criteria_upper(criteria);
    let bounds = (
        Bound::Unbounded,
        upper
            .as_ref()
            .map_or(Bound::Unbounded, |key| Bound::Excluded(&key[..])),
    );

    let mut count = 0u64;
    for entry in databases.events_by_created_at.range(txn, &bounds)? {
        let (key, _) = entry?;
        key_evaluated();
        let id = header_id(key, 8, "events_by_created_at")?;
        let Some(value) = databases.events.get(txn, id.as_bytes())? else {
            continue;
        };
        let header = rows::event_header(value)?;
        if selected_kind(header.kind, kinds.as_deref()) {
            count += 1;
        }
    }

    Ok(count)
}

/// What one batch of a criteria delete selected: the ids to remove, and the last key the walk
/// examined — the next batch's exclusive lower bound.
pub(crate) struct CriteriaBatch {
    pub ids: Vec<EventId>,
    pub examined_to: Vec<u8>,
}

/// One batch of a criteria delete: up to `CLEAN_BATCH_ROWS` ids selected after `after`, read
/// only.
///
/// Nothing is deleted here, which is what lets the caller run this outside a write transaction:
/// LMDB allows one writer per environment, so a delete that collected and removed every batch
/// inside one transaction held the writer for the whole run — the reader's own run measured
/// 18.53 s at 160 001 rows, a third sample of the shape the sweep above prices at 17.94 s.
/// `None` means the walk found no key past `after`.
pub(crate) fn collect_criteria_batch(
    txn: &RoTxn<'_>,
    databases: &Databases,
    criteria: &EventCleanCriteria,
    after: Option<&[u8]>,
) -> Result<Option<CriteriaBatch>, StorageError> {
    let kinds = selected_kinds(criteria)?;
    let upper = criteria_upper(criteria);
    let bounds = (
        after.map_or(Bound::Unbounded, Bound::Excluded),
        upper
            .as_ref()
            .map_or(Bound::Unbounded, |key| Bound::Excluded(&key[..])),
    );

    let mut ids: Vec<EventId> = Vec::new();
    let mut examined_to: Option<Vec<u8>> = None;

    for entry in databases.events_by_created_at.range(txn, &bounds)? {
        if ids.len() >= CLEAN_BATCH_ROWS {
            break;
        }

        let (key, _) = entry?;
        examined_to = Some(key.to_vec());
        key_evaluated();
        let id = header_id(key, 8, "events_by_created_at")?;
        let Some(value) = databases.events.get(txn, id.as_bytes())? else {
            continue;
        };
        let header = rows::event_header(value)?;
        if selected_kind(header.kind, kinds.as_deref()) {
            ids.push(id);
        }
    }

    Ok(examined_to.map(|examined_to| CriteriaBatch { ids, examined_to }))
}

/// One collected batch's hard deletes, inside the caller's write transaction.
///
/// The iterator that selected these ids was dropped with the read transaction, because an
/// iterator over a database the write transaction is removing from is not a shape heed offers.
pub(crate) fn delete_criteria_batch(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    ids: &[EventId],
) -> Result<u64, StorageError> {
    let mut deleted = 0u64;

    for id in ids {
        let Some(value) = databases.events.get(txn, id.as_bytes())? else {
            continue;
        };
        let record = rows::decode_event(value)?;
        hard_delete(txn, databases, &record)?;
        deleted += 1;
    }

    Ok(deleted)
}

/// `delete_all_events`: every event-backed database cleared in one write transaction, and the
/// metadata databases untouched.
pub(crate) fn delete_all_events(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
) -> Result<(), StorageError> {
    for database in [
        databases.events,
        databases.events_by_created_at,
        databases.events_by_author,
        databases.events_deleted,
        databases.events_expiring,
        databases.replaceable,
        databases.tags,
        databases.events_by_term,
    ] {
        database.clear(txn)?;
    }
    Ok(())
}
