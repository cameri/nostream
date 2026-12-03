//! AC24's file, rewritten for cost: one append is one `write`, and the 2,000-entry cap is kept
//! by a compaction that runs once per `AUDIT_COMPACT_EVERY` appends (`state.rs`, D9).
//!
//! | case | what it proves |
//! |---|---|
//! | `a_logout_appends_exactly_one_line` | the unauthenticated `POST /logout` that reaches the append writes one line |
//! | `the_cap_survives_two_thousand_appends` | a file at the cap stays at the cap, with the newest entries kept |
//! | `a_new_audit_file_is_owner_only` | with a `022` umask the append creates the file `0600` |
//! | `an_append_narrows_an_audit_file_left_at_another_mode` | a `0644` or `0200` file an earlier build left is exactly `0600` after the next append, which still lands |
//! | `an_append_leaves_a_target_that_is_not_a_file_alone` | a target that is not a regular file (a drained pipe here) keeps its mode and still gets the entry |
//! | `the_compaction_keeps_the_file_owner_only` | with a `022` umask a `0600` file is still `0600` after a compaction renames over it |
//! | `the_compaction_replaces_a_stale_staging_file` | a `0644` staging file an interrupted compaction left is replaced, not reused: a reader holding it sees none of the log, which is `0600` |

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::os::unix::fs::PermissionsExt;

use common::TestServer;

const UMASK_CHILD: &str = "NOSTREAM_ADMIN_AUDIT_MODE_CHILD";

fn audit_path(server: &TestServer) -> std::path::PathBuf {
    server.config_dir.join("admin-audit.jsonl")
}

fn line_count(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path)
        .map(|raw| raw.lines().filter(|line| !line.trim().is_empty()).count())
        .unwrap_or(0)
}

fn mode(path: &std::path::Path) -> String {
    let mode = std::fs::metadata(path)
        .expect("the file exists")
        .permissions()
        .mode();
    format!("{:o}", mode & 0o777)
}

fn seed_at_cap(path: &std::path::Path) {
    let seeded: String = (0..nostream_admin::state::MAX_AUDIT_ENTRIES)
        .map(|index| {
            format!(
                "{{\"id\":\"seed-{index}\",\"at\":\"2026-11-19T00:00:00Z\",\"action\":\"seed\"}}\n"
            )
        })
        .collect();
    std::fs::write(path, seeded).unwrap();
}

fn append_through_a_compaction(server: &TestServer) {
    for index in 0..nostream_admin::state::AUDIT_COMPACT_EVERY {
        server
            .state
            .append_audit(
                "admin.test",
                None,
                Some(serde_json::json!({ "index": index })),
            )
            .unwrap();
    }
}

// `umask` is process-wide, so the case re-runs in a child under `022`; only the child asserts.
fn is_umask_child(case: &str) -> bool {
    if std::env::var_os(UMASK_CHILD).is_some() {
        return true;
    }
    let executable = std::env::current_exe().expect("the test binary");
    let output = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"umask 022; exec "$0" --exact "$1""#)
        .arg(&executable)
        .arg(case)
        .env(UMASK_CHILD, "1")
        .output()
        .expect("the child test run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "the child case failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

#[tokio::test]
async fn a_logout_appends_exactly_one_line() {
    let server = TestServer::start().await;
    let path = audit_path(&server);

    let response = server.request("POST", "/admin/logout", &[], None).await;
    assert_eq!(response.status, 200, "logout answers 200 without a session");
    assert_eq!(line_count(&path), 1, "one append, one line");

    let entry: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(entry["action"], "admin.logout");
}

#[tokio::test]
async fn the_cap_survives_two_thousand_appends() {
    let server = TestServer::start().await;
    let path = audit_path(&server);

    // A file already at the cap, as a long-running daemon leaves it.
    seed_at_cap(&path);
    assert_eq!(line_count(&path), nostream_admin::state::MAX_AUDIT_ENTRIES);

    append_through_a_compaction(&server);

    assert_eq!(
        line_count(&path),
        nostream_admin::state::MAX_AUDIT_ENTRIES,
        "the compaction kept the cap"
    );
    let last = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .to_owned();
    let last: serde_json::Value = serde_json::from_str(&last).unwrap();
    assert_eq!(last["action"], "admin.test", "the newest entry is kept");
}

#[tokio::test]
async fn a_new_audit_file_is_owner_only() {
    if !is_umask_child("a_new_audit_file_is_owner_only") {
        return;
    }
    let server = TestServer::start().await;
    let path = audit_path(&server);

    server.request("POST", "/admin/logout", &[], None).await;
    assert_eq!(mode(&path), "600", "the file the append created is private");
}

#[tokio::test]
async fn an_append_narrows_an_audit_file_left_at_another_mode() {
    let server = TestServer::start().await;
    let path = audit_path(&server);

    for left in [0o644, 0o200] {
        std::fs::write(
            &path,
            "{\"id\":\"old\",\"at\":\"2026-11-19T00:00:00Z\",\"action\":\"seed\"}\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(left)).unwrap();

        server.request("POST", "/admin/logout", &[], None).await;
        assert_eq!(
            mode(&path),
            "600",
            "a {left:o} file is narrowed by the append"
        );
        assert_eq!(line_count(&path), 2, "the entry lands in the old file");
    }
}

#[tokio::test]
async fn an_append_leaves_a_target_that_is_not_a_file_alone() {
    let server = TestServer::start().await;
    let path = audit_path(&server);

    let made = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "a pipe at the audit path");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let reader = {
        let path = path.clone();
        std::thread::spawn(move || std::fs::read_to_string(path).unwrap())
    };

    server.state.append_audit("admin.test", None, None).unwrap();

    assert!(
        reader.join().unwrap().contains("admin.test"),
        "the entry reached the pipe"
    );
    assert_eq!(mode(&path), "644", "the pipe keeps the mode it was given");
}

#[tokio::test]
async fn the_compaction_keeps_the_file_owner_only() {
    if !is_umask_child("the_compaction_keeps_the_file_owner_only") {
        return;
    }
    let server = TestServer::start().await;
    let path = audit_path(&server);

    seed_at_cap(&path);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    append_through_a_compaction(&server);

    assert_eq!(
        line_count(&path),
        nostream_admin::state::MAX_AUDIT_ENTRIES,
        "the compaction ran"
    );
    assert_eq!(mode(&path), "600", "the compacted log is still private");
}

#[tokio::test]
async fn the_compaction_replaces_a_stale_staging_file() {
    let server = TestServer::start().await;
    let path = audit_path(&server);
    let staging = server.config_dir.join("admin-audit.jsonl.compact");

    seed_at_cap(&path);
    std::fs::write(&staging, "stale\n").unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut held = std::fs::File::open(&staging).unwrap();

    append_through_a_compaction(&server);

    assert_eq!(
        line_count(&path),
        nostream_admin::state::MAX_AUDIT_ENTRIES,
        "the compaction ran"
    );
    let mut seen = String::new();
    std::io::Read::read_to_string(&mut held, &mut seen).unwrap();
    assert_eq!(
        seen, "stale\n",
        "a reader of the old staging file sees none of the log"
    );
    assert_eq!(
        mode(&path),
        "600",
        "the log does not take the stale file's mode"
    );
}
