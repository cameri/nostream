//! #1214: the admin surface's file work does not run on the runtime thread.
//!
//! Each case puts a FIFO where a route reads or writes a file. The route's open of a FIFO
//! waits until the far end opens, and the far end opens only once the test has seen the
//! runtime keep running, or after [`FALLBACK`]. These run on tokio's single-threaded test
//! runtime, so a route that blocks it holds up the test's own timer until the fallback, and
//! the case fails rather than hangs.
//!
//! | case | what it proves |
//! |---|---|
//! | `an_asset_read_waits_off_the_runtime` | `GET /admin/assets/<file>` reads on the blocking pool |
//! | `the_dashboard_read_waits_off_the_runtime` | `GET /admin/` reads its template on the blocking pool |
//! | `a_settings_patch_writes_off_the_runtime` | `PATCH /admin/settings` runs its locked steps on the blocking pool |
//! | `a_settings_restore_writes_off_the_runtime` | `POST /admin/settings/restore` does too |
//! | `a_notifications_patch_writes_off_the_runtime` | `PATCH /admin/notifications` does too |
//! | `a_moderation_action_writes_off_the_runtime` | `POST /admin/moderation/actions` does too |
//! | `a_moderation_limits_patch_writes_off_the_runtime` | `PATCH /admin/moderation/limits` does too |
//!
//! The file work leaving the request's future must not let that future split a write. The
//! last two cases park a write on a pipe part way through and take its request away or
//! break its last step.
//!
//! | case | what it proves |
//! |---|---|
//! | `a_dropped_settings_patch_finishes_before_the_next_write_starts` | a write whose request is dropped keeps the lock until it has saved and queued its `settings.changed` row |
//! | `a_notifications_patch_queues_its_row_when_the_read_back_fails` | `PATCH /admin/notifications` queues the row for a saved change even when reading it back fails |

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use common::{Fixture, TestServer};
use nostream_admin::controllers::patch_settings::{self, SettingsWrite};
use serde_json::{Map, Value, json};

/// How long a case lets the runtime run before it checks that it could.
const SETTLE: Duration = Duration::from_millis(300);

/// How long the far end waits for the test before it opens on its own.
const FALLBACK: Duration = Duration::from_secs(5);

/// The far end of a FIFO the route under test opens.
struct FarEnd {
    proceed: mpsc::Sender<()>,
    opened_itself: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<Vec<u8>>,
}

impl FarEnd {
    /// A FIFO at `path`. With `feed`, the far end writes it for a route that reads; without,
    /// it reads what a route writes.
    fn new(path: &Path, feed: Option<&'static [u8]>) -> Self {
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("mkfifo runs");
        assert!(made.success(), "a pipe at {}", path.display());

        let (proceed, wait) = mpsc::channel();
        let opened_itself = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&opened_itself);
        let path = path.to_path_buf();
        let worker = std::thread::spawn(move || {
            if wait.recv_timeout(FALLBACK).is_err() {
                flag.store(true, Ordering::SeqCst);
            }
            match feed {
                Some(bytes) => {
                    std::fs::write(&path, bytes).unwrap();
                    Vec::new()
                }
                None => std::fs::read(&path).unwrap(),
            }
        });

        Self {
            proceed,
            opened_itself,
            worker,
        }
    }

    /// Lets the far end open, after the runtime has run for [`SETTLE`], and says whether it
    /// was still waiting for the test then.
    async fn release(&self) -> bool {
        tokio::time::sleep(SETTLE).await;
        let waited = !self.opened_itself.load(Ordering::SeqCst);
        let _ = self.proceed.send(());
        waited
    }

    /// What the far end read.
    fn finish(self) -> Vec<u8> {
        self.worker.join().unwrap()
    }
}

/// A server whose console files live in a temporary tree, with `name` under `admin/` a pipe
/// that feeds `body`.
async fn serving_a_pipe(
    name: &str,
    body: &'static [u8],
) -> (TestServer, FarEnd, tempfile::TempDir) {
    let resources = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(resources.path().join("admin").join("assets")).unwrap();
    let server = TestServer::start_with(Fixture {
        resources_root: Some(resources.path().to_path_buf()),
        ..Fixture::default()
    })
    .await;
    let far = FarEnd::new(&resources.path().join("admin").join(name), Some(body));
    (server, far, resources)
}

/// Sends one write and asserts the runtime kept running while the route waited on its
/// settings audit line, which every settings write appends.
async fn assert_write_runs_off_the_runtime(
    server: &TestServer,
    cookie: &str,
    method: &str,
    path: &str,
    body: Value,
) {
    let audit = server.config_dir.join("settings-audit.jsonl");
    let _ = std::fs::remove_file(&audit);
    let far = FarEnd::new(&audit, None);

    let (response, waited) =
        tokio::join!(server.send_json(method, path, cookie, body), far.release());

    assert!(
        waited,
        "{method} {path} held the runtime until the pipe opened on its own"
    );
    assert_eq!(response.status, 200, "{}", response.text());
    let line = String::from_utf8(far.finish()).unwrap();
    assert!(
        line.contains("\"action\""),
        "the audit line came through the pipe: {line}"
    );
}

#[tokio::test]
async fn an_asset_read_waits_off_the_runtime() {
    let (server, far, _resources) = serving_a_pipe("assets/console.js", b"console.log(1)").await;

    let (response, waited) = tokio::join!(server.get("/admin/assets/console.js"), far.release());

    assert!(
        waited,
        "the read held the runtime until the pipe opened on its own"
    );
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.body, b"console.log(1)");
    far.finish();
}

#[tokio::test]
async fn the_dashboard_read_waits_off_the_runtime() {
    let (server, far, _resources) = serving_a_pipe("dashboard.html", b"<p>console</p>").await;

    let (response, waited) = tokio::join!(server.get("/admin/"), far.release());

    assert!(
        waited,
        "the read held the runtime until the pipe opened on its own"
    );
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.text(), "<p>console</p>");
    far.finish();
}

#[tokio::test]
async fn a_settings_patch_writes_off_the_runtime() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    assert_write_runs_off_the_runtime(
        &server,
        &cookie,
        "PATCH",
        "/admin/settings",
        json!({ "path": "wot.enabled", "value": false }),
    )
    .await;
}

#[tokio::test]
async fn a_settings_restore_writes_off_the_runtime() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    // A save first, so a backup exists to restore.
    let saved = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    let backup = std::fs::read_dir(server.config_dir.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .next()
        .expect("the save left a backup");

    assert_write_runs_off_the_runtime(
        &server,
        &cookie,
        "POST",
        "/admin/settings/restore",
        json!({ "filename": backup }),
    )
    .await;
}

#[tokio::test]
async fn a_notifications_patch_writes_off_the_runtime() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    assert_write_runs_off_the_runtime(
        &server,
        &cookie,
        "PATCH",
        "/admin/notifications",
        json!({ "enabled": true }),
    )
    .await;
}

#[tokio::test]
async fn a_moderation_action_writes_off_the_runtime() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    assert_write_runs_off_the_runtime(
        &server,
        &cookie,
        "POST",
        "/admin/moderation/actions",
        json!({ "action": "ban-pubkey", "pubkey": "ab".repeat(32) }),
    )
    .await;
}

#[tokio::test]
async fn a_moderation_limits_patch_writes_off_the_runtime() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    assert_write_runs_off_the_runtime(
        &server,
        &cookie,
        "PATCH",
        "/admin/moderation/limits",
        json!({ "pubkey": { "blacklist": ["ab".repeat(32)] } }),
    )
    .await;
}

/// One `PATCH /admin/settings` body.
fn change(path: &str, value: &str) -> Map<String, Value> {
    Map::from_iter([
        ("path".to_owned(), json!(path)),
        ("value".to_owned(), json!(value)),
    ])
}

/// The payloads of the queued `settings.changed` rows, oldest first.
async fn queued(server: &TestServer) -> Vec<Value> {
    server
        .state
        .stores()
        .notification_outbox
        .claim_batch(50)
        .await
        .expect("the outbox")
        .into_iter()
        .map(|row| row.payload)
        .collect()
}

#[tokio::test]
async fn a_dropped_settings_patch_finishes_before_the_next_write_starts() {
    let server = TestServer::start().await;
    // A save writes the document, then appends its settings audit line before it queues the
    // `settings.changed` row. A pipe there parks the first write under the lock; when the test
    // releases it the path becomes a regular file so the second write's audit line can land.
    let audit = server.config_dir.join("settings-audit.jsonl");
    let _ = std::fs::remove_file(&audit);
    let made = std::process::Command::new("mkfifo")
        .arg(&audit)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "a pipe at {}", audit.display());
    let (proceed, wait) = mpsc::channel();
    let opened_itself = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&opened_itself);
    let audit_for_thread = audit.clone();
    let worker = std::thread::spawn(move || {
        if wait.recv_timeout(FALLBACK).is_err() {
            flag.store(true, Ordering::SeqCst);
        }
        let held = audit_for_thread.with_extension("fifo");
        std::fs::rename(&audit_for_thread, &held).expect("hold the pipe");
        std::fs::write(&audit_for_thread, b"").expect("a regular audit file");
        std::fs::read(&held).expect("read the audit line from the pipe")
    });

    // Its request goes away while it is parked, as when the client hangs up.
    let first = change("info.name", "first");
    assert!(
        tokio::time::timeout(SETTLE, patch_settings::apply(&server.state, &first, ""))
            .await
            .is_err(),
        "the first write is parked on its audit line"
    );

    // A later clock reading gives the second write a different backup slot, so nothing but the
    // settings lock can hold it.
    server.clock.advance(1_000);
    let second = change("info.description", "second");
    let second = patch_settings::apply(&server.state, &second, "");
    tokio::pin!(second);
    assert!(
        tokio::time::timeout(SETTLE, &mut second).await.is_err(),
        "the second write ran while the first was still between its read and its save"
    );

    tokio::time::sleep(SETTLE).await;
    let waited = !opened_itself.load(Ordering::SeqCst);
    let _ = proceed.send(());
    assert!(
        waited,
        "the pipe opened on its own before the test let the first write go on"
    );
    let second = second.await.unwrap();
    assert!(matches!(second, SettingsWrite::Written(_)), "{second:?}");
    let audit_bytes = worker.join().unwrap();
    assert!(
        String::from_utf8(audit_bytes)
            .unwrap()
            .contains("\"action\""),
        "the first write's audit line came through the pipe"
    );

    let saved: Value = serde_yaml::from_str(
        &std::fs::read_to_string(server.config_dir.join("settings.yaml")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["info"]["name"], "first", "the dropped write landed");
    assert_eq!(
        saved["info"]["description"], "second",
        "the second write kept the first one's change"
    );
    let paths: Vec<Value> = queued(&server)
        .await
        .iter()
        .map(|payload| payload["changes"][0]["path"].clone())
        .collect();
    assert_eq!(
        paths,
        [json!("info.name"), json!("info.description")],
        "each save queued its row, in the order the saves landed"
    );
}

#[tokio::test]
async fn a_notifications_patch_queues_its_row_when_the_read_back_fails() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    // The route appends its settings audit line after the save and before it reads the
    // saved block back, so a pipe there parks it between the two.
    let audit = server.config_dir.join("settings-audit.jsonl");
    let _ = std::fs::remove_file(&audit);
    let far = FarEnd::new(&audit, None);
    let settings = server.config_dir.join("settings.yaml");
    let before = std::fs::read(&settings).unwrap();

    let spoil_the_read_back = async {
        tokio::time::timeout(FALLBACK, async {
            while std::fs::read(&settings).unwrap() == before {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the save landed");
        // The change is on disk. What the read-back finds no longer parses.
        std::fs::write(&settings, "{").unwrap();
        far.release().await
    };
    let (response, waited) = tokio::join!(
        server.send_json(
            "PATCH",
            "/admin/notifications",
            &cookie,
            json!({ "enabled": true })
        ),
        spoil_the_read_back
    );

    assert!(
        waited,
        "the pipe opened on its own before the test spoiled the read-back"
    );
    assert_eq!(response.status, 500, "{}", response.text());
    far.finish();
    assert_eq!(
        queued(&server).await,
        [json!({
            "changes": [{ "path": "admin.notifications", "reload": "restart-required" }],
            "remoteAddress": "127.0.0.1",
        })],
        "the saved change is announced although the answer could not be built"
    );
}
