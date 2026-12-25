//! `peering ledger`: read-only inspection of the seller ledger in a retained LMDB store.
//!
//! The command opens the store through [`LmdbBackend::open_existing`], so it creates and
//! mutates no rows and needs no writable open. It reads both the version-1 rows written with
//! empty settlement history and the version-2 rows carrying `settled_invoice_ids`, giving an
//! operator the ledger listing after a binary rollback without relying on the older binary's
//! decoder (`docs/rewrite/decisions/0011-lmdb-backend.md`, #1609).

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use nostream_storage::LmdbBackend;
use nostream_storage::repositories::{PeeringPayment, PeeringPaymentRepository};

use crate::app::Context;
use crate::config::CommandOutput;
use crate::error::CliError;

/// The store root the operator names with `--data-dir`.
pub const DATA_DIR_REQUIRED: &str = "the lmdb backend needs --data-dir <path>";

/// The parsed `peering ledger` flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LedgerOptions {
    /// The store root (the LMDB environment lives under `<DIR>/lmdb`).
    pub data_dir: Option<PathBuf>,
    /// Print the rows as JSON instead of the text listing.
    pub json: bool,
}

/// Runs `peering ledger` on a runtime the command owns.
///
/// Every failure after accepting `--json` is returned in the capture's `{"error":{...}}`
/// envelope, validation and store-open/list refusals included (ADR 0015 D3).
pub fn run(context: &Context, options: &LedgerOptions) -> Result<CommandOutput, CliError> {
    run_inner(context, options).map_err(|error| error.enveloped(options.json))
}

fn run_inner(context: &Context, options: &LedgerOptions) -> Result<CommandOutput, CliError> {
    let Some(data_dir) = options.data_dir.as_deref() else {
        return Err(CliError::command(DATA_DIR_REQUIRED));
    };
    context.block_on(ledger(data_dir, options.json))
}

async fn ledger(data_dir: &Path, json: bool) -> Result<CommandOutput, CliError> {
    let backend = LmdbBackend::open_existing(data_dir)
        .await
        .map_err(|error| CliError::command(error.to_string()))?;
    let rows = PeeringPaymentRepository::list(&backend)
        .await
        .map_err(|error| CliError::command(error.to_string()))?;

    if json {
        let rendered = serde_json::to_string(&rows)
            .map_err(|error| CliError::command(format!("unable to render the ledger: {error}")))?;
        return Ok(CommandOutput::print(vec![rendered]));
    }

    let mut lines = vec![format!("Peering seller-ledger rows: {}", rows.len())];
    for (index, payment) in rows.iter().enumerate() {
        if index > 0 {
            lines.push(String::new());
        }
        lines.extend(format_payment(payment));
    }

    Ok(CommandOutput::print(lines))
}

/// One seller-ledger row as operator-readable key/value lines, preserving the full settlement
/// history; empty optionals render as `none`.
fn format_payment(payment: &PeeringPayment) -> Vec<String> {
    vec![
        format!("peer_pubkey: {}", payment.peer_pubkey),
        format!("  direction: {}", payment.direction.as_str()),
        format!("  status: {}", payment.status.as_str()),
        format!(
            "  current_invoice_id: {}",
            option_text(payment.current_invoice_id.as_deref())
        ),
        format!(
            "  renewal_invoice_id: {}",
            option_text(payment.renewal_invoice_id.as_deref())
        ),
        format!("  period_start: {}", time_text(payment.period_start)),
        format!("  period_end: {}", time_text(payment.period_end)),
        format!(
            "  term_amount_msats: {}",
            payment
                .term_amount_msats
                .map_or_else(|| "none".to_owned(), |value| value.to_string())
        ),
        format!(
            "  term_period_seconds: {}",
            payment
                .term_period_seconds
                .map_or_else(|| "none".to_owned(), |value| value.to_string())
        ),
        format!(
            "  last_settled_invoice_id: {}",
            option_text(payment.last_settled_invoice_id.as_deref())
        ),
        format!("  last_settled_at: {}", time_text(payment.last_settled_at)),
        format!(
            "  settled_invoice_ids: {}",
            if payment.settled_invoice_ids.is_empty() {
                "none".to_owned()
            } else {
                payment.settled_invoice_ids.join(", ")
            }
        ),
        format!("  last_checked_at: {}", time_text(payment.last_checked_at)),
        format!(
            "  last_error: {}",
            option_text(payment.last_error.as_deref())
        ),
        format!("  created_at: {}", payment.created_at.to_rfc3339()),
        format!("  updated_at: {}", payment.updated_at.to_rfc3339()),
    ]
}

fn option_text(value: Option<&str>) -> &str {
    value.unwrap_or("none")
}

fn time_text(value: Option<DateTime<Utc>>) -> String {
    value.map_or_else(|| "none".to_owned(), |instant| instant.to_rfc3339())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use nostream_core::Pubkey;
    use nostream_storage::repositories::{PeeringPaymentDirection, PeeringPaymentStatus};

    fn payment() -> PeeringPayment {
        let epoch = DateTime::UNIX_EPOCH;
        PeeringPayment {
            peer_pubkey: Pubkey::from_byte_array([7; 32]),
            direction: PeeringPaymentDirection::Sell,
            status: PeeringPaymentStatus::Active,
            current_invoice_id: Some("inv-current".to_owned()),
            renewal_invoice_id: None,
            period_start: Some(epoch),
            period_end: Some(epoch),
            term_amount_msats: Some(21_000),
            term_period_seconds: Some(2_592_000),
            last_settled_invoice_id: Some("inv-b".to_owned()),
            last_settled_at: Some(epoch),
            last_checked_at: Some(epoch),
            last_error: None,
            created_at: epoch,
            updated_at: epoch,
            settled_invoice_ids: vec!["inv-a".to_owned(), "inv-b".to_owned()],
        }
    }

    #[test]
    fn the_listing_carries_all_fields_and_the_settlement_history() {
        let rendered = format_payment(&payment()).join("\n");
        assert!(rendered.contains("peer_pubkey: 070707"));
        assert!(rendered.contains("direction: sell"));
        assert!(rendered.contains("status: active"));
        assert!(rendered.contains("settled_invoice_ids: inv-a, inv-b"));
        assert!(rendered.contains("renewal_invoice_id: none"));
        assert!(rendered.contains("last_error: none"));
    }

    #[test]
    fn empty_history_is_shown_explicitly() {
        let mut row = payment();
        row.settled_invoice_ids.clear();
        let rendered = format_payment(&row).join("\n");
        assert!(rendered.contains("settled_invoice_ids: none"));
    }
}
