//! Kill an LMDB writer after it signals that its second batch is staged, then reopen the store.
//! The services crate owns the child process (ADR 0015, D11).

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::panic)]

use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nostream_core::Filter;
use nostream_storage::LmdbBackend;
use nostream_storage::lmdb::testing::{clean_rows, database_keys, with_staged_events};
use nostream_storage::repositories::{EventRepository, collect_records};

/// Where the killed writer's store is, and the file it creates once it is mid-write.
const KILLED_WRITER_ROOT: &str = "NOSTREAM_TEST_KILLED_WRITER_ROOT";
const KILLED_WRITER_READY: &str = "NOSTREAM_TEST_KILLED_WRITER_READY";

/// A child process a test started, killed and reaped when the test lets go of it, however
/// the test ends.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The child half of [`a_store_survives_its_writer_being_killed_mid_write`], which runs this
/// test binary again with the two variables set; without them this does nothing. It commits
/// one batch through the seam, stages a second and waits to be killed.
#[tokio::test]
#[ignore = "the child process of a_store_survives_its_writer_being_killed_mid_write"]
async fn the_writer_a_kill_stops_mid_write() {
    let (Some(root), Some(ready)) = (
        std::env::var_os(KILLED_WRITER_ROOT),
        std::env::var_os(KILLED_WRITER_READY),
    ) else {
        return;
    };
    let backend = LmdbBackend::open(PathBuf::from(root))
        .await
        .expect("the store opens");
    let records = clean_rows(4);
    EventRepository::upsert_many(&backend, &records[..2])
        .await
        .expect("the committed batch");

    with_staged_events(&backend, records[2..].to_vec(), move |written| {
        assert_eq!(written, 2, "both rows are put inside the open transaction");
        std::fs::write(&ready, b"").expect("the parent is told");
        // If the parent dies before killing us, EOF releases the writer.
        std::io::stdin()
            .read_line(&mut String::new())
            .expect("the parent pipe is readable");
        panic!("the parent exited before killing the writer");
    })
    .await
    .expect("the batch is staged");
    panic!("the write returned instead of waiting to be killed");
}

/// Kills a process in the middle of a write and reopens its store (#1215).
///
/// LMDB publishes the new pages when it commits the meta page. Kill the only writer
/// before that commit, then reopen the store with no other process holding it. The first
/// batch must survive intact, the staged keys must be absent and the next write must work.
///
/// Not reached here: a kill inside the commit itself, which this test cannot time, and a
/// power loss, where the question is what the disk kept.
#[tokio::test]
async fn a_store_survives_its_writer_being_killed_mid_write() {
    let directory = tempfile::tempdir().expect("tempdir");
    let ready = directory.path().join("mid-write");
    let mut child = Killed(
        Command::new(std::env::current_exe().expect("this test binary"))
            .args([
                "--exact",
                "the_writer_a_kill_stops_mid_write",
                "--ignored",
                "--nocapture",
            ])
            .env(KILLED_WRITER_ROOT, directory.path())
            .env(KILLED_WRITER_READY, &ready)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("the child starts"),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready.exists() {
        assert!(
            child.0.try_wait().expect("the child is polled").is_none(),
            "the child exited before it was mid-write"
        );
        assert!(Instant::now() < deadline, "the child never got mid-write");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // SIGKILL, with the write transaction open and its two rows put but not committed.
    child.0.kill().expect("the writer is killed");
    let status = child.0.wait().expect("the writer is reaped");
    assert_eq!(status.signal(), Some(9), "the writer died by SIGKILL");

    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store reopens after its writer died");
    let records = clean_rows(4);
    let recovered = collect_records(
        backend
            .find_by_filters(&[Filter::default()])
            .await
            .expect("the store is readable"),
    )
    .await
    .expect("the recovered events");
    assert_eq!(recovered.len(), 2, "only the committed batch survived");
    for record in &records[..2] {
        assert!(
            recovered.iter().any(|stored| stored.event == record.event),
            "a committed row reads back whole"
        );
    }

    // A store that only ever held the committed batch.
    let reference_directory = tempfile::tempdir().expect("tempdir");
    let reference = LmdbBackend::open(reference_directory.path())
        .await
        .expect("the reference store opens");
    EventRepository::upsert_many(&reference, &records[..2])
        .await
        .expect("the committed batch");
    assert_eq!(
        database_keys(&backend).await.expect("the recovered keys"),
        database_keys(&reference).await.expect("the reference keys"),
        "no database kept anything of the write the kill interrupted"
    );

    assert_eq!(
        EventRepository::upsert_many(&backend, &records[2..])
            .await
            .expect("the store takes the next write"),
        2,
        "the dead writer's lock is gone and its two rows were never stored"
    );
}
