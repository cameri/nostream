//! `peering ledger`: read-only inspection of both LMDB peering-payment row versions.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.
//!
//! The fixture writes one version-1 row (empty settlement history) and one version-2 row
//! (non-empty `settled_invoice_ids`) through the migration target, closes the writable
//! environment, then drives the spawned binary against the retained store. The test checks
//! both rows are listed with history intact and that the store's data file and tree do not
//! change.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use chrono::{DateTime, TimeZone, Utc};
use heed::types::Bytes;
use nostream_core::Pubkey;
use nostream_storage::LmdbBackend;
use nostream_storage::migration::{MigrationRow, MigrationTarget};
use nostream_storage::repositories::{
    PeeringPayment, PeeringPaymentDirection, PeeringPaymentStatus,
};

fn payment(peer: [u8; 32], history: Vec<&str>) -> PeeringPayment {
    let epoch = DateTime::UNIX_EPOCH;
    PeeringPayment {
        peer_pubkey: Pubkey::from_byte_array(peer),
        direction: PeeringPaymentDirection::Sell,
        status: PeeringPaymentStatus::Active,
        current_invoice_id: Some("current-invoice".to_owned()),
        renewal_invoice_id: None,
        period_start: Some(epoch),
        period_end: Some(Utc.timestamp_opt(1_767_225_600, 0).unwrap()),
        term_amount_msats: Some(21_000),
        term_period_seconds: Some(2_592_000),
        last_settled_invoice_id: history.last().map(|id| (*id).to_owned()),
        last_settled_at: Some(epoch),
        last_checked_at: Some(epoch),
        last_error: None,
        created_at: epoch,
        updated_at: epoch,
        settled_invoice_ids: history.into_iter().map(str::to_owned).collect(),
    }
}

fn peering_values(backend: &LmdbBackend) -> Vec<(Vec<u8>, Vec<u8>)> {
    let transaction = backend.env().read_txn().expect("a read transaction");
    let database = backend
        .env()
        .open_database::<Bytes, Bytes>(&transaction, Some("peering_payments"))
        .expect("the peering_payments database opens")
        .expect("the peering_payments database exists");
    database
        .iter(&transaction)
        .expect("the database iterates")
        .map(|entry| {
            let (key, value) = entry.expect("a stored entry");
            (key.to_vec(), value.to_vec())
        })
        .collect()
}

fn tree_snapshot(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, directory: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(directory).expect("the directory reads") {
            let entry = entry.expect("an entry reads");
            let path = entry.path();
            let relative = path
                .strip_prefix(base)
                .expect("the entry is under the snapshot root")
                .to_path_buf();
            if relative == Path::new("lmdb").join("lock.mdb") {
                continue;
            }
            let file_type = entry.file_type().expect("the entry's type");
            if file_type.is_dir() {
                out.insert(relative, Vec::new());
                walk(base, &path, out);
            } else if file_type.is_file() {
                out.insert(relative, std::fs::read(&path).expect("the file reads"));
            } else {
                out.insert(relative, format!("special:{file_type:?}").into_bytes());
            }
        }
    }

    let mut snapshot = BTreeMap::new();
    walk(path, path, &mut snapshot);
    snapshot
}

async fn seeded_store(directory: &Path) {
    let backend = LmdbBackend::open(directory).await.expect("the store opens");
    let rows = [
        MigrationRow::PeeringPayment(payment([1; 32], Vec::new())),
        MigrationRow::PeeringPayment(payment([2; 32], vec!["invoice-a", "invoice-b"])),
    ];
    assert_eq!(backend.write_batch(&rows).await.expect("the rows write"), 2);

    let values = peering_values(&backend);
    assert_eq!(values.len(), 2, "two seller ledger rows are stored");
    let versions: Vec<u8> = values.iter().map(|(_, value)| value[0]).collect();
    assert_eq!(
        versions,
        vec![1, 2],
        "the fixture holds one version-1 empty-history row and one version-2 history row"
    );

    let environment = backend.env().clone();
    drop(backend);
    environment.prepare_for_closing().wait();
}

fn run_ledger(directory: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["peering", "ledger", "--data-dir"])
        .arg(directory)
        .args(args)
        .env_clear()
        .output()
        .expect("the binary runs")
}

#[tokio::test]
async fn lists_version_1_and_version_2_rows_with_history_without_writing() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    seeded_store(directory.path()).await;

    let data_file = nostream_storage::backend::store_file(directory.path());
    let before_data = std::fs::read(&data_file).expect("data.mdb reads");
    let before_tree = tree_snapshot(directory.path());

    let output = run_ledger(directory.path(), &[]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let empty_peer = Pubkey::from_byte_array([1; 32]);
    let history_peer = Pubkey::from_byte_array([2; 32]);
    assert!(text.contains("Peering seller-ledger rows: 2"), "{text}");
    assert!(
        text.contains(&format!("peer_pubkey: {empty_peer}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("peer_pubkey: {history_peer}")),
        "{text}"
    );
    assert!(
        text.contains("settled_invoice_ids: none"),
        "the version-1 row renders its empty history: {text}"
    );
    assert!(
        text.contains("settled_invoice_ids: invoice-a, invoice-b"),
        "the version-2 row renders its full history: {text}"
    );
    assert!(
        text.contains("last_settled_invoice_id: invoice-b"),
        "the version-2 summary settles on the latest invoice: {text}"
    );
    assert!(text.contains("status: active"), "{text}");
    assert!(text.contains("term_period_seconds: 2592000"), "{text}");

    let json_output = run_ledger(directory.path(), &["--json"]);
    assert_eq!(
        json_output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&json_output.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&json_output.stdout).expect("the JSON output parses");
    let rows = parsed.as_array().expect("an array of rows");
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| row["settled_invoice_ids"] == serde_json::json!(["invoice-a", "invoice-b"])),
        "the JSON row keeps the settlement history: {parsed}"
    );
    assert!(
        rows.iter()
            .any(|row| row["settled_invoice_ids"] == serde_json::json!([])),
        "the JSON row keeps the empty history: {parsed}"
    );

    assert_eq!(
        std::fs::read(&data_file).expect("data.mdb still reads"),
        before_data,
        "inspection must not mutate data.mdb"
    );
    assert_eq!(
        tree_snapshot(directory.path()),
        before_tree,
        "inspection must not create or rewrite files other than lmdb/lock.mdb"
    );
}

#[test]
fn a_missing_data_dir_is_refused_without_opening_a_store() {
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["peering", "ledger"])
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("the lmdb backend needs --data-dir <path>"),
        "the refusal names the required option: {stderr}"
    );
}

#[test]
fn failures_under_json_use_the_error_envelope() {
    let missing_data_dir = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["peering", "ledger", "--json"])
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(missing_data_dir.status.code(), Some(1));
    let envelope: serde_json::Value = serde_json::from_slice(&missing_data_dir.stderr)
        .expect("the refused --json run emits the error envelope");
    assert_eq!(
        envelope["error"]["message"],
        serde_json::json!("the lmdb backend needs --data-dir <path>")
    );
    assert_eq!(envelope["error"]["code"], serde_json::json!(1));

    let directory = tempfile::tempdir().expect("a temporary directory");
    let missing_store = directory.path().join("missing-store");
    let store_error = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["peering", "ledger", "--json", "--data-dir"])
        .arg(&missing_store)
        .env_clear()
        .output()
        .expect("the binary runs");
    assert_eq!(store_error.status.code(), Some(1));
    let envelope: serde_json::Value = serde_json::from_slice(&store_error.stderr)
        .expect("a store refusal under --json emits the error envelope");
    assert_eq!(envelope["error"]["code"], serde_json::json!(1));
    assert!(
        envelope["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("lmdb")),
        "the envelope carries the store error: {envelope}"
    );
}
