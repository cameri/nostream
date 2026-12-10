//! A malformed user settings file must serve on the defaults, not abort (R7's fallback rule).

// This integration-test target may unwrap: a failed assertion here is a failed test,
// which is the point. The allowance names this file rather than exempting test targets
// workspace-wide, so a new test file still has to ask.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;

use nostream_config::SettingsPaths;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .canonicalize()
        .expect("the workspace root exists")
}

#[test]
fn a_malformed_user_file_loads_the_defaults_with_findings() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "limits:\n  rateLimiter:\n    strategy: random\n",
    )
    .expect("write");

    let paths = SettingsPaths::from_config_dir(&workspace_root(), directory.path());
    let outcome = nostream_config::load(&paths).expect("the loader never refuses");

    assert!(outcome.used_defaults, "the defaults substitute");
    assert!(!outcome.issues.is_empty(), "the findings are reported");

    // The gate on the serve path (check=false): findings logged, no error.
    nostreamd::settings_gate::apply_settings_gate(&outcome, false).expect("serve continues");

    // The gate on the check path (check=true): findings are fatal. The unknown strategy is an
    // enum the typed parse cannot hold, so the walk's line and the class-level `$` line count
    // two (ADR 0032 D37).
    let error = nostreamd::settings_gate::apply_settings_gate(&outcome, true)
        .expect_err("check refuses an invalid document");
    assert!(matches!(
        error,
        nostreamd::DaemonError::InvalidSettings { count: 2 }
    ));
}

#[test]
fn a_zero_bound_is_an_issue_at_the_gate() {
    // A zero bound is a validator issue like any other, so it reaches the gate as one: the serve
    // path continues on the shipped defaults, the check path refuses it (#996, ADR 0008). The
    // document is otherwise valid, so the count is the bound's issue alone.
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "network:\n  frameMemoryBudgetBytes: 0\n",
    )
    .expect("write");

    let paths = SettingsPaths::from_config_dir(&workspace_root(), directory.path());
    let outcome = nostream_config::load(&paths).expect("the loader never refuses");

    assert!(outcome.used_defaults, "the defaults substitute");
    assert_eq!(
        outcome
            .issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["network.frameMemoryBudgetBytes: frameMemoryBudgetBytes must be greater than 0"],
        "the zero is the whole finding"
    );

    // The gate on the serve path (check=false): the finding is reported, no error.
    nostreamd::settings_gate::apply_settings_gate(&outcome, false).expect("serve continues");

    // The gate on the check path (check=true): the finding is fatal.
    let error = nostreamd::settings_gate::apply_settings_gate(&outcome, true)
        .expect_err("check refuses a zero bound");
    assert!(matches!(
        error,
        nostreamd::DaemonError::InvalidSettings { count: 1 }
    ));
}

#[test]
fn an_over_ceiling_bound_is_an_issue_at_the_gate() {
    // The ceiling is the zero rule's word at the other end: one key, one issue, the document
    // discarded whole, and the gate's two paths unchanged (#998, ADR 0009). The line carries the
    // key, the value the file states and the ceiling, because nothing else survives the
    // substitution.
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "network:\n  frameMemoryBudgetBytes: 1099511627777\n",
    )
    .expect("write");

    let paths = SettingsPaths::from_config_dir(&workspace_root(), directory.path());
    let outcome = nostream_config::load(&paths).expect("the loader never refuses");

    assert!(outcome.used_defaults, "the defaults substitute");
    assert_eq!(
        outcome
            .issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        [
            "network.frameMemoryBudgetBytes: the file states 1099511627777; \
             frameMemoryBudgetBytes must be at most 1099511627776"
        ],
        "the ceiling is the whole finding"
    );

    // The gate on the serve path (check=false): the finding is reported, no error.
    nostreamd::settings_gate::apply_settings_gate(&outcome, false).expect("serve continues");

    // The gate on the check path (check=true): the finding is fatal.
    let error = nostreamd::settings_gate::apply_settings_gate(&outcome, true)
        .expect_err("check refuses an over-ceiling bound");
    assert!(matches!(
        error,
        nostreamd::DaemonError::InvalidSettings { count: 1 }
    ));
}

#[test]
fn a_clean_document_passes_the_gate_both_ways() {
    let directory = tempfile::tempdir().expect("tempdir"); // empty config dir: no overrides
    let paths = SettingsPaths::from_config_dir(&workspace_root(), directory.path());
    let outcome = nostream_config::load(&paths).expect("load");
    assert!(!outcome.used_defaults);
    assert!(outcome.issues.is_empty());
    nostreamd::settings_gate::apply_settings_gate(&outcome, true).expect("check passes");
}

/// Loads one `settings.yaml` body into an outcome, the way the daemon's `run` sees it.
fn load_body(body: &str) -> nostream_config::LoadOutcome {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(directory.path().join("settings.yaml"), body).expect("write");
    let paths = SettingsPaths::from_config_dir(&workspace_root(), directory.path());
    nostream_config::load(&paths).expect("the loader never refuses")
}

#[test]
fn a_rejected_document_that_selected_lmdb_refuses_the_serve_path() {
    // The document names the store the deployment runs on and carries one bad field, so the
    // substitution would swap LMDB for the shipped Postgres. The gate must refuse it rather
    // than serve a store nobody selected (ADR 0022, #1305).
    let outcome =
        load_body("eventStore:\n  backend: lmdb\nlimits:\n  rateLimiter:\n    strategy: random\n");

    assert!(outcome.used_defaults, "the defaults substitute");
    let error = nostreamd::settings_gate::apply_settings_gate(&outcome, false)
        .expect_err("a discarded lmdb selection refuses the serve path");
    assert!(matches!(
        error,
        nostreamd::DaemonError::InvalidSettings { count: 2 }
    ));
}

#[test]
fn a_rejected_document_that_keeps_postgres_continues() {
    // The substitution keeps the backend the document named, so it is a no-op selection and
    // the serve path continues as it always has (ADR 0022's equality arm).
    let outcome = load_body(
        "eventStore:\n  backend: postgres\nlimits:\n  rateLimiter:\n    strategy: random\n",
    );

    assert!(outcome.used_defaults, "the defaults substitute");
    nostreamd::settings_gate::apply_settings_gate(&outcome, false).expect("serve continues");
    assert_eq!(
        nostream_storage::event_store::configured_backend(&outcome.settings),
        nostream_core::EventStoreBackend::Postgres,
        "the shipped backend is the one the document named"
    );
}

#[test]
fn a_document_that_cannot_be_parsed_still_serves_on_the_defaults() {
    // A document that does not parse has no readable selection, so the deliberate limitation
    // stands: it is reported and the daemon serves the shipped defaults (ADR 0022, D5).
    let outcome = load_body("eventStore: [\n");

    assert!(outcome.used_defaults, "the defaults substitute");
    assert_eq!(outcome.issues[0].path, "$", "the whole document failed");
    assert!(
        outcome.discarded_store_selection.is_none(),
        "there is no document to read a selection from"
    );
    nostreamd::settings_gate::apply_settings_gate(&outcome, false).expect("serve continues");
}

#[test]
fn a_document_that_fails_the_typed_fit_still_refuses_a_discarded_lmdb_selection() {
    // `fit` rejects the document after the shape walk approves it, so the selection must be
    // recorded on that arm too: otherwise the fit path silently swaps the store (ADR 0022).
    let outcome = load_body(
        "eventStore:\n  backend: lmdb\nlimits:\n  event:\n    pow:\n      periodMs: 1000.5\n",
    );

    assert!(outcome.used_defaults, "the defaults substitute");
    assert_eq!(
        outcome
            .issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["limits.event.pow.periodMs: must be a whole number"],
        "the walk approves the document and the fit names the number"
    );
    let error = nostreamd::settings_gate::apply_settings_gate(&outcome, false)
        .expect_err("the fit arm keeps the discarded selection");
    assert!(matches!(
        error,
        nostreamd::DaemonError::InvalidSettings { count: 1 }
    ));
}

#[test]
fn the_discarded_selection_names_only_a_selection_the_document_made() {
    // The merged document always holds `eventStore.backend: postgres`; the report must hold
    // what the operator's file said, so a document that names no store reports `None`.
    let without_store = load_body("limits:\n  rateLimiter:\n    strategy: random\n");
    assert!(
        without_store.discarded_store_selection.is_none(),
        "a document with no eventStore key named no store"
    );
    nostreamd::settings_gate::apply_settings_gate(&without_store, false).expect("serve continues");

    let with_store =
        load_body("eventStore:\n  backend: lmdb\nlimits:\n  rateLimiter:\n    strategy: random\n");
    let selection = with_store
        .discarded_store_selection
        .as_ref()
        .expect("the document selected a store");
    assert_eq!(selection.path, "eventStore.backend");
    assert_eq!(selection.value.as_deref(), Some("lmdb"));
    assert!(
        nostreamd::settings_gate::apply_settings_gate(&with_store, false).is_err(),
        "the discarded selection refuses the serve path"
    );
}
