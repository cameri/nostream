//! A validation warning renders one physical line per finding: the admin state's `log_issues`
//! escapes the rendered `Issue`, so an operator-controlled key cannot forge a log line (#1453,
//! ADR 0022 D4).
//!
//! The capture helper is copied from `crates/nostream-services/tests/scheduler.rs`: the admin
//! crate's only dev-dependency is `tempfile`, and adding `tracing-subscriber` there would be a
//! manifest change this row forbids, while `nostreamd` already depends on the admin crate,
//! `tracing` and `tracing-subscriber`.

// This integration-test target may unwrap: a failing assertion here is a failed test,
// which is the point. The allowance names this file rather than exempting test targets
// workspace-wide, so a new test file still has to ask.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::FromRequestParts;
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use nostream_admin::controllers::request_context::{RequestDocument, RequestSettings};
use nostream_admin::controllers::with_admin_controller_request_handler::HandlerError;
use nostream_admin::state::{AdminState, AdminStateConfig, GrafanaSettings};
use nostream_core::clock::TestClock;
use nostream_core::nip05::Nip05Fetch;
use nostream_services::{HttpClient, ReqwestClient};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the workspace root exists")
}

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend_from_slice(bytes);

        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
    type Writer = Buffer;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[test]
fn a_validation_warning_renders_one_line() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "eventStore:\n  \"back\\nend\": lmdb\n",
    )
    .expect("write");

    let defaults =
        nostream_config::load_defaults(&workspace_root().join("resources/default-settings.yaml"))
            .expect("the shipped defaults load");
    let user = nostream_config::load_user_settings(directory.path())
        .expect("the user document loads")
        .expect("the fixture wrote one");
    let merged = nostream_config::merge(&defaults, &user);

    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .finish();
    {
        let _guard = tracing::subscriber::set_default(subscriber);
        nostream_admin::state::log_validation(&merged, &defaults);
    }

    let captured = String::from_utf8(buffer.0.lock().unwrap().clone()).expect("utf-8");
    let lines: Vec<&str> = captured.lines().collect();
    assert_eq!(lines.len(), 1, "one event, one line: {captured:?}");
    let line = lines[0];
    assert!(
        line.contains("issue=eventStore.back\\nend"),
        "the key is escaped: {line:?}"
    );
    assert!(
        line.contains("the settings document does not validate"),
        "the event's message is unchanged: {line:?}"
    );
    assert!(
        !line.chars().any(char::is_control),
        "no raw control character: {line:?}"
    );
    assert!(!line.contains('\u{202e}'), "no bidi mark: {line:?}");
    assert!(
        !line.contains("eventStore.back\\\\nend"),
        "the escape is not doubled: {line:?}"
    );
}

/// The admin state over one config directory and defaults file, with only the seams
/// `settings()` reaches: it reads two YAML files and opens no store (#1473).
fn state_over(config_dir: &std::path::Path, default_settings_file: PathBuf) -> AdminState {
    let mut paths = nostream_config::SettingsPaths::from_config_dir(&workspace_root(), config_dir);
    paths.default_settings_file = default_settings_file;
    let client = Arc::new(ReqwestClient::new().expect("an HTTP client"));
    let http: Arc<dyn HttpClient> = client.clone();
    let fetch: Arc<dyn Nip05Fetch> = client;
    AdminState::new(AdminStateConfig {
        paths,
        resources_root: workspace_root().join("resources"),
        secret: None,
        stores: Arc::new(nostream_services::unavailable::stores()),
        http,
        fetch,
        limiter: None,
        login_verifier: None,
        clock: Arc::new(TestClock::new(1_700_000_000_000)),
        grafana: GrafanaSettings::default(),
        metrics_interval: Duration::from_secs(5),
        worker_type: "primary".to_owned(),
        worker_index: None,
        worker_count_override: None,
        password_override: None,
        metrics: None,
    })
}

/// A walk-clean document that does not fit the typed schema is named once: the fallback logs
/// the **operator's** finding, escaped and saying the shipped defaults serve, and a second
/// request with the same rendering logs nothing (#1473, V21/V22).
#[tokio::test]
async fn a_non_fitting_document_logs_the_operator_issue_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "network:\n  maxPayloadSize: -1\n",
    )
    .expect("write");
    let defaults = workspace_root().join("resources/default-settings.yaml");
    let state = state_over(directory.path(), defaults);

    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .finish();
    {
        let _guard = tracing::subscriber::set_default(subscriber);
        assert!(state.settings().is_ok(), "the shipped defaults serve");
        assert!(state.settings().is_ok(), "the shipped defaults serve");
    }

    let captured = String::from_utf8(buffer.0.lock().unwrap().clone()).expect("utf-8");
    let lines: Vec<&str> = captured.lines().collect();
    assert_eq!(lines.len(), 1, "one event, one line: {captured:?}");
    let line = lines[0];
    assert!(
        line.contains("issue=network.maxPayloadSize: must not be negative"),
        "the operator's finding is named: {line:?}"
    );
    assert!(
        line.contains("serving the shipped defaults"),
        "the fallback is stated: {line:?}"
    );
    assert!(
        !line.chars().any(char::is_control),
        "no raw control character: {line:?}"
    );
}

/// When the defaults themselves do not fit there is nothing to serve: the state still answers
/// an error, its message keeps the prefix and escapes the defaults' class finding (#1473).
#[tokio::test]
async fn a_broken_defaults_file_still_returns_an_error() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "network:\n  maxPayloadSize: -1\n",
    )
    .expect("write");
    let defaults = directory.path().join("default-settings.yaml");
    fs::write(&defaults, "network:\n  maxPayloadSize: -1\n").expect("write");
    let state = state_over(directory.path(), defaults);

    let error = state
        .settings()
        .expect_err("a defaults file that does not fit is an error");
    let message = error.to_string();
    assert_eq!(message.lines().count(), 1, "one physical line: {message:?}");
    assert!(
        message.starts_with("settings do not fit: "),
        "the prefix is kept: {message:?}"
    );
    assert!(
        message.contains("$: settings do not fit the typed schema"),
        "the defaults' class finding is named: {message:?}"
    );
    assert!(
        !message.chars().any(char::is_control),
        "no raw control character: {message:?}"
    );
}

const CONTROL_TEXT: &str = "cfg\n\u{1b}[31m\u{202e}";

/// A config directory whose own name carries a newline, ESC and a bidi override, with a
/// directory where `settings.yaml` belongs, so every settings read fails with a `ConfigError`
/// whose path carries the operator's bytes (#1536).
fn failing_settings_state(root: &std::path::Path) -> Arc<AdminState> {
    let config_dir = root.join(CONTROL_TEXT);
    fs::create_dir_all(config_dir.join("settings.yaml")).expect("the settings.yaml directory");
    Arc::new(state_over(
        &config_dir,
        workspace_root().join("resources/default-settings.yaml"),
    ))
}

fn capture_warn(base: bool) -> (Buffer, tracing::subscriber::DefaultGuard) {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_max_level(if base {
            tracing::Level::ERROR
        } else {
            tracing::Level::WARN
        })
        .with_ansi(false)
        .finish();
    (buffer, tracing::subscriber::set_default(subscriber))
}

fn assert_one_escaped_line(captured: &str) -> String {
    let lines: Vec<&str> = captured.lines().collect();
    assert_eq!(lines.len(), 1, "one event, one line: {captured:?}");
    let line = lines[0].to_owned();
    assert!(line.contains("cfg\\n"), "the newline is escaped: {line:?}");
    assert!(
        !line.contains("cfg\\\\n"),
        "the escape is not doubled: {line:?}"
    );
    assert!(line.contains("\\u{1b}"), "the ESC is escaped: {line:?}");
    assert!(
        line.contains("\\u{202e}"),
        "the bidi override is escaped: {line:?}"
    );
    assert!(
        !line.chars().any(char::is_control),
        "no raw control character: {line:?}"
    );
    assert!(!line.contains('\u{202e}'), "no raw bidi override: {line:?}");
    line
}

/// The four `AdminError` log writers escape the settings error once: `path_prefix`'s warning
/// (`state.rs`) and the handler, `RequestSettings` and `RequestDocument` writers (#1536).
#[tokio::test]
async fn the_admin_error_writers_escape_a_control_byte_through_settings() {
    let directory = tempfile::tempdir().expect("tempdir");
    let state = failing_settings_state(directory.path());

    let (buffer, guard) = capture_warn(false);
    let prefix = state.path_prefix();
    drop(guard);
    assert!(prefix.is_empty(), "the fallback prefix is empty");
    let captured = String::from_utf8(buffer.0.lock().unwrap().clone()).expect("utf-8");
    let line = assert_one_escaped_line(&captured);
    assert!(
        line.contains("fell back to an empty path prefix"),
        "the path_prefix writer's message is kept: {line:?}"
    );

    let (buffer, guard) = capture_warn(false);
    let mut parts = Request::builder()
        .uri("/admin/dashboard")
        .body(())
        .expect("a request")
        .into_parts()
        .0;
    let rejected = RequestSettings::from_request_parts(&mut parts, &state)
        .await
        .err()
        .expect("the settings read fails");
    drop(guard);
    assert_eq!(rejected.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let captured = String::from_utf8(buffer.0.lock().unwrap().clone()).expect("utf-8");
    assert_one_escaped_line(&captured);

    let (buffer, guard) = capture_warn(false);
    let mut parts = Request::builder()
        .uri("/admin/settings")
        .body(())
        .expect("a request")
        .into_parts()
        .0;
    let rejected = RequestDocument::from_request_parts(&mut parts, &state)
        .await
        .err()
        .expect("the settings read fails");
    drop(guard);
    assert_eq!(rejected.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let captured = String::from_utf8(buffer.0.lock().unwrap().clone()).expect("utf-8");
    assert_one_escaped_line(&captured);

    let error = state.settings().expect_err("the settings read fails");
    let (buffer, guard) = capture_warn(true);
    let response = HandlerError(error).into_response();
    drop(guard);
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let captured = String::from_utf8(buffer.0.lock().unwrap().clone()).expect("utf-8");
    assert_one_escaped_line(&captured);
}
