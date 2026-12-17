//! The daemon supplies the real trust graph (R35, AC44).
//!
//! With the shipped `wot.enabled: false` nothing changes. With it on over an unavailable bundle
//! the graph fails to build, logs once and answers `None` — the same answer `UnavailableWotGraph`
//! gives — and the daemon itself, over the store it opens (#1206), serves with the graph on.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nostream_config::settings::{Nip56Settings, Settings, WotSettings};
use nostream_core::clock::TestClock;
use nostream_core::{Event, EventId, Kind, Pubkey, SettingsPubkey, Signature};
use nostream_relay::relay_key::RelayKeySource;
use nostream_relay::strategies::EventStrategy;
use nostream_relay::strategies::report::ReportStrategy;
use nostream_relay::testing::Fixture;
use nostream_relay::unavailable::UnavailableWotGraph;
use nostream_services::services::wot_graph_service::WotGraphService;

#[derive(Clone, Default)]
struct Buffer(Arc<std::sync::Mutex<Vec<u8>>>);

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

fn captured(buffer: &Buffer) -> String {
    String::from_utf8(
        buffer
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone(),
    )
    .unwrap_or_default()
}

fn settings_with_the_graph_enabled() -> Settings {
    let mut settings = nostream_relay::testing::settings();
    settings.wot = Some(WotSettings {
        enabled: true,
        seed_pubkey: SettingsPubkey("01".repeat(32)),
        minimum_followers: 1,
        max_depth: 2,
        refresh_interval_hours: 24,
    });
    settings.nip56 = Some(Nip56Settings {
        enabled: true,
        trusted_moderators: Vec::new(),
        hide_actionable_reports: false,
    });

    settings
}

/// A NIP-56 report by a pubkey the graph has never seen.
fn report_event() -> Event {
    Event {
        id: EventId::from_byte_array([0x11; 32]),
        pubkey: Pubkey::from_byte_array([0x22; 32]),
        created_at: 1_700_000_000,
        kind: Kind(1_984),
        tags: vec![vec!["p".to_owned(), "33".repeat(32)]],
        content: "spam".to_owned(),
        sig: Signature::from_byte_array([0; 64]),
    }
}

#[tokio::test]
async fn a_wot_report_lookup_answers_like_the_unavailable_graph_and_logs_one_rebuild_error() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_max_level(tracing::Level::ERROR)
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let settings = Arc::new(settings_with_the_graph_enabled());
    let event = Arc::new(report_event());

    // The daemon's wiring: the real service over the unavailable backend.
    let fixture = Fixture::new((*settings).clone());
    let mut context = fixture.anonymous_context(
        Arc::new(TestClock::new(1_700_000_000_000)),
        RelayKeySource::from_values(None, None),
    );
    context.wot = Arc::new(WotGraphService::new(
        Arc::clone(&settings),
        nostream_services::unavailable::stores().events,
    ));

    ReportStrategy
        .execute(&event, &context)
        .await
        .expect("report");

    // The comparison: the graph the daemon used to be handed.
    let fallback = Fixture::new((*settings).clone());
    let mut fallback_context = fallback.anonymous_context(
        Arc::new(TestClock::new(1_700_000_000_000)),
        RelayKeySource::from_values(None, None),
    );
    fallback_context.wot = Arc::new(UnavailableWotGraph);

    ReportStrategy
        .execute(&event, &fallback_context)
        .await
        .expect("report");

    let with_service = fixture.reports.reports();
    let with_fallback = fallback.reports.reports();
    assert_eq!(with_service.len(), 1, "the report is still stored");
    assert_eq!(with_fallback.len(), 1);
    assert_eq!(
        with_service[0].weight, with_fallback[0].weight,
        "a failed rebuild answers exactly as the disabled graph does"
    );

    let logs = captured(&buffer);
    assert_eq!(
        logs.matches("wot graph rebuild failed").count(),
        1,
        "one rebuild error is logged: {logs}"
    );
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .canonicalize()
        .expect("the workspace root exists")
}

/// Runs the daemon against a free port, waits until it answers there and has installed its SIGINT
/// handler, sends SIGINT, and returns its exit code, streams and those two readiness facts.
///
/// Readiness is the door, not one log callsite: a startup INFO line can be dropped by the
/// subscriber (#1426), so the test knocks on the bound port and reads the caught-signal set
/// instead of matching a string.
fn run_daemon(config_dir: &Path) -> (Option<i32>, String, String, bool, bool) {
    let port = free_port();
    let listen_port = port.to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_nostreamd"))
        .args([
            "--config-dir",
            config_dir.to_str().expect("utf-8"),
            "--listen-port",
            listen_port.as_str(),
            "--log-level",
            "info",
            // The daemon opens a real store (#1206): a scratch LMDB root in the config dir.
            "--data-dir",
            config_dir.join("data").to_str().expect("utf-8"),
        ])
        .current_dir(workspace_root())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary spawns");

    let served = wait_ready(port, Duration::from_secs(20));

    // Serving is the bound port; draining needs the SIGINT handler, which the daemon installs
    // later in startup. Wait for the caught set to name SIGINT instead of guessing with a sleep.
    let drainable = wait_drainable(child.id(), Duration::from_secs(20));

    if child.try_wait().expect("wait works").is_none() {
        let status = Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .expect("kill runs");
        assert!(status.success(), "SIGINT was delivered");
    }

    let deadline = Instant::now() + Duration::from_secs(20);

    loop {
        match child.try_wait().expect("wait works") {
            Some(_) => break,
            None if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the daemon did not drain after SIGINT");
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    let output = child.wait_with_output().expect("the pipes are readable");

    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        served,
        drainable,
    )
}

/// Waits until the daemon accepts a connection on `port`, polling for at most `deadline`.
fn wait_ready(port: u16, deadline: Duration) -> bool {
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Waits until the daemon's caught-signal set names SIGINT (`/proc/<pid>/status`, `SigCgt`).
///
/// Binding the port proves the daemon serves; it does not prove a SIGINT would be caught, because
/// the handler is installed well after `Acceptor::bind`. Reading the caught set makes the signal
/// deterministic without depending on a log line or a guessed sleep (#1426).
#[cfg(target_os = "linux")]
fn wait_drainable(pid: u32, deadline: Duration) -> bool {
    /// SIGINT is signal 2, and `SigCgt` is a bitmask with signal N at bit N-1.
    const SIGINT: u64 = 1 << (2 - 1);
    let status = format!("/proc/{pid}/status");
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        let caught = fs::read_to_string(&status).ok().and_then(|text| {
            text.lines().find_map(|line| {
                line.strip_prefix("SigCgt:")
                    .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
            })
        });
        if caught.is_some_and(|mask| mask & SIGINT != 0) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

/// No portable view of a child's caught set outside Linux, so fall back to the old short settle:
/// enough for startup to install the handler in a local run, without claiming it did.
#[cfg(not(target_os = "linux"))]
fn wait_drainable(_pid: u32, _deadline: Duration) -> bool {
    std::thread::sleep(Duration::from_millis(500));
    true
}

/// A port the caller can hand to the daemon: bound to prove it is free, read, then released.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("an ephemeral port")
        .local_addr()
        .expect("its address")
        .port()
}

#[test]
fn the_daemon_serves_with_the_wot_graph_enabled() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "wot:\n  enabled: true\n  seedPubkey: \"0101010101010101010101010101010101010101010101010101010101010101\"\neventStore:\n  backend: lmdb\n",
    )
    .expect("write");

    let (code, stdout, stderr, served, drainable) = run_daemon(directory.path());
    let logs = format!("{stdout}{stderr}");

    assert_eq!(code, Some(0), "exit code; logs: {logs}");
    assert!(served, "the daemon answered on its port: {logs}");
    assert!(drainable, "the daemon installed its SIGINT handler: {logs}");
    assert!(
        logs.contains("signal received; draining") && logs.contains("drained; exiting"),
        "the daemon drained: {logs}"
    );
    assert!(
        !logs.contains("background task ended with an error"),
        "no background task failed: {logs}"
    );
    assert!(
        !logs.contains("nostreamd::workers::spawn_workers")
            && !logs.contains("nostreamd::workers::spawn_tor"),
        "the worker hooks are no longer stubs: {logs}"
    );
}
