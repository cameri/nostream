//! `EventRepository` against Postgres. Mirrors `src/repositories/event-repository.ts`.

use std::pin::Pin;
use std::task::{Context, Poll};

use chrono::{DateTime, Utc};
use futures_core::Stream;
use futures_util::{StreamExt, stream};
use nostream_core::{EventId, Filter, Kind, KindSelector, Pubkey};
use sqlx::pool::PoolConnection;
use sqlx::postgres::{PgRow, Postgres};
use sqlx::{Executor, Row};
use tokio::sync::{mpsc, watch};

use super::rows::int_column;
use super::sql::{self, hex_bytes};
use super::{Arg, Args, EventQuery, Gates, RETENTION_BATCH_SIZE};
use crate::error::StorageError;
use crate::records::distinct_replacements;
use crate::repositories::{
    EventCleanCriteria, EventPurgeCounts, EventRecord, EventRetentionOptions, QueryStream,
    ReconciliationItem, ReconciliationRead, ScanCursor, StreamedEvent,
};

/// The conflict target of every replaceable write, exactly as the capture spells it.
const REPLACEABLE_CONFLICT: &str = "(event_pubkey, event_kind, event_deduplication) WHERE \
(event_kind = 0 OR event_kind = 3 OR event_kind = 41 OR (event_kind >= 10000 AND event_kind < 20000)) \
OR (event_kind >= 30000 AND event_kind < 40000)";

/// The merge predicate: the incoming row wins only when it is newer, or equal and smaller.
const REPLACEABLE_MERGE: &str = "WHERE (events.event_created_at < excluded.event_created_at OR \
(events.event_created_at = excluded.event_created_at AND events.event_id > excluded.event_id))";

const INSERT_COLUMNS: &str = "(event_id, event_pubkey, event_created_at, event_kind, event_tags, \
event_content, event_signature, remote_address, expires_at, first_seen)";

const UPSERT_COLUMNS: &str = "(event_id, event_pubkey, event_created_at, event_kind, event_tags, \
event_content, event_signature, remote_address, expires_at, first_seen, event_deduplication, \
deleted_at)";

/// The kind of the capture's `REQUEST_TO_VANISH`, which every retention whitelist keeps.
const REQUEST_TO_VANISH: i32 = 62;
/// The kind of a NIP-09 deletion request. `09.md` says a request against a deletion request "has no
/// effect", so [`delete_by_pubkey_and_ids`] leaves it alone (#1599).
const DELETION_REQUEST: i32 = 5;

/// PostgreSQL's `unique_violation` SQLSTATE, and the constraint the capture's two catching
/// arms match by message.
const EVENT_ID_UNIQUE_VIOLATION_CODE: &str = "23505";
const EVENT_ID_UNIQUE_CONSTRAINT: &str = "events_event_id_unique";

/// PostgreSQL's bind limit is 65 535 parameters per statement. One `create` row binds the
/// ten insert values (the previous nine plus `first_seen`); one `upsert` row binds those ten
/// plus the deduplication value (`deleted_at` is the literal NULL in the tuple, so its column
/// costs no parameter). These are the largest single-statement batches the server accepts; up
/// to one batch, this is exactly the capture's one statement.
const CREATE_BATCH_ROWS: usize = 65_535 / 10;
const UPSERT_BATCH_ROWS: usize = 65_535 / 11;

/// `create`: `INSERT ... ON CONFLICT (event_id) DO NOTHING`, returning the row count.
pub(crate) async fn create<'e, E>(
    executor: E,
    record: &EventRecord,
    now: DateTime<Utc>,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres> + Copy,
{
    create_many(executor, std::slice::from_ref(record), now).await
}

/// `create_many`: one multi-row insert, in batches the parameter limit allows.
pub(crate) async fn create_many<'e, E>(
    executor: E,
    records: &[EventRecord],
    now: DateTime<Utc>,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres> + Copy,
{
    if records.is_empty() {
        return Ok(0);
    }

    let mut affected = 0;
    for batch in records.chunks(CREATE_BATCH_ROWS) {
        let mut args = Args::default();
        let values = batch
            .iter()
            .map(|record| push_insert_values(&mut args, record, now))
            .collect::<Result<Vec<_>, _>>()?;
        let sql = format!(
            "INSERT INTO events {INSERT_COLUMNS} VALUES {} ON CONFLICT (event_id) DO NOTHING",
            values.join(", ")
        );
        affected += EventQuery { sql, args }
            .into_query()
            .execute(executor)
            .await?
            .rows_affected();
    }

    Ok(affected)
}

/// `upsert`: one replaceable insert, merging only when the incoming row wins.
pub(crate) async fn upsert<'e, E>(
    executor: E,
    record: &EventRecord,
    now: DateTime<Utc>,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let values = push_upsert_values(&mut args, record, now)?;
    let sql = format!(
        "INSERT INTO events {UPSERT_COLUMNS} VALUES {values} ON CONFLICT {REPLACEABLE_CONFLICT} \
         DO UPDATE SET deleted_at = NULL, event_content = excluded.event_content, \
         event_created_at = excluded.event_created_at, event_id = excluded.event_id, \
         event_signature = excluded.event_signature, event_tags = excluded.event_tags, \
         remote_address = excluded.remote_address, expires_at = excluded.expires_at {REPLACEABLE_MERGE}"
    );

    Ok(EventQuery { sql, args }
        .into_query()
        .execute(executor)
        .await
        .map_err(duplicate_event)?
        .rows_affected())
}

/// `events_event_id_unique` (`migrations/20220524153400_create_events_table.sql:3`), which the
/// replaceable and contact-list arms answer `rejected: event already exists`. Every other
/// failure passes through unchanged: it is not a decision about the publisher.
fn duplicate_event(error: sqlx::Error) -> StorageError {
    match &error {
        sqlx::Error::Database(database)
            if database.code().as_deref() == Some(EVENT_ID_UNIQUE_VIOLATION_CODE)
                && database.constraint() == Some(EVENT_ID_UNIQUE_CONSTRAINT) =>
        {
            StorageError::DuplicateEvent
        }
        _ => StorageError::Database(error),
    }
}

/// `upsert_many`: one multi-row replaceable insert. The capture's explicit merge list omits
/// `remote_address`, and so does this one.
pub(crate) async fn upsert_many<'e, E>(
    executor: E,
    records: &[EventRecord],
    now: DateTime<Utc>,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres> + Copy,
{
    if records.is_empty() {
        return Ok(0);
    }

    // A batch may hold several versions of one replaceable address, and this statement would
    // update that row twice. The conflict key's owner discharges that precondition here.
    let records = distinct_replacements(records);
    let mut affected = 0;

    for batch in records.chunks(UPSERT_BATCH_ROWS) {
        let mut args = Args::default();
        let values = batch
            .iter()
            .map(|record| push_upsert_values(&mut args, record, now))
            .collect::<Result<Vec<_>, _>>()?;
        let sql = format!(
            "INSERT INTO events {UPSERT_COLUMNS} VALUES {} ON CONFLICT {REPLACEABLE_CONFLICT} \
             DO UPDATE SET deleted_at = excluded.deleted_at, event_content = excluded.event_content, \
             event_created_at = excluded.event_created_at, event_id = excluded.event_id, \
             event_signature = excluded.event_signature, event_tags = excluded.event_tags, \
             expires_at = excluded.expires_at {REPLACEABLE_MERGE}",
            values.join(", ")
        );
        affected += EventQuery { sql, args }
            .into_query()
            .execute(executor)
            .await?
            .rows_affected();
    }

    Ok(affected)
}
/// connection for its life.
pub(crate) fn find_by_filters<'a>(
    reader: &'a sqlx::PgPool,
    filters: &[Filter],
    gates: &Gates,
) -> Result<QueryStream<'a, StreamedEvent>, StorageError> {
    let query = sql::find_by_filters(filters, gates)?;
    Ok(Box::pin(EventStream {
        inner: query.into_query().fetch(reader),
    }))
}

/// `scan_live`: the live rows after the cursor, oldest first, at most `min(limit, MAX_PAGE_ROWS)`.
///
/// The liveness predicate and the keyset comparison run in the statement, before its `LIMIT`, so
/// a page cannot come up short while live rows remain: the server never spends a slot on a row
/// the caller would not be given.
pub(crate) fn scan_live<'a>(
    reader: &'a sqlx::PgPool,
    after: Option<ScanCursor>,
    limit: u64,
    now: i64,
) -> Result<QueryStream<'a, EventRecord>, StorageError> {
    let mut args = Args::default();
    let now_slot = args.push(Arg::BigInt(now));
    let mut text = format!(
        "SELECT {} FROM events WHERE events.deleted_at IS NULL \
         AND (events.expires_at IS NULL OR events.expires_at > {now_slot})",
        sql::EVENT_COLUMNS
    );

    if let Some(cursor) = after {
        let created_slot = args.push(Arg::BigInt(cursor.created_at));
        let id_slot = args.push(Arg::Bytes(cursor.event_id.as_bytes().to_vec()));
        text.push_str(&format!(
            " AND (events.event_created_at, events.event_id) > ({created_slot}, {id_slot})"
        ));
    }

    let limit = limit.min(crate::MAX_PAGE_ROWS);
    let limit_slot = args.push(Arg::BigInt(i64::try_from(limit).unwrap_or(i64::MAX)));
    text.push_str(&format!(
        " ORDER BY events.event_created_at ASC, events.event_id ASC LIMIT {limit_slot}"
    ));

    let query = EventQuery { sql: text, args };
    Ok(Box::pin(RecordStream {
        inner: query.into_query().fetch(reader),
    }))
}

/// The two conditions of [`EventCleanCriteria`], as SQL, appended to `text` with their binds.
///
/// A kind list that is set and empty is `= ANY('{}')`, which selects nothing — the same answer
/// knex's `whereIn` over an empty list gives, so a caller that filters every kind out counts and
/// deletes zero rather than everything.
fn push_criteria(
    text: &mut String,
    args: &mut Args,
    criteria: &EventCleanCriteria,
) -> Result<(), StorageError> {
    if let Some(before) = criteria.before {
        let slot = args.push(Arg::BigInt(before));
        text.push_str(&format!(" AND events.event_created_at < {slot}"));
    }

    if let Some(kinds) = &criteria.kinds {
        let mut values = Vec::with_capacity(kinds.len());
        for kind in kinds {
            let kind = i32::try_from(kind.0).map_err(|_| StorageError::ValueOutOfRange {
                column: "event_kind",
                value: kind.0.to_string(),
            })?;
            values.push(kind);
        }
        let slot = args.push(Arg::IntList(values));
        text.push_str(&format!(" AND events.event_kind = ANY({slot})"));
    }

    Ok(())
}

/// `count_by_criteria`: the rows the delete would remove, soft-deleted rows included.
pub(crate) async fn count_by_criteria<'e, E>(
    executor: E,
    criteria: &EventCleanCriteria,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let mut text = String::from("SELECT count(*) AS count FROM events WHERE 1 = 1");
    push_criteria(&mut text, &mut args, criteria)?;

    let row = EventQuery { sql: text, args }
        .into_query()
        .fetch_one(executor)
        .await?;
    let count: i64 = row.try_get("count")?;
    u64::try_from(count).map_err(|_| StorageError::ValueOutOfRange {
        column: "count",
        value: count.to_string(),
    })
}

/// `delete_by_criteria`: the hard delete, then the `VACUUM ANALYZE events` the capture runs
/// after it (`src/clean-db.ts:211-216`).
///
/// The vacuum is why this takes the pool rather than any executor: `VACUUM` cannot run inside a
/// transaction, so a caller that has one open must not reach this. The capture's clean-up is a
/// one-shot process and this is a one-shot statement.
pub(crate) async fn delete_by_criteria(
    pool: &sqlx::PgPool,
    criteria: &EventCleanCriteria,
) -> Result<u64, StorageError> {
    let mut args = Args::default();
    let mut text = String::from("DELETE FROM events WHERE 1 = 1");
    push_criteria(&mut text, &mut args, criteria)?;

    let deleted = EventQuery { sql: text, args }
        .into_query()
        .execute(pool)
        .await?
        .rows_affected();

    EventQuery {
        sql: "VACUUM ANALYZE events".to_owned(),
        args: Args::default(),
    }
    .into_query()
    .execute(pool)
    .await?;

    Ok(deleted)
}

/// `delete_all_events`: `TRUNCATE` of both event tables, and of nothing else.
///
/// `event_tags` is truncated beside `events` because the trigger that fills it does not fire on
/// `TRUNCATE`, and `CASCADE` reaches no further: nothing in the schema references `events`.
pub(crate) async fn delete_all_events<'e, E>(executor: E) -> Result<(), StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    EventQuery {
        sql: "TRUNCATE TABLE events, event_tags RESTART IDENTITY CASCADE".to_owned(),
        args: Args::default(),
    }
    .into_query()
    .execute(executor)
    .await?;
    Ok(())
}

/// `find_reconciliation_items`: the live `(created_at, event_id)` pairs, limit ignored.
pub(crate) fn find_reconciliation_items<'a>(
    reader: &'a sqlx::PgPool,
    filter: &Filter,
    gates: &Gates,
    now: i64,
) -> Result<QueryStream<'a, ReconciliationItem>, StorageError> {
    let query = sql::find_reconciliation_items(filter, gates, now)?;
    Ok(Box::pin(ReconciliationStream {
        inner: query.into_query().fetch(reader),
    }))
}

/// The budgeted NIP-77 opening read (#1689).
///
/// The connection is acquired explicitly and moved into a worker that owns the SQLx stream.
/// When the request completes, is capped early, or is cancelled, the worker stops yielding
/// rows and explicitly settles the connection (`return_to_pool` after completion, `close`
/// after cancellation) before its sender drops, so the caller's `settled` signal resolves
/// only once SQLx no longer occupies reader capacity.
pub(crate) async fn open_reconciliation_read<'a>(
    reader: &'a sqlx::PgPool,
    filter: &Filter,
    max_items: u64,
    gates: &Gates,
    now: i64,
) -> Result<ReconciliationRead<'a>, StorageError> {
    let query = sql::find_reconciliation_items_limited(filter, gates, now, max_items)?;
    spawn_reconciliation_query(reader, query).await
}

/// Bounded revalidation of a NIP-77 snapshot's candidate ids (#1690).
pub(crate) async fn open_reconciliation_revalidation<'a>(
    reader: &'a sqlx::PgPool,
    filter: &Filter,
    gates: &Gates,
    now: i64,
    candidates: &[EventId],
) -> Result<ReconciliationRead<'a>, StorageError> {
    let query = sql::revalidate_reconciliation_items(filter, gates, now, candidates)?;
    spawn_reconciliation_query(reader, query).await
}

async fn spawn_reconciliation_query<'a>(
    reader: &'a sqlx::PgPool,
    query: EventQuery,
) -> Result<ReconciliationRead<'a>, StorageError> {
    let connection = reader.acquire().await?;
    let (sender, receiver) = mpsc::channel(32);
    let (cancel_sender, cancel_receiver) = watch::channel(false);
    let worker = tokio::spawn(run_reconciliation_read(
        connection,
        query,
        sender,
        cancel_receiver,
    ));
    let stream = Box::pin(stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|item| (item, receiver))
    })) as QueryStream<'a, ReconciliationItem>;

    Ok(ReconciliationRead {
        stream,
        cancel: Box::new(move || {
            let _ = cancel_sender.send(true);
        }),
        settled: Box::pin(async move {
            let _ = worker.await;
        }),
    })
}

async fn run_reconciliation_read(
    mut connection: PoolConnection<Postgres>,
    query: EventQuery,
    sender: mpsc::Sender<Result<ReconciliationItem, StorageError>>,
    mut cancel: watch::Receiver<bool>,
) {
    let mut cancelled = false;

    {
        let mut rows = (&mut *connection).fetch(query.into_query());

        loop {
            let next = tokio::select! {
                biased;
                _ = cancel.wait_for(|cancelled| *cancelled) => {
                    cancelled = true;
                    break;
                }
                next = rows.next() => next,
            };

            let Some(row) = next else {
                break;
            };

            let item = match row {
                Ok(row) => super::rows::reconciliation_item(&row),
                Err(error) => Err(StorageError::Database(error)),
            };
            let failed = item.is_err();

            if sender.send(item).await.is_err() || failed {
                cancelled = true;
                break;
            }
        }
    }

    if cancelled {
        let _ = connection.close().await;
    } else {
        connection.return_to_pool().await;
    }
}

/// `count_by_filters`: the count of the union of the filters' live ids.
pub(crate) async fn count_by_filters<'e, E>(
    executor: E,
    filters: &[Filter],
    gates: &Gates,
    now: i64,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let query = sql::count_by_filters(filters, gates, now)?;
    let row = query.into_query().fetch_one(executor).await?;
    let count: i64 = row.try_get("count")?;
    u64::try_from(count).map_err(|_| StorageError::ValueOutOfRange {
        column: "count",
        value: count.to_string(),
    })
}

/// `EventRepository::find_stored`: one exact-id select — no filter, and no NIP-56 gate.
pub(crate) async fn find_stored<'e, E>(
    executor: E,
    id: &EventId,
) -> Result<Option<crate::repositories::EventRecord>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let id_slot = args.push(Arg::Bytes(id.as_bytes().to_vec()));
    let sql = format!(
        "SELECT {} FROM events WHERE events.event_id = {id_slot}",
        sql::EVENT_COLUMNS
    );
    let row = EventQuery { sql, args }
        .into_query()
        .fetch_optional(executor)
        .await?;
    row.map(|row| super::rows::event_record(&row)).transpose()
}

/// `findStoredReplaceable`: the primary slot of `(author, kind)`, newest `created_at` then
/// smallest id, with no liveness or NIP-56 predicate (`src/repositories/event-repository.ts:192-208`).
pub(crate) async fn find_stored_replaceable<'e, E>(
    executor: E,
    pubkey: &Pubkey,
    kind: Kind,
) -> Result<Option<ReconciliationItem>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let pubkey_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let kind_slot = args.push(Arg::BigInt(i64::try_from(kind.0).unwrap_or(i64::MAX)));
    let sql = format!(
        "SELECT event_created_at, event_id, expires_at FROM events \
         WHERE event_pubkey = {pubkey_slot} AND event_kind = {kind_slot} \
         ORDER BY event_created_at DESC, event_id ASC LIMIT 1"
    );
    let row = EventQuery { sql, args }
        .into_query()
        .fetch_optional(executor)
        .await?;

    row.map(|row| super::rows::reconciliation_item(&row))
        .transpose()
}

/// `delete_by_pubkey_and_ids`: a soft delete, never touching a deletion request (kind 5), kind 62 or
/// a deleted row.
///
/// Both kinds are written into the statement, not bound, so the bind count the importer's
/// `MAX_IMPORTED_DELETION_TARGETS` bounds is unchanged.
pub(crate) async fn delete_by_pubkey_and_ids<'e, E>(
    executor: E,
    pubkey: &Pubkey,
    ids: &[EventId],
    now: DateTime<Utc>,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let pubkey_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let ids_slot = args.push(Arg::BytesList(
        ids.iter().map(|id| id.as_bytes().to_vec()).collect(),
    ));
    let now_slot = args.push(Arg::NaiveTimestamp(now.naive_utc()));
    let sql = format!(
        "UPDATE events SET deleted_at = {now_slot} WHERE event_pubkey = {pubkey_slot} \
         AND event_id = ANY({ids_slot}) AND event_kind NOT IN ({DELETION_REQUEST}, {REQUEST_TO_VANISH}) \
         AND deleted_at IS NULL"
    );

    Ok(EventQuery { sql, args }
        .into_query()
        .execute(executor)
        .await?
        .rows_affected())
}

/// `delete_by_addresses`: one statement that resolves and deletes, so a replacement landing
/// between a read and a delete cannot survive it.
///
/// Each address is `(event_pubkey, event_kind, event_deduplication->>0)` — the key the addressable
/// strategy upserts on — and the pairs are compared as row values, so a batch cannot match a kind
/// from one address against another address's identifier. `event_created_at <= not_after` is
/// `09.md`'s "all versions up to the `created_at` timestamp of the deletion request", and kind 62
/// is excluded, as in [`delete_by_pubkey_and_ids`].
pub(crate) async fn delete_by_addresses<'e, E>(
    executor: E,
    pubkey: &Pubkey,
    addresses: &[(Kind, String)],
    not_after: i64,
    now: DateTime<Utc>,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    if addresses.is_empty() {
        return Ok(0);
    }

    let mut args = Args::default();
    let pubkey_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let not_after_slot = args.push(Arg::BigInt(not_after));
    let mut pairs = Vec::with_capacity(addresses.len());

    for (kind, identifier) in addresses {
        let kind_slot = args.push(Arg::Int(i32::try_from(kind.0).unwrap_or(i32::MAX)));
        let identifier_slot = args.push(Arg::Text(identifier.clone()));
        pairs.push(format!("({kind_slot}, {identifier_slot})"));
    }
    let now_slot = args.push(Arg::NaiveTimestamp(now.naive_utc()));

    let sql = format!(
        "UPDATE events SET deleted_at = {now_slot} WHERE event_pubkey = {pubkey_slot} \
         AND (event_kind, event_deduplication->>0) IN ({}) \
         AND event_created_at <= {not_after_slot} AND event_kind <> {REQUEST_TO_VANISH} \
         AND deleted_at IS NULL",
        pairs.join(", ")
    );

    Ok(EventQuery { sql, args }
        .into_query()
        .execute(executor)
        .await?
        .rows_affected())
}

/// `delete_by_pubkey_except_kinds`: a soft delete of every other live kind.
pub(crate) async fn delete_by_pubkey_except_kinds<'e, E>(
    executor: E,
    pubkey: &Pubkey,
    excluded_kinds: &[Kind],
    now: DateTime<Utc>,
) -> Result<u64, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let pubkey_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let kinds_clause = if excluded_kinds.is_empty() {
        String::new()
    } else {
        let kinds: Vec<i32> = excluded_kinds
            .iter()
            .map(|kind| i32::try_from(kind.0).unwrap_or(i32::MAX))
            .collect();
        let kinds_slot = args.push(Arg::IntList(kinds));
        format!(" AND event_kind <> ALL({kinds_slot})")
    };
    let now_slot = args.push(Arg::NaiveTimestamp(now.naive_utc()));
    let sql = format!(
        "UPDATE events SET deleted_at = {now_slot} WHERE event_pubkey = {pubkey_slot} \
         {kinds_clause} AND deleted_at IS NULL"
    );

    Ok(EventQuery { sql, args }
        .into_query()
        .execute(executor)
        .await?
        .rows_affected())
}

/// `has_active_request_to_vanish`: a live kind-62 row exists.
pub(crate) async fn has_active_request_to_vanish<'e, E>(
    executor: E,
    pubkey: &Pubkey,
) -> Result<bool, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let pubkey_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let sql = format!(
        "SELECT event_id FROM events WHERE event_pubkey = {pubkey_slot} AND event_kind = \
         {REQUEST_TO_VANISH} AND deleted_at IS NULL LIMIT 1"
    );

    Ok(EventQuery { sql, args }
        .into_query()
        .fetch_optional(executor)
        .await?
        .is_some())
}

/// `delete_expired_and_retained`: one hard-delete batch of at most 1000 rows, classified in
/// the capture's order (deleted, then expired, then retained).
pub(crate) async fn delete_expired_and_retained<'e, E>(
    executor: E,
    options: &EventRetentionOptions,
    now: i64,
) -> Result<EventPurgeCounts, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let Some(max_days) = options.max_days.filter(|days| *days > 0) else {
        return Ok(EventPurgeCounts::default());
    };

    let retention_limit = now.saturating_sub(max_days.saturating_mul(86_400));

    let mut args = Args::default();
    let now_slot = args.push(Arg::BigInt(now));
    let limit_slot = args.push(Arg::BigInt(retention_limit));
    let whitelist = retention_kinds(options.kind_whitelist.as_deref());
    let whitelist_sql = push_retention_kinds(&mut args, &whitelist);

    let mut pubkey_clause = String::new();
    if let Some(whitelist) = &options.pubkey_whitelist
        && !whitelist.is_empty()
    {
        let pubkeys: Vec<Vec<u8>> = whitelist
            .iter()
            .map(|pubkey| hex_bytes(&pubkey.0))
            .collect();
        let slot = args.push(Arg::BytesList(pubkeys));
        pubkey_clause = format!(" AND event_pubkey <> ALL({slot})");
    }

    let sql = format!(
        "DELETE FROM events WHERE event_id IN (SELECT event_id FROM events WHERE \
         (expires_at < {now_slot} OR deleted_at IS NOT NULL OR event_created_at < {limit_slot}) \
         AND NOT ({whitelist_sql}){pubkey_clause} LIMIT {RETENTION_BATCH_SIZE}) \
         RETURNING deleted_at, expires_at, event_created_at"
    );

    let rows = EventQuery { sql, args }
        .into_query()
        .fetch_all(executor)
        .await?;

    let mut counts = EventPurgeCounts::default();
    for row in rows {
        let deleted_at: Option<chrono::NaiveDateTime> = row.try_get("deleted_at")?;
        let expires_at: Option<i32> = row.try_get("expires_at")?;
        let created_at: i32 = row.try_get("event_created_at")?;
        if deleted_at.is_some() {
            counts.deleted += 1;
        } else if expires_at.is_some_and(|expires_at| i64::from(expires_at) < now) {
            counts.expired += 1;
        } else if i64::from(created_at) < retention_limit {
            counts.retained += 1;
        }
    }

    Ok(counts)
}

/// The capture's deduplicated whitelist, always including kind 62.
fn retention_kinds(configured: Option<&[KindSelector]>) -> Vec<KindSelector> {
    let mut seen = Vec::new();
    let mut whitelist = Vec::new();
    let mut push = |selector: KindSelector| {
        if !seen.contains(&selector) {
            seen.push(selector);
            whitelist.push(selector);
        }
    };
    for selector in configured.unwrap_or_default() {
        push(*selector);
    }
    push(KindSelector::Single(Kind(REQUEST_TO_VANISH as u64)));
    whitelist
}

fn push_retention_kinds(args: &mut Args, whitelist: &[KindSelector]) -> String {
    let mut parts = Vec::new();
    for selector in whitelist {
        match selector {
            KindSelector::Single(kind) => {
                let slot = args.push(Arg::Int(i32::try_from(kind.0).unwrap_or(i32::MAX)));
                parts.push(format!("event_kind = {slot}"));
            }
            KindSelector::Range([start, end]) => {
                let start_slot = args.push(Arg::Int(i32::try_from(start.0).unwrap_or(i32::MAX)));
                let end_slot = args.push(Arg::Int(i32::try_from(end.0).unwrap_or(i32::MAX)));
                parts.push(format!("event_kind BETWEEN {start_slot} AND {end_slot}"));
            }
        }
    }
    parts.join(" OR ")
}

fn push_insert_values(
    args: &mut Args,
    record: &EventRecord,
    now: DateTime<Utc>,
) -> Result<String, StorageError> {
    let id = args.push(Arg::Bytes(record.event.id.as_bytes().to_vec()));
    let pubkey = args.push(Arg::Bytes(record.event.pubkey.as_bytes().to_vec()));
    let created_at = args.push(Arg::Int(int_column(
        "event_created_at",
        record.event.created_at,
    )?));
    let kind = args.push(Arg::Int(int_column(
        "event_kind",
        record.event.kind.0 as i64,
    )?));
    let tags = args.push(Arg::Text(tags_json(record)?));
    let content = args.push(Arg::Text(record.event.content.clone()));
    let signature = args.push(Arg::Bytes(record.event.sig.as_bytes().to_vec()));
    let remote_address = match record.remote_address {
        Some(address) => args.push(Arg::Text(address.to_string())),
        None => args.push(Arg::NullText),
    };
    let expires_at = match record.expires_at {
        Some(expires_at) => args.push(Arg::Int(int_column("expires_at", expires_at)?)),
        None => args.push(Arg::NullInt),
    };
    let first_seen = args.push(Arg::NaiveTimestamp(now.naive_utc()));

    Ok(format!(
        "({id}, {pubkey}, {created_at}, {kind}, {tags}::jsonb, {content}, {signature}, \
         {remote_address}::text::inet, {expires_at}, {first_seen})"
    ))
}

fn push_upsert_values(
    args: &mut Args,
    record: &EventRecord,
    now: DateTime<Utc>,
) -> Result<String, StorageError> {
    let insert = push_insert_values(args, record, now)?;
    let deduplication =
        serde_json::to_string(&record.deduplication()).map_err(|_| StorageError::InvalidRow {
            table: "events",
            column: "event_deduplication",
            value: "the deduplication value is not JSON".to_owned(),
        })?;
    let deduplication = args.push(Arg::Text(deduplication));

    let insert = insert.strip_suffix(')').unwrap_or(&insert);
    // The upsert tuple carries two more columns than the insert tuple.
    Ok(format!("{insert}, {deduplication}::jsonb, NULL)"))
}

fn tags_json(record: &EventRecord) -> Result<String, StorageError> {
    serde_json::to_string(&record.event.tags).map_err(|_| StorageError::InvalidRow {
        table: "events",
        column: "event_tags",
        value: "the tags are not a JSON array".to_owned(),
    })
}

/// A stream of stored events, mapping each driver row.
///
/// Postgres streams one query over rows it has already read, so it has no slot it selected and
/// could not read: every item is [`StreamedEvent::Record`] and the marker never appears here.
struct EventStream<'a> {
    inner: Pin<Box<dyn Stream<Item = Result<PgRow, sqlx::Error>> + Send + 'a>>,
}

impl Stream for EventStream<'_> {
    type Item = Result<StreamedEvent, StorageError>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match this.inner.as_mut().poll_next(context) {
            Poll::Ready(Some(Ok(row))) => Poll::Ready(Some(
                super::rows::event_record(&row).map(StreamedEvent::Record),
            )),
            Poll::Ready(Some(Err(error))) => Poll::Ready(Some(Err(StorageError::Database(error)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A stream of reconciliation items, mapping each driver row.
struct ReconciliationStream<'a> {
    inner: Pin<Box<dyn Stream<Item = Result<PgRow, sqlx::Error>> + Send + 'a>>,
}

impl Stream for ReconciliationStream<'_> {
    type Item = Result<ReconciliationItem, StorageError>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match this.inner.as_mut().poll_next(context) {
            Poll::Ready(Some(Ok(row))) => Poll::Ready(Some(super::rows::reconciliation_item(&row))),
            Poll::Ready(Some(Err(error))) => Poll::Ready(Some(Err(StorageError::Database(error)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A stream of whole stored rows, mapping each driver row (`scan_live`'s item type: a slot this
/// query selected is a row by the time the server answered, so there is no marker to carry).
struct RecordStream<'a> {
    inner: Pin<Box<dyn Stream<Item = Result<PgRow, sqlx::Error>> + Send + 'a>>,
}

impl Stream for RecordStream<'_> {
    type Item = Result<EventRecord, StorageError>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match this.inner.as_mut().poll_next(context) {
            Poll::Ready(Some(Ok(row))) => Poll::Ready(Some(super::rows::event_record(&row))),
            Poll::Ready(Some(Err(error))) => Poll::Ready(Some(Err(StorageError::Database(error)))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn the_retention_whitelist_deduplicates_and_always_keeps_kind_62() {
        let whitelist = retention_kinds(Some(&[
            KindSelector::Single(Kind(1)),
            KindSelector::Range([Kind(1), Kind(1)]),
            KindSelector::Single(Kind(62)),
            KindSelector::Single(Kind(1)),
        ]));
        assert_eq!(
            whitelist,
            vec![
                KindSelector::Single(Kind(1)),
                KindSelector::Range([Kind(1), Kind(1)]),
                KindSelector::Single(Kind(62)),
            ]
        );

        let default = retention_kinds(None);
        assert_eq!(default, vec![KindSelector::Single(Kind(62))]);
    }

    #[test]
    fn the_retention_whitelist_clause_names_kinds_and_ranges() {
        let mut args = Args::default();
        let clause = push_retention_kinds(
            &mut args,
            &[
                KindSelector::Single(Kind(1)),
                KindSelector::Range([Kind(10_000), Kind(19_999)]),
            ],
        );
        assert_eq!(clause, "event_kind = $1 OR event_kind BETWEEN $2 AND $3");
        assert_eq!(args.len(), 3);
    }
}
