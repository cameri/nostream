//! AC24's file, rewritten for cost: one append is one `write`, and the 2,000-entry cap is kept
//! by a compaction that runs when the file reaches `MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY`
//! entries (`state.rs`, D9, D16).
//!
//! | case | what it proves |
//! |---|---|
//! | `a_logout_appends_exactly_one_line` | the unauthenticated `POST /logout` that reaches the append writes one line |
//! | `the_cap_survives_two_thousand_appends` | a file at the cap stays at the cap, with the newest entries kept |
//! | `a_new_audit_file_is_owner_only` | with a `022` umask the append creates the file `0600` |
//! | `an_append_narrows_an_audit_file_left_at_another_mode` | a `0644` or `0200` file an earlier build left is exactly `0600` after the next append, which still lands |
//! | `an_append_leaves_a_target_that_is_not_a_file_alone` | a target that is not a regular file (a drained pipe here) keeps its mode and still gets the entry |
//! | `the_compaction_keeps_the_file_owner_only` | with a `022` umask a `0600` file is still `0600` after a compaction renames over it |
//! | `a_compaction_steps_over_a_taken_staging_name` | a `0644` file at the staging name the compaction reaches for first is another's: it is left as it was, and the log is compacted through the next name, `0600` |
//! | `a_restarted_writer_compacts_the_file_it_finds` | a process's first append counts the file an earlier process left, so a file at the bound is compacted |
//! | `an_append_counts_what_another_writer_added` | lines another writer appended are counted, so they cannot carry the file past the bound |
//! | `a_torn_line_is_skipped_by_the_count` | a line cut mid-character, or holding a byte that is not UTF-8, is not an entry: the count skips it rather than failing or counting it, and the compaction drops it |
//! | `an_entry_after_a_line_cut_short_is_a_line_of_its_own` | a file whose last line has no `\n` (a whole value, or a fragment) gets one before the entry, so the entry is read back |
//! | `a_compaction_removes_the_staging_file_earlier_builds_shared` | the `admin-audit.jsonl.compact` an interrupted compaction of an earlier build left is removed |
//! | `a_failed_compaction_is_retried_by_the_next_append` | the entry is written although the compaction fails, the next append compacts, and the taken staging files are left alone |

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::os::unix::fs::PermissionsExt;

use common::TestServer;
use nostream_admin::state::{AUDIT_COMPACT_EVERY, AUDIT_STAGING_ATTEMPTS, MAX_AUDIT_ENTRIES};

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

fn seed_lines(count: usize) -> String {
    (0..count)
        .map(|index| {
            format!(
                "{{\"id\":\"seed-{index}\",\"at\":\"2026-11-19T00:00:00Z\",\"action\":\"seed\"}}\n"
            )
        })
        .collect()
}

fn raw_line_count(path: &std::path::Path) -> usize {
    std::fs::read(path)
        .unwrap()
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .count()
}

fn seed_at_cap(path: &std::path::Path) {
    std::fs::write(path, seed_lines(MAX_AUDIT_ENTRIES)).unwrap();
}

fn staging_name(n: u64) -> String {
    format!(".admin-audit.{}.{n}.tmp", std::process::id())
}

fn append_through_a_compaction(server: &TestServer) {
    for index in 0..AUDIT_COMPACT_EVERY {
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
    assert_eq!(line_count(&path), MAX_AUDIT_ENTRIES);

    append_through_a_compaction(&server);

    assert_eq!(
        line_count(&path),
        MAX_AUDIT_ENTRIES,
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
    assert_eq!(
        last["detail"]["index"],
        serde_json::json!(AUDIT_COMPACT_EVERY - 1),
        "and is still the last line"
    );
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

    assert_eq!(line_count(&path), MAX_AUDIT_ENTRIES, "the compaction ran");
    assert_eq!(mode(&path), "600", "the compacted log is still private");
}

#[tokio::test]
async fn a_compaction_steps_over_a_taken_staging_name() {
    // Alone in a child, so this compaction is the process's first and tries `.0` first.
    if !is_umask_child("a_compaction_steps_over_a_taken_staging_name") {
        return;
    }
    let server = TestServer::start().await;
    let path = audit_path(&server);
    let taken = server.config_dir.join(staging_name(0));

    seed_at_cap(&path);
    std::fs::write(&taken, "taken\n").unwrap();
    std::fs::set_permissions(&taken, std::fs::Permissions::from_mode(0o644)).unwrap();

    append_through_a_compaction(&server);

    assert_eq!(
        line_count(&path),
        MAX_AUDIT_ENTRIES,
        "the compaction ran through the next name"
    );
    assert_eq!(
        std::fs::read_to_string(&taken).unwrap(),
        "taken\n",
        "the file at the taken name is neither rewritten nor removed"
    );
    assert_eq!(
        mode(&path),
        "600",
        "the log does not take the taken file's mode"
    );
}

#[tokio::test]
async fn a_restarted_writer_compacts_the_file_it_finds() {
    let server = TestServer::start().await;
    let path = audit_path(&server);
    std::fs::write(
        &path,
        seed_lines(MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY - 1),
    )
    .unwrap();

    server.state.append_audit("admin.test", None, None).unwrap();

    assert_eq!(
        line_count(&path),
        MAX_AUDIT_ENTRIES,
        "the first append of this process compacted the file an earlier one left at the bound"
    );
}

#[tokio::test]
async fn an_append_counts_what_another_writer_added() {
    let server = TestServer::start().await;
    let path = audit_path(&server);
    server.state.append_audit("admin.test", None, None).unwrap();

    let mut other = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(
        &mut other,
        seed_lines(MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY - 2).as_bytes(),
    )
    .unwrap();

    server.state.append_audit("admin.test", None, None).unwrap();

    assert_eq!(
        line_count(&path),
        MAX_AUDIT_ENTRIES,
        "the append counted the other writer's lines and compacted at the bound"
    );
}

#[tokio::test]
async fn a_torn_line_is_skipped_by_the_count() {
    let server = TestServer::start().await;
    let path = audit_path(&server);
    // A string cut mid-character, and a closed one holding a byte that is not UTF-8.
    let mut seeded = b"{\"id\":\"torn\",\"action\":\"s\xc3\n".to_vec();
    seeded.extend(b"{\"id\":\"bad\",\"action\":\"s\xc3\"}\n");
    seeded.extend(seed_lines(MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY - 2).into_bytes());
    std::fs::write(&path, seeded).unwrap();

    server.state.append_audit("admin.test", None, None).unwrap();
    assert_eq!(
        raw_line_count(&path),
        MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY + 1,
        "one entry short of the bound: neither line that is not JSON was counted"
    );

    server.state.append_audit("admin.test", None, None).unwrap();
    assert_eq!(
        raw_line_count(&path),
        MAX_AUDIT_ENTRIES,
        "the bound was reached and the compaction dropped the torn line"
    );
}

#[tokio::test]
async fn an_entry_after_a_line_cut_short_is_a_line_of_its_own() {
    for tail in [
        "{\"id\":\"whole\",\"at\":\"2026-11-19T00:00:00Z\",\"action\":\"seed\"}",
        "{\"id\":\"cut\",\"at\":\"2026-11-",
    ] {
        let server = TestServer::start().await;
        let path = audit_path(&server);
        std::fs::write(&path, format!("{}{tail}", seed_lines(1))).unwrap();

        server.state.append_audit("admin.test", None, None).unwrap();

        let newest = server.state.audit_entries(1).unwrap();
        assert_eq!(
            newest[0]["action"], "admin.test",
            "the entry after {tail:?} is read back"
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains(&format!("{tail}\n")),
            "the cut line keeps its own bytes"
        );
    }
}

#[tokio::test]
async fn a_compaction_removes_the_staging_file_earlier_builds_shared() {
    let server = TestServer::start().await;
    let path = audit_path(&server);
    let legacy = server.config_dir.join("admin-audit.jsonl.compact");
    seed_at_cap(&path);
    std::fs::write(&legacy, seed_lines(1)).unwrap();
    std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o644)).unwrap();

    append_through_a_compaction(&server);

    assert_eq!(line_count(&path), MAX_AUDIT_ENTRIES, "the compaction ran");
    assert!(!legacy.exists(), "the earlier builds' staging copy is gone");
}

#[tokio::test]
async fn a_failed_compaction_is_retried_by_the_next_append() {
    // Alone in a child, so the first compaction tries `.0` onwards.
    if !is_umask_child("a_failed_compaction_is_retried_by_the_next_append") {
        return;
    }
    let server = TestServer::start().await;
    let path = audit_path(&server);
    std::fs::write(
        &path,
        seed_lines(MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY - 1),
    )
    .unwrap();
    let taken: Vec<std::path::PathBuf> = (0..AUDIT_STAGING_ATTEMPTS)
        .map(|n| server.config_dir.join(staging_name(n)))
        .collect();
    for name in &taken {
        std::fs::write(name, "taken\n").unwrap();
    }

    server
        .state
        .append_audit("admin.test", None, None)
        .expect("the entry is written although the compaction fails");
    assert_eq!(
        line_count(&path),
        MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY,
        "the failed compaction left the file whole"
    );

    server.state.append_audit("admin.test", None, None).unwrap();
    assert_eq!(
        line_count(&path),
        MAX_AUDIT_ENTRIES,
        "the next append retried the compaction"
    );
    for name in &taken {
        assert_eq!(
            std::fs::read_to_string(name).unwrap(),
            "taken\n",
            "another compaction's file is left alone"
        );
    }
}
