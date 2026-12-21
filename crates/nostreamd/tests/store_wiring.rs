//! The daemon serves from a real store (#1206): an event one process accepts is there for the
//! next process that opens the same store.
//!
//! | case | Rust test |
//! |---|---|
//! | LMDB: an event published to one daemon is read back from a second after a restart | `an_event_survives_a_restart_on_lmdb` |
//! | Postgres: the same, from the same binary, selected by settings (needs `PARITY_ADMIN_URL`) | `an_event_survives_a_restart_on_postgres` |
//! | the lmdb backend without `--data-dir` refuses to start, naming the flag | `the_lmdb_backend_without_a_data_dir_refuses_to_start` |
//! | Postgres that cannot be reached refuses to start instead of serving an empty store, or the LMDB store at `--data-dir` | `an_unreachable_postgres_refuses_to_start` |
//! | a rejected document that selected lmdb refuses before opening a store | `a_rejected_document_that_selected_lmdb_refuses_before_opening_a_store` |
//! | a document refused under `eventStore` refuses too, naming the path and value | `a_refused_event_store_subtree_refuses_before_opening_a_store` |
//! | a refusal escapes a newline-bearing selection, so it occupies one line | `a_refusal_escapes_a_newline_bearing_selection` |
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use nostream_config::SettingsPaths;
use nostream_core::{Event, EventId, Kind, Pubkey, Signature};
use nostream_storage::error::EscapedStr;
use tokio_tungstenite::tungstenite::Message;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .canonicalize()
        .expect("the workspace root exists")
}

/// Waits until the daemon accepts a connection on `port`.
///
/// The acceptor is bound before the daemon logs, and a startup log line is a brittle
/// readiness proxy: it is one event on one callsite, and a subscriber can drop it (seen
/// on 2026-12-06 with the `rmcp` cap installed, where the following event on the same
/// thread was delivered). What the test needs is the door, so it knocks on the door.
fn wait_ready(port: u16, deadline: Duration) -> bool {
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("an ephemeral port")
        .local_addr()
        .expect("its address")
        .port()
}

/// A running daemon and the lines it has logged so far.
struct Daemon {
    child: Child,
    lines: mpsc::Receiver<String>,
    seen: Vec<String>,
}

impl Daemon {
    fn spawn(config_dir: &Path, data_dir: Option<&Path>, port: u16, env: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nostreamd"));
        command
            .args(["--config-dir", config_dir.to_str().expect("utf-8")])
            .args(["--listen-port", &port.to_string(), "--log-level", "info"])
            .current_dir(workspace_root())
            .env_remove("DB_URI")
            .env_remove("DB_HOST")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = data_dir {
            command.args(["--data-dir", dir.to_str().expect("utf-8")]);
        }
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("the binary spawns");

        let (sender, lines) = mpsc::channel();
        for pipe in [
            Box::new(child.stdout.take().expect("stdout")) as Box<dyn std::io::Read + Send>,
            Box::new(child.stderr.take().expect("stderr")),
        ] {
            let sender = sender.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            });
        }

        Self {
            child,
            lines,
            seen: Vec::new(),
        }
    }

    fn drain(&mut self) {
        while let Ok(line) = self.lines.recv_timeout(Duration::from_millis(200)) {
            self.seen.push(line);
        }
    }

    fn logs(&self) -> String {
        self.seen.join("\n")
    }

    /// Sends SIGINT and waits for the drain, so the store is closed before the next open.
    fn stop(mut self) -> (Option<i32>, String) {
        if self.child.try_wait().expect("wait works").is_none() {
            let status = Command::new("kill")
                .args(["-INT", &self.child.id().to_string()])
                .status()
                .expect("kill runs");
            assert!(status.success(), "SIGINT was delivered");
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("wait works") {
                break status;
            }
            if Instant::now() > deadline {
                let _ = self.child.kill();
                panic!("the daemon did not drain: {}", self.logs());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        self.drain();
        (status.code(), self.logs())
    }

    /// Waits for the process to exit by itself.
    fn exit(mut self, deadline: Duration) -> (Option<i32>, String) {
        let until = Instant::now() + deadline;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("wait works") {
                break status;
            }
            if Instant::now() > until {
                let _ = self.child.kill();
                let _ = self.child.wait();
                self.drain();
                panic!("the daemon kept running: {}", self.logs());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        self.drain();
        (status.code(), self.logs())
    }
}

fn write_settings(config_dir: &Path, backend: &str) {
    std::fs::write(
        config_dir.join("settings.yaml"),
        format!("eventStore:\n  backend: {backend}\n"),
    )
    .expect("settings written");
}

fn signed_note(content: &str) -> Event {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch")
        .as_secs() as i64;
    let mut event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at: now,
        kind: Kind(1),
        tags: Vec::new(),
        content: content.to_owned(),
        sig: Signature::from_byte_array([0; 64]),
    };
    nostream_core::crypto::sign_event(&[0x42; 32], &mut event).expect("a valid key signs");
    event
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(port: u16) -> Socket {
    let (socket, _response) = tokio::time::timeout(
        Duration::from_secs(5),
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}")),
    )
    .await
    .expect("connects in time")
    .expect("the handshake succeeds");
    socket
}

/// The next text frame, parsed, skipping the NIP-42 challenge.
async fn next_frame(socket: &mut Socket) -> serde_json::Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("a frame in time")
            .expect("the socket is open")
            .expect("a frame");
        if let Message::Text(text) = message {
            let frame: serde_json::Value = serde_json::from_str(&text).expect("json");
            if frame[0] == "AUTH" {
                continue;
            }
            return frame;
        }
    }
}

async fn publish(port: u16, event: &Event) -> serde_json::Value {
    let mut socket = connect(port).await;
    let frame = serde_json::json!(["EVENT", event]);
    socket
        .send(Message::Text(frame.to_string().into()))
        .await
        .expect("sent");
    next_frame(&mut socket).await
}

async fn read_back(port: u16, id: &EventId) -> Vec<serde_json::Value> {
    let mut socket = connect(port).await;
    let frame = serde_json::json!(["REQ", "read-back", { "ids": [id.to_string()] }]);
    socket
        .send(Message::Text(frame.to_string().into()))
        .await
        .expect("sent");
    let mut frames = Vec::new();
    loop {
        let frame = next_frame(&mut socket).await;
        let done = frame[0] != "EVENT";
        frames.push(frame);
        if done {
            return frames;
        }
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
}

/// Publishes to one daemon, stops it, and reads the event back from a second.
fn survives_a_restart(config_dir: &Path, data_dir: Option<&Path>, env: &[(&str, &str)]) {
    // The relay refuses every EVENT without a signing key (`relay_key.rs`); any SECRET derives one.
    let mut env = env.to_vec();
    env.push(("SECRET", "store-wiring-test-secret"));
    let env = env.as_slice();
    let event = signed_note("stored by the first process");
    let runtime = runtime();

    let port = free_port();
    let first = Daemon::spawn(config_dir, data_dir, port, env);
    assert!(
        wait_ready(port, Duration::from_secs(20)),
        "the first daemon served: {}",
        first.logs()
    );
    let ok = runtime.block_on(publish(port, &event));
    let (code, logs) = first.stop();
    assert_eq!(
        ok,
        serde_json::json!(["OK", event.id.to_string(), true, ""]),
        "the event is accepted and stored: {logs}"
    );
    assert_eq!(code, Some(0), "the first daemon drained: {logs}");

    let port = free_port();
    let second = Daemon::spawn(config_dir, data_dir, port, env);
    assert!(
        wait_ready(port, Duration::from_secs(20)),
        "the second daemon served: {}",
        second.logs()
    );
    let frames = runtime.block_on(read_back(port, &event.id));
    let (code, logs) = second.stop();
    assert_eq!(code, Some(0), "the second daemon drained: {logs}");

    assert_eq!(frames.len(), 2, "one event then EOSE: {frames:?}");
    assert_eq!(frames[0][0], "EVENT");
    assert_eq!(frames[0][2]["id"], event.id.to_string());
    assert_eq!(frames[0][2]["content"], "stored by the first process");
    assert_eq!(frames[1], serde_json::json!(["EOSE", "read-back"]));
}

#[test]
fn an_event_survives_a_restart_on_lmdb() {
    let config_dir = tempfile::tempdir().expect("tempdir");
    let data_dir = tempfile::tempdir().expect("tempdir");
    write_settings(config_dir.path(), "lmdb");

    survives_a_restart(config_dir.path(), Some(data_dir.path()), &[]);

    assert!(
        nostream_storage::backend::store_exists(data_dir.path()),
        "the store is at <data-dir>/lmdb"
    );
}

#[test]
fn the_lmdb_backend_without_a_data_dir_refuses_to_start() {
    let config_dir = tempfile::tempdir().expect("tempdir");
    write_settings(config_dir.path(), "lmdb");

    let daemon = Daemon::spawn(config_dir.path(), None, free_port(), &[]);
    let (code, logs) = daemon.exit(Duration::from_secs(20));

    assert_eq!(code, Some(1), "{logs}");
    assert!(
        logs.contains("event store: the lmdb backend needs --data-dir <path>"),
        "the refusal names the flag: {logs}"
    );
    assert!(
        !logs.contains("the acceptor is listening"),
        "nothing is served: {logs}"
    );
}

#[test]
fn an_unreachable_postgres_refuses_to_start() {
    let config_dir = tempfile::tempdir().expect("tempdir");
    write_settings(config_dir.path(), "postgres");
    // A data directory the settings do not ask for. A build that resolved `postgres` and then
    // opened the LMDB store has everything it needs here, so it serves instead of refusing;
    // without the flag its own refusal for the missing flag would pass for this one.
    let data_dir = tempfile::tempdir().expect("tempdir");
    // A port nothing listens on.
    let uri = format!(
        "postgres://postgres:postgres@127.0.0.1:{}/nostream",
        free_port()
    );

    let daemon = Daemon::spawn(
        config_dir.path(),
        Some(data_dir.path()),
        free_port(),
        &[("DB_URI", &uri), ("DB_ACQUIRE_CONNECTION_TIMEOUT", "2000")],
    );
    let (code, logs) = daemon.exit(Duration::from_secs(30));

    assert_eq!(code, Some(1), "{logs}");
    assert!(
        logs.contains("event store: "),
        "the refusal is the store's: {logs}"
    );
    assert!(
        !logs.contains("the acceptor is listening"),
        "nothing is served: {logs}"
    );
    assert!(
        !nostream_storage::backend::store_exists(data_dir.path()),
        "the store the settings did not name was not opened: {logs}"
    );
}

/// A Postgres target nothing listens on, so a regressed build fails at the dial in about two
/// seconds instead of serving CI's live Postgres on 5432.
const DEAD_POSTGRES: &str = "postgres://postgres:postgres@127.0.0.1:1/nostream";

#[test]
fn a_rejected_document_that_selected_lmdb_refuses_before_opening_a_store() {
    // One bad field discards the document, and the substitution would serve the shipped
    // Postgres while the deployment was configured for LMDB. The daemon must refuse before
    // resolving a backend, opening a store or dialling the database (ADR 0022, #1305).
    let config_dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        config_dir.path().join("settings.yaml"),
        "eventStore:\n  backend: lmdb\nlimits:\n  rateLimiter:\n    strategy: random\n",
    )
    .expect("settings written");

    let daemon = Daemon::spawn(
        config_dir.path(),
        None,
        free_port(),
        &[
            ("DB_URI", DEAD_POSTGRES),
            ("DB_ACQUIRE_CONNECTION_TIMEOUT", "2000"),
        ],
    );
    let (code, logs) = daemon.exit(Duration::from_secs(30));

    let refusal = "nostreamd: refusing to start: the rejected settings document sets \
                   eventStore.backend=lmdb; the shipped defaults would serve postgres";
    assert_eq!(code, Some(2), "the refusal exits 2: {logs}");
    assert_eq!(
        logs.matches(refusal).count(),
        1,
        "the refusal line is printed once: {logs}"
    );
    let issue = logs
        .find("limits.rateLimiter.strategy: strategy must be ewma or sliding_window")
        .expect("the finding is reported");
    let refusal_at = logs.find(refusal).expect("the refusal follows the finding");
    let verdict = logs
        .find("settings invalid: 2 issues")
        .expect("the gate's count reaches main");
    assert!(issue < refusal_at, "the finding comes first: {logs}");
    assert!(refusal_at < verdict, "the verdict comes last: {logs}");
    assert!(
        !logs.contains("continuing on the shipped defaults"),
        "the refusal does not continue: {logs}"
    );
    assert!(
        !logs.contains("event store backend resolved"),
        "no backend is resolved: {logs}"
    );
}

/// Spawns the daemon on `document` against a dead Postgres and asserts it refused before any
/// store was opened.
fn assert_store_selection_refused(document: &str, refusal: &str, issues: usize) {
    let config_dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(config_dir.path().join("settings.yaml"), document).expect("settings written");

    let daemon = Daemon::spawn(
        config_dir.path(),
        None,
        free_port(),
        &[
            ("DB_URI", DEAD_POSTGRES),
            ("DB_ACQUIRE_CONNECTION_TIMEOUT", "2000"),
        ],
    );
    let (code, logs) = daemon.exit(Duration::from_secs(30));

    assert_eq!(code, Some(2), "the refusal exits 2: {logs}");
    assert_eq!(
        logs.matches(refusal).count(),
        1,
        "the refusal line is printed once: {logs}"
    );
    assert!(
        logs.contains(&format!("settings invalid: {issues} issues")),
        "the gate's count reaches main: {logs}"
    );
    assert!(
        !logs.contains("continuing on the shipped defaults"),
        "the refusal does not continue: {logs}"
    );
    assert!(
        !logs.contains("event store backend resolved"),
        "no backend is resolved: {logs}"
    );
}

#[test]
fn a_refused_event_store_subtree_refuses_before_opening_a_store() {
    // Each document is refused at `eventStore` or below, so it has no readable selection: the
    // gate refuses and names the refused path and the backend that would serve (ADR 0022).
    let cases = [
        (
            "eventStore:\n  backnd: lmdb\n",
            "nostreamd: refusing to start: the rejected settings document sets \
             eventStore.backnd=lmdb; the shipped defaults would serve postgres",
            1,
        ),
        (
            "eventStore:\n  backend: sqlite\n",
            "nostreamd: refusing to start: the rejected settings document sets \
             eventStore.backend=sqlite; the shipped defaults would serve postgres",
            2,
        ),
        (
            "eventStore: lmdb\n",
            "nostreamd: refusing to start: the rejected settings document sets \
             eventStore=lmdb; the shipped defaults would serve postgres",
            2,
        ),
        (
            "eventStore:\n  backend: [lmdb]\n",
            "nostreamd: refusing to start: the rejected settings document sets \
             eventStore.backend; the shipped defaults would serve postgres",
            3,
        ),
    ];

    for (document, refusal, issues) in cases {
        assert_store_selection_refused(document, refusal, issues);
    }
}

/// The escaped value the gate echoes for `document`, derived from the loader itself so the test
/// never pins `serde_yaml`'s block-scalar layout.
fn escaped_selection_value(document: &str) -> String {
    let config_dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(config_dir.path().join("settings.yaml"), document).expect("settings written");

    let paths = SettingsPaths::from_config_dir(&workspace_root(), config_dir.path());
    let outcome = nostream_config::load(&paths).expect("the loader never refuses");
    let selection = outcome
        .discarded_store_selection
        .expect("the rejected document made a selection");
    EscapedStr(
        selection
            .value
            .as_deref()
            .expect("the discarded selection is a scalar"),
    )
    .to_string()
}

/// Spawns the serve path on `document` against a dead Postgres and returns the lines it logged,
/// asserting it refused before opening a store.
fn refusal_logs(document: &str) -> String {
    let config_dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(config_dir.path().join("settings.yaml"), document).expect("settings written");

    let daemon = Daemon::spawn(
        config_dir.path(),
        None,
        free_port(),
        &[
            ("DB_URI", DEAD_POSTGRES),
            ("DB_ACQUIRE_CONNECTION_TIMEOUT", "2000"),
        ],
    );
    let (code, logs) = daemon.exit(Duration::from_secs(30));

    assert_eq!(code, Some(2), "the refusal exits 2: {logs}");
    assert!(
        !logs.contains("continuing on the shipped defaults"),
        "the refusal does not continue: {logs}"
    );
    assert!(
        !logs.contains("event store backend resolved"),
        "no backend is resolved: {logs}"
    );
    logs
}

/// Asserts the refusal occupies exactly one line and returns it.
fn the_one_refusal_line(logs: &str) -> &str {
    let refusals: Vec<&str> = logs
        .lines()
        .filter(|line| line.contains("refusing to start:"))
        .collect();
    assert_eq!(refusals.len(), 1, "the refusal occupies one line: {logs}");
    assert!(
        refusals[0].ends_with("; the shipped defaults would serve postgres"),
        "the suffix is on the refusal line: {logs}"
    );
    refusals[0]
}

/// A forged line's first word, so a refusal that split reads as a line beginning with it.
fn forged_line_count(logs: &str) -> usize {
    logs.lines()
        .filter(|line| line.trim_start().starts_with("nostreamd: settings valid:"))
        .count()
}

#[test]
fn a_refusal_escapes_a_newline_bearing_selection() {
    // A newline in the discarded selection must not forge a second stderr line (#1384): the
    // refusal echoes the escaped value, so the operator's text never begins a line (ADR 0022).
    let value_document = "eventStore:\n  backend: \"lmdb\\nnostreamd: settings valid: 0 issues\"\n";
    let escaped = escaped_selection_value(value_document);
    let logs = refusal_logs(value_document);

    let refusal = the_one_refusal_line(&logs);
    assert!(refusal.contains("lmdb"), "{refusal:?}");
    assert!(
        refusal.contains(&format!("eventStore.backend={escaped};")),
        "the value is escaped, derived from the loaded selection: {refusal:?} vs {escaped:?}"
    );
    assert_eq!(
        forged_line_count(&logs),
        0,
        "no forged settings-valid line: {logs}"
    );

    // The same for a key name: the finding line and the refusal both carry it escaped.
    let key_document = "eventStore:\n  \"back\\nend\": lmdb\n";
    let logs = refusal_logs(key_document);

    the_one_refusal_line(&logs);
    assert_eq!(
        logs.lines()
            .filter(|line| line.starts_with("eventStore.back\\nend: "))
            .count(),
        1,
        "the finding line is one escaped line: {logs}"
    );
    assert_eq!(
        logs.matches("eventStore.back\\nend").count(),
        2,
        "the key appears on the finding line and the refusal line: {logs}"
    );
    assert_eq!(
        forged_line_count(&logs),
        0,
        "no forged settings-valid line: {logs}"
    );
}

/// Creates a scratch database migrated to the schema and returns its URL.
async fn scratch_postgres(admin_url: &str, name: &str) -> String {
    use sqlx::Connection;
    let mut admin = sqlx::PgConnection::connect(admin_url)
        .await
        .expect("the admin database is reachable");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {name}"
    )))
    .execute(&mut admin)
    .await
    .expect("drop");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut admin)
        .await
        .expect("create");
    let (base, _admin_db) = admin_url.rsplit_once('/').expect("a database path");
    let url = format!("{base}/{name}");
    nostream_storage::PostgresBackend::connect(&url)
        .await
        .expect("the scratch database is reachable")
        .migrate()
        .await
        .expect("migrated");
    url
}

#[test]
#[ignore = "needs PARITY_ADMIN_URL, a Postgres the test may create a database on"]
fn an_event_survives_a_restart_on_postgres() {
    let admin_url = std::env::var("PARITY_ADMIN_URL").expect("PARITY_ADMIN_URL is set");
    let url = runtime().block_on(scratch_postgres(&admin_url, "nostreamd_store_wiring"));
    let config_dir = tempfile::tempdir().expect("tempdir");
    write_settings(config_dir.path(), "postgres");

    survives_a_restart(config_dir.path(), None, &[("DB_URI", &url)]);

    runtime().block_on(async {
        use sqlx::{Connection, Executor};
        let mut admin = sqlx::PgConnection::connect(&admin_url)
            .await
            .expect("the admin database is reachable");
        admin
            .execute(sqlx::AssertSqlSafe(
                "DROP DATABASE IF EXISTS nostreamd_store_wiring WITH (FORCE)".to_owned(),
            ))
            .await
            .expect("the scratch database drops");
    });
}
