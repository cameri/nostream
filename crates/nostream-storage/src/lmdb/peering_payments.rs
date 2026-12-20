//! `PeeringPaymentRepository` against LMDB. Mirrors
//! `src/repositories/peering-payment-repository.ts`.
//!
//! The payment rows live in `peering_payments` keyed by `(peer_pubkey, direction)` in the byte
//! form the schema's composite primary key uses: the 32-byte pubkey followed by one direction
//! byte. The sweep index `peering_payments_by_status_period_end` holds only seller-side rows
//! in `active` or `renewal_pending` with a non-null `period_end`, keyed by
//! `period_end ‖ peer_pubkey`; that partial membership is the status half of the schema's
//! `(status, period_end)` index (just as `invoices_pending` holds only pending invoices).

use chrono::{DateTime, Utc};
use heed::{RoTxn, RwTxn};
use nostream_core::Pubkey;

use super::Databases;
use super::encoding;
use super::rows;
use crate::error::StorageError;
use crate::repositories::{
    PeeringPayment, PeeringPaymentCursor, PeeringPaymentDirection, PeeringPaymentStatus,
    PeeringSettlementOutcome,
};

const SELL: u8 = 0;
const SWEEP_KEY_LEN: usize = 8 + 32;

/// The identity key `peer_pubkey ‖ direction`, the composite primary key in byte form.
fn identity_key(pubkey: &Pubkey, direction: PeeringPaymentDirection) -> Vec<u8> {
    crate::keys::peering_payment_key(pubkey, direction)
}

/// The sweep key `period_end ‖ peer_pubkey`, ordered as the schema's
/// `(period_end, peer_pubkey)` cursor contract.
fn sweep_key(period_end: DateTime<Utc>, peer_pubkey: &Pubkey) -> Vec<u8> {
    let mut key = Vec::with_capacity(SWEEP_KEY_LEN);
    key.extend_from_slice(&encoding::stamp_key(period_end));
    key.extend_from_slice(peer_pubkey.as_bytes());
    key
}

/// Whether a row belongs in the partial seller sweep index.
fn in_sweep(payment: &PeeringPayment) -> bool {
    payment.direction == PeeringPaymentDirection::Sell
        && matches!(
            payment.status,
            PeeringPaymentStatus::Active | PeeringPaymentStatus::RenewalPending
        )
        && payment.period_end.is_some()
}

fn load(
    txn: &RoTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
    direction: PeeringPaymentDirection,
) -> Result<Option<PeeringPayment>, StorageError> {
    let Some(value) = databases
        .peering_payments
        .get(txn, &identity_key(pubkey, direction))?
    else {
        return Ok(None);
    };
    rows::decode("peering_payments", value).map(Some)
}

/// `findByPeer`: the seller-side payment row for one peer.
pub(crate) fn find_by_peer(
    txn: &RoTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
) -> Result<Option<PeeringPayment>, StorageError> {
    load(txn, databases, pubkey, PeeringPaymentDirection::Sell)
}

/// `ensureRow`: inserts an unpaid sell row when one does not exist.
pub(crate) fn ensure_row(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let key = identity_key(pubkey, PeeringPaymentDirection::Sell);
    if databases.peering_payments.get(txn, &key)?.is_some() {
        return Ok(());
    }
    let now = encoding::micros(now);
    let payment = PeeringPayment {
        peer_pubkey: *pubkey,
        direction: PeeringPaymentDirection::Sell,
        status: PeeringPaymentStatus::Unpaid,
        current_invoice_id: None,
        renewal_invoice_id: None,
        period_start: None,
        period_end: None,
        term_amount_msats: None,
        term_period_seconds: None,
        last_settled_invoice_id: None,
        last_settled_at: None,
        last_checked_at: None,
        last_error: None,
        created_at: now,
        updated_at: now,
        settled_invoice_ids: Vec::new(),
    };
    let value = rows::encode("peering_payments", &payment)?;
    databases.peering_payments.put(txn, &key, &value)?;
    Ok(())
}

/// Writes one row exactly as the migration source carries it, maintaining the same partial
/// sweep index the repository's write path does. A replay of the same row writes the same key,
/// value and index entry.
pub(crate) fn write_migrated(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    payment: &PeeringPayment,
) -> Result<(), StorageError> {
    let key = identity_key(&payment.peer_pubkey, payment.direction);
    let previous = databases
        .peering_payments
        .get(txn, &key)?
        .map(|value| rows::decode("peering_payments", value))
        .transpose()?;
    if let Some(previous) = previous
        && in_sweep(&previous)
        && let Some(period_end) = previous.period_end
    {
        databases
            .peering_payments_by_status_period_end
            .delete(txn, &sweep_key(period_end, &previous.peer_pubkey))?;
    }
    let value = rows::encode("peering_payments", payment)?;
    databases.peering_payments.put(txn, &key, &value)?;
    if in_sweep(payment)
        && let Some(period_end) = payment.period_end
    {
        databases.peering_payments_by_status_period_end.put(
            txn,
            &sweep_key(period_end, &payment.peer_pubkey),
            &[],
        )?;
    }
    Ok(())
}

/// `save`: updates the mutable billing state of the existing row and moves its sweep entry.
pub(crate) fn save(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    payment: &PeeringPayment,
    now: DateTime<Utc>,
) -> Result<PeeringPayment, StorageError> {
    let key = identity_key(&payment.peer_pubkey, payment.direction);
    let Some(value) = databases.peering_payments.get(txn, &key)? else {
        return Err(StorageError::InvalidArgument {
            message: "peering payment row does not exist",
        });
    };
    let previous: PeeringPayment = rows::decode("peering_payments", value)?;
    let stored = PeeringPayment {
        peer_pubkey: previous.peer_pubkey,
        direction: previous.direction,
        status: payment.status,
        current_invoice_id: payment.current_invoice_id.clone(),
        renewal_invoice_id: payment.renewal_invoice_id.clone(),
        period_start: payment.period_start.map(encoding::micros),
        period_end: payment.period_end.map(encoding::micros),
        term_amount_msats: payment.term_amount_msats,
        term_period_seconds: payment.term_period_seconds,
        last_settled_invoice_id: payment.last_settled_invoice_id.clone(),
        last_settled_at: payment.last_settled_at.map(encoding::micros),
        last_checked_at: payment.last_checked_at.map(encoding::micros),
        last_error: payment.last_error.clone(),
        created_at: previous.created_at,
        updated_at: encoding::micros(now),
        settled_invoice_ids: payment.settled_invoice_ids.clone(),
    };
    let value = rows::encode("peering_payments", &stored)?;
    databases.peering_payments.put(txn, &key, &value)?;

    if in_sweep(&previous)
        && let Some(period_end) = previous.period_end
    {
        databases
            .peering_payments_by_status_period_end
            .delete(txn, &sweep_key(period_end, &previous.peer_pubkey))?;
    }
    if in_sweep(&stored)
        && let Some(period_end) = stored.period_end
    {
        databases.peering_payments_by_status_period_end.put(
            txn,
            &sweep_key(period_end, &stored.peer_pubkey),
            &[],
        )?;
    }
    Ok(stored)
}

/// Applies one paid peering invoice to the seller row in the caller's write transaction.
///
/// The read, transition and save share one transaction, and the transition checks
/// `last_settled_invoice_id`, so a duplicate settlement returns
/// [`PeeringSettlementOutcome::Duplicate`] without moving the period or the sweep entry.
#[allow(clippy::too_many_arguments)]
pub(crate) fn settle_invoice(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    peer_pubkey: &Pubkey,
    invoice_id: &str,
    amount_paid_msats: i64,
    term_amount_msats: i64,
    term_period_seconds: i32,
    settled_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<PeeringSettlementOutcome, StorageError> {
    let Some(payment) = load(txn, databases, peer_pubkey, PeeringPaymentDirection::Sell)? else {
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
            let stored = save(txn, databases, &payment, now)?;
            Ok(PeeringSettlementOutcome::Applied(stored))
        }
        PeeringSettlementOutcome::Underpaid(payment) => {
            let stored = save(txn, databases, &payment, now)?;
            Ok(PeeringSettlementOutcome::Underpaid(stored))
        }
    }
}

/// `list`: the seller-side rows in peer-pubkey order.
pub(crate) fn list(
    txn: &RoTxn<'_>,
    databases: &Databases,
) -> Result<Vec<PeeringPayment>, StorageError> {
    let mut payments = Vec::new();
    for entry in databases.peering_payments.iter(txn)? {
        let (key, value) = entry?;
        if key.get(32) != Some(&SELL) {
            continue;
        }
        payments.push(rows::decode("peering_payments", value)?);
    }
    Ok(payments)
}

/// One page of seller-side relationships whose period ends by `before`, ordered by
/// `(period_end, peer_pubkey)` and resuming strictly after the cursor key.
fn page_ending_by(
    txn: &RoTxn<'_>,
    databases: &Databases,
    before: DateTime<Utc>,
    limit: u64,
    after: Option<PeeringPaymentCursor>,
) -> Result<Vec<PeeringPayment>, StorageError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let cutoff = encoding::stamp_key(encoding::micros(before));
    let start =
        after.map(|cursor| sweep_key(encoding::micros(cursor.period_end), &cursor.peer_pubkey));
    let bounds = encoding::resume_bounds(start.as_deref(), &[], &[]);
    let mut payments = Vec::new();
    for entry in databases
        .peering_payments_by_status_period_end
        .range(txn, &bounds)?
    {
        let (key, _) = entry?;
        let period_key = key.get(..8).ok_or_else(|| {
            encoding::invalid(
                "peering_payments_by_status_period_end",
                format!("a key of {} bytes", key.len()),
            )
        })?;
        if period_key > &cutoff[..] {
            break;
        }
        let peer_bytes = key.get(8..SWEEP_KEY_LEN).ok_or_else(|| {
            encoding::invalid(
                "peering_payments_by_status_period_end",
                format!("a key of {} bytes", key.len()),
            )
        })?;
        let peer_pubkey = encoding::pubkey_from(peer_bytes)?;
        let Some(value) = databases.peering_payments.get(
            txn,
            &identity_key(&peer_pubkey, PeeringPaymentDirection::Sell),
        )?
        else {
            continue;
        };
        let payment: PeeringPayment = rows::decode("peering_payments", value)?;
        if !in_sweep(&payment) {
            continue;
        }
        payments.push(payment);
        if payments.len() as u64 >= limit {
            break;
        }
    }
    Ok(payments)
}

/// `findDueForRenewal`: active or renewal-pending seller rows whose period ends by `before`.
pub(crate) fn find_due_for_renewal(
    txn: &RoTxn<'_>,
    databases: &Databases,
    before: DateTime<Utc>,
    limit: u64,
    after: Option<PeeringPaymentCursor>,
) -> Result<Vec<PeeringPayment>, StorageError> {
    page_ending_by(txn, databases, before, limit, after)
}

/// `findPeriodEnded`: active or renewal-pending seller rows whose period ended by `now`.
pub(crate) fn find_period_ended(
    txn: &RoTxn<'_>,
    databases: &Databases,
    now: DateTime<Utc>,
    limit: u64,
    after: Option<PeeringPaymentCursor>,
) -> Result<Vec<PeeringPayment>, StorageError> {
    page_ending_by(txn, databases, now, limit, after)
}
