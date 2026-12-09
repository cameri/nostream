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
