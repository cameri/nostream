//! `PeeringPaymentRepository` against Postgres. Mirrors
//! `src/repositories/peering-payment-repository.ts`.

use chrono::{DateTime, Utc};
use nostream_core::Pubkey;
use sqlx::Executor;
use sqlx::postgres::Postgres;

use super::{Arg, Args, EventQuery};
use crate::error::StorageError;
use crate::repositories::{
    PeeringPayment, PeeringPaymentCursor, PeeringPaymentDirection, PeeringPaymentStatus,
    PeeringSettlementOutcome,
};

pub(super) const PEERING_PAYMENT_COLUMNS: &str = "peer_pubkey, direction, status, \
current_invoice_id, renewal_invoice_id, period_start, period_end, term_amount_msats, \
term_period_seconds, last_settled_invoice_id, last_settled_at, last_checked_at, last_error, \
created_at, updated_at, settled_invoice_ids";

/// `findByPeer`: the seller-side payment row for one peer.
pub(crate) async fn find_by_peer<'e, E>(
    executor: E,
    pubkey: &Pubkey,
) -> Result<Option<PeeringPayment>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let peer_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let direction_slot = args.push(Arg::Text(PeeringPaymentDirection::Sell.as_str().to_owned()));
    let sql = format!(
        "SELECT {PEERING_PAYMENT_COLUMNS} FROM peering_payments \
         WHERE peer_pubkey = {peer_slot} AND direction = {direction_slot}"
    );
    let row = EventQuery { sql, args }
        .into_query()
        .fetch_optional(executor)
        .await?;

    row.as_ref().map(super::rows::peering_payment).transpose()
}

/// `ensureRow`: inserts an unpaid sell row when one does not exist.
pub(crate) async fn ensure_row<'e, E>(executor: E, pubkey: &Pubkey) -> Result<(), StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let peer_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let direction_slot = args.push(Arg::Text(PeeringPaymentDirection::Sell.as_str().to_owned()));
    let status_slot = args.push(Arg::Text(PeeringPaymentStatus::Unpaid.as_str().to_owned()));
    let sql = format!(
        "INSERT INTO peering_payments (peer_pubkey, direction, status) \
         VALUES ({peer_slot}, {direction_slot}, {status_slot}) \
         ON CONFLICT (peer_pubkey, direction) DO NOTHING"
    );
    EventQuery { sql, args }
        .into_query()
        .execute(executor)
        .await?;
    Ok(())
}

/// `lockByPeer`: the seller-side payment row, locked `FOR UPDATE`.
pub(crate) async fn lock_by_peer<'e, E>(
    executor: E,
    pubkey: &Pubkey,
) -> Result<Option<PeeringPayment>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let peer_slot = args.push(Arg::Bytes(pubkey.as_bytes().to_vec()));
    let direction_slot = args.push(Arg::Text(PeeringPaymentDirection::Sell.as_str().to_owned()));
    let sql = format!(
        "SELECT {PEERING_PAYMENT_COLUMNS} FROM peering_payments \
         WHERE peer_pubkey = {peer_slot} AND direction = {direction_slot} FOR UPDATE"
    );
    let row = EventQuery { sql, args }
        .into_query()
        .fetch_optional(executor)
        .await?;

    row.as_ref().map(super::rows::peering_payment).transpose()
}

/// `save`: updates the mutable billing state of one payment row.
pub(crate) async fn save<'e, E>(
    executor: E,
    payment: &PeeringPayment,
    now: DateTime<Utc>,
) -> Result<PeeringPayment, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let status_slot = args.push(Arg::Text(payment.status.as_str().to_owned()));
    let current_invoice_slot = optional_text(&mut args, payment.current_invoice_id.as_deref());
    let renewal_invoice_slot = optional_text(&mut args, payment.renewal_invoice_id.as_deref());
    let period_start_slot = optional_timestamp(&mut args, payment.period_start);
    let period_end_slot = optional_timestamp(&mut args, payment.period_end);
    let term_amount_slot = match payment.term_amount_msats {
        Some(amount) => args.push(Arg::BigInt(amount)),
        None => args.push(Arg::NullBigInt),
    };
    let term_period_slot = match payment.term_period_seconds {
        Some(seconds) => args.push(Arg::Int(seconds)),
        None => args.push(Arg::NullInt),
    };
    let last_settled_invoice_slot =
        optional_text(&mut args, payment.last_settled_invoice_id.as_deref());
    let last_settled_slot = optional_timestamp(&mut args, payment.last_settled_at);
    let last_checked_slot = optional_timestamp(&mut args, payment.last_checked_at);
    let last_error_slot = optional_text(&mut args, payment.last_error.as_deref());
    let settled_invoices_slot = args.push(Arg::TextList(payment.settled_invoice_ids.clone()));
    let updated_slot = args.push(Arg::Timestamp(now));
    let peer_slot = args.push(Arg::Bytes(payment.peer_pubkey.as_bytes().to_vec()));
    let direction_slot = args.push(Arg::Text(payment.direction.as_str().to_owned()));

    let sql = format!(
        "UPDATE peering_payments SET status = {status_slot}, \
         current_invoice_id = {current_invoice_slot}, \
         renewal_invoice_id = {renewal_invoice_slot}, \
         period_start = {period_start_slot}, period_end = {period_end_slot}, \
         term_amount_msats = {term_amount_slot}, \
         term_period_seconds = {term_period_slot}, \
         last_settled_invoice_id = {last_settled_invoice_slot}, \
         last_settled_at = {last_settled_slot}, \
         last_checked_at = {last_checked_slot}, last_error = {last_error_slot}, \
         settled_invoice_ids = {settled_invoices_slot}, updated_at = {updated_slot} \
         WHERE peer_pubkey = {peer_slot} AND direction = {direction_slot}"
    );
    let result = EventQuery { sql, args }
        .into_query()
        .execute(executor)
        .await?;
    if result.rows_affected() != 1 {
        return Err(StorageError::InvalidArgument {
            message: "peering payment row does not exist",
        });
    }

    Ok(PeeringPayment {
        updated_at: now,
        ..payment.clone()
    })
}

/// The SQLSTATE PostgreSQL reports when a serializable transaction's snapshot lost a
/// concurrent update and the whole transaction must be retried.
const SERIALIZATION_FAILURE: &str = "40001";

/// Whether `error` is a PostgreSQL serialization failure (SQLSTATE 40001).
pub(crate) fn is_serialization_failure(error: &StorageError) -> bool {
    matches!(
        error,
        StorageError::Database(sqlx::Error::Database(database))
            if database.code().as_deref() == Some(SERIALIZATION_FAILURE)
    )
}

/// Applies one paid peering invoice to the seller row inside the caller's transaction.
///
/// The row is locked `FOR UPDATE` and the transition runs through
/// [`crate::records::settle_peering_payment`], so a duplicate settlement sees the first
/// settlement and leaves it unchanged. A missing seller row is an invalid argument, matching
/// `save`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn settle_invoice(
    connection: &mut sqlx::PgConnection,
    peer_pubkey: &Pubkey,
    invoice_id: &str,
    amount_paid_msats: i64,
    term_amount_msats: i64,
    term_period_seconds: i32,
    settled_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<PeeringSettlementOutcome, StorageError> {
    let Some(payment) = lock_by_peer(&mut *connection, peer_pubkey).await? else {
        return Err(StorageError::InvalidArgument {
            message: "peering payment row does not exist",
        });
    };
    match crate::records::settle_peering_payment(
        &payment,
        invoice_id,
        amount_paid_msats,
        term_amount_msats,
        term_period_seconds,
        settled_at,
    )? {
        PeeringSettlementOutcome::Duplicate(payment) => {
            Ok(PeeringSettlementOutcome::Duplicate(payment))
        }
        PeeringSettlementOutcome::Applied(payment) => {
            let stored = save(&mut *connection, &payment, now).await?;
            Ok(PeeringSettlementOutcome::Applied(stored))
        }
        PeeringSettlementOutcome::Underpaid(payment) => {
            let stored = save(&mut *connection, &payment, now).await?;
            Ok(PeeringSettlementOutcome::Underpaid(stored))
        }
    }
}

/// `list`: the seller-side payment rows, ordered by peer pubkey.
pub(crate) async fn list<'e, E>(executor: E) -> Result<Vec<PeeringPayment>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let direction_slot = args.push(Arg::Text(PeeringPaymentDirection::Sell.as_str().to_owned()));
    let sql = format!(
        "SELECT {PEERING_PAYMENT_COLUMNS} FROM peering_payments \
         WHERE direction = {direction_slot} ORDER BY peer_pubkey ASC"
    );
    let rows = EventQuery { sql, args }
        .into_query()
        .fetch_all(executor)
        .await?;

    rows.iter().map(super::rows::peering_payment).collect()
}

/// One page of seller-side relationships whose period ends by `before`, ordered by
/// `(period_end, peer_pubkey)`. The ordering is part of the contract: the sweep resumes
/// after the last row of the page, so it must be total and stable even when rows leave
/// the result set between pages.
async fn page_ending_by<'e, E>(
    executor: E,
    before: DateTime<Utc>,
    limit: u64,
    after: Option<PeeringPaymentCursor>,
) -> Result<Vec<PeeringPayment>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    let mut args = Args::default();
    let direction_slot = args.push(Arg::Text(PeeringPaymentDirection::Sell.as_str().to_owned()));
    let active_slot = args.push(Arg::Text(PeeringPaymentStatus::Active.as_str().to_owned()));
    let renewal_slot = args.push(Arg::Text(
        PeeringPaymentStatus::RenewalPending.as_str().to_owned(),
    ));
    let before_slot = args.push(Arg::Timestamp(before));
    let cursor_clause = match after {
        Some(cursor) => {
            let period_slot = args.push(Arg::Timestamp(cursor.period_end));
            let peer_slot = args.push(Arg::Bytes(cursor.peer_pubkey.as_bytes().to_vec()));
            format!(
                " AND (period_end > {period_slot} OR \
                 (period_end = {period_slot} AND peer_pubkey > {peer_slot}))"
            )
        }
        None => String::new(),
    };
    let limit_slot = args.push(Arg::BigInt(limit as i64));
    let sql = format!(
        "SELECT {PEERING_PAYMENT_COLUMNS} FROM peering_payments \
         WHERE direction = {direction_slot} \
         AND status IN ({active_slot}, {renewal_slot}) \
         AND period_end IS NOT NULL AND period_end <= {before_slot}{cursor_clause} \
         ORDER BY period_end ASC, peer_pubkey ASC LIMIT {limit_slot}"
    );
    let rows = EventQuery { sql, args }
        .into_query()
        .fetch_all(executor)
        .await?;

    rows.iter().map(super::rows::peering_payment).collect()
}

/// `findDueForRenewal`: active or renewal-pending rows whose period ends by `before`.
pub(crate) async fn find_due_for_renewal<'e, E>(
    executor: E,
    before: DateTime<Utc>,
    limit: u64,
    after: Option<PeeringPaymentCursor>,
) -> Result<Vec<PeeringPayment>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    page_ending_by(executor, before, limit, after).await
}

/// `findPeriodEnded`: active or renewal-pending rows whose period ended by `now`.
pub(crate) async fn find_period_ended<'e, E>(
    executor: E,
    now: DateTime<Utc>,
    limit: u64,
    after: Option<PeeringPaymentCursor>,
) -> Result<Vec<PeeringPayment>, StorageError>
where
    E: Executor<'e, Database = Postgres>,
{
    page_ending_by(executor, now, limit, after).await
}

fn optional_text(args: &mut Args, value: Option<&str>) -> String {
    match value {
        Some(value) => args.push(Arg::Text(value.to_owned())),
        None => args.push(Arg::NullText),
    }
}

fn optional_timestamp(args: &mut Args, value: Option<DateTime<Utc>>) -> String {
    match value {
        Some(value) => args.push(Arg::Timestamp(value)),
        None => args.push(Arg::NullTimestamp),
    }
}
