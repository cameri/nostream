//! #946 — relay error and telemetry paths never block on an undrained stdout pipe.
//!
//! | case | Rust test |
//! |---|---|
//! | undrained stdout: flood and HTTP probe finish within their deadlines, SIGINT exits 0 | `undrained_stdout_does_not_block_the_relay` |
//! | drained stdout baseline: same flood and probe, normal exit flushes `drained; exiting` | `drained_stdout_still_delivers_the_normal_exit_line` |
//! | broken stdout pipe: same flood and probe, process alive and no panic on stderr | `broken_stdout_pipe_does_not_panic_or_stop_service` |
//! | exit flush: queued records behind a full stdout pipe wait for the bounded exit drain | `exit_flush_drains_records_queued_behind_a_full_stdout_pipe` |
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The measured recon flood size.
const FLOOD_CONNECTIONS: usize = 1_500;
/// Enough debug lines to fill a 64 KiB stdout pipe while leaving queue room for exit lines.
const EXIT_FLUSH_CONNECTIONS: usize = 1_100;
/// The quiet gap before reading stdout during SIGINT, so an exit without flush loses the queue.
const EXIT_FLUSH_DRAIN_DELAY: Duration = Duration::from_millis(250);
/// How long the daemon has to answer before the flood starts.
const READY_DEADLINE: Duration = Duration::from_secs(20);
/// The probe deadline after the flood.
const PROBE_DEADLINE: Duration = Duration::from_secs(5);
/// The flood deadline.
const FLOOD_DEADLINE: Duration = Duration::from_secs(20);
/// The bound on SIGINT exit.
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(5);
/// The fixture password hash `hashAdminPassword` writes for `hunter2`.
const PASSWORD_HASH: &str = "scrypt:BwcHBwcHBwcHBwcHBwcHBw==:r5daXU05UJ9EUDu45YoHMWUoQCmkVbwINYNntY1/dwrJPOt3fTi/1IWw1wp9+YXRj1Vm6IpFi+gSU0JdqZvWIw==";

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .canonicalize()
        .expect("the workspace root exists")
}

/// A port the caller can hand to the daemon: bound to prove it is free, read, then released.
fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("an ephemeral port");
    listener.local_addr().expect("the ephemeral address").port()
}

/// One scratch config dir, its LMDB data root and its kept `TempDir`.
fn scratch_config(port: u16) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().expect("tempdir");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    let settings = format!(
        "info:\n  name: Example\n  relay_url: ws://127.0.0.1:{port}\nadmin:\n  enabled: true\n  passwordHash: \"{PASSWORD_HASH}\"\neventStore:\n  backend: lmdb\n"
    );
    std::fs::write(config_dir.join("settings.yaml"), settings).expect("write settings");
    let data_dir = temp.path().join("data");
    (temp, config_dir, data_dir)
}

/// A spawned `nostreamd`, with stdout left where the test puts it and stderr captured on a thread.
struct Daemon {
    child: Child,
    stdout: Option<ChildStdout>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_thread: Option<JoinHandle<()>>,
    stdout_thread: Option<JoinHandle<Vec<u8>>>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stdout_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Daemon {
    fn spawn(port: u16, config_dir: &Path, data_dir: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nostreamd"));
        command
            .arg("--config-dir")
            .arg(config_dir)
            .arg("--listen-port")
            .arg(port.to_string())
            .arg("--log-level")
            .arg("debug")
            .arg("--data-dir")
            .arg(data_dir)
            .current_dir(workspace_root())
            .env("SECRET", "a-test-secret")
            // One runtime worker, as the recon measured the undrained blocking shape.
            .env("WORKER_COUNT", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("nostreamd starts");
        let stdout = child.stdout.take();
        let stderr_pipe = child.stderr.take().expect("stderr is piped");
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let stderr_sink = Arc::clone(&stderr);
        let stderr_thread = std::thread::spawn(move || drain_stderr(stderr_pipe, stderr_sink));
        Self {
            child,
            stdout,
            stderr,
            stderr_thread: Some(stderr_thread),
            stdout_thread: None,
        }
    }

    fn stderr_text(&self) -> String {
        let bytes = self
            .stderr
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn join_stderr(&mut self) {
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }

    fn join_stdout(&mut self) -> Vec<u8> {
        self.stdout_thread
            .take()
            .map(|handle| handle.join().unwrap_or_default())
            .unwrap_or_default()
    }

    fn wait_exit(&mut self, deadline: Duration) -> Option<ExitStatus> {
        let until = Instant::now() + deadline;
        loop {
            match self.child.try_wait().expect("wait works") {
                Some(status) => return Some(status),
                None if Instant::now() >= until => return None,
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn is_alive(&mut self) -> bool {
        self.child.try_wait().expect("wait works").is_none()
    }
}

fn drain_stderr(mut pipe: ChildStderr, sink: Arc<Mutex<Vec<u8>>>) {
    let mut buffer = [0u8; 4096];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => sink
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

/// Waits until `GET /` answers, so the accept loop and HTTP fallback are both running.
fn wait_ready(port: u16, deadline: Duration) -> bool {
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        if probe(port, Duration::from_millis(500)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

/// Opens [`FLOOD_CONNECTIONS`] raw TCP connections writing non-HTTP bytes, bounded by `deadline`.
fn flood(port: u16, deadline: Duration) -> Result<Duration, String> {
    flood_connections(port, FLOOD_CONNECTIONS, deadline)
}

/// Opens `connections` raw TCP connections writing non-HTTP bytes, bounded by `deadline`.
fn flood_connections(
    port: u16,
    connections: usize,
    deadline: Duration,
) -> Result<Duration, String> {
    let start = Instant::now();
    let until = start + deadline;
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    for index in 0..connections {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "flood timed out after {index} of {connections} connections"
            ));
        }
        let mut stream = TcpStream::connect_timeout(&address, remaining)
            .map_err(|error| format!("flood connection {index} connect: {error}"))?;
        stream
            .set_write_timeout(Some(remaining))
            .map_err(|error| format!("flood connection {index} timeout: {error}"))?;
        stream
            .write_all(b"garbage\r\n\r\n")
            .map_err(|error| format!("flood connection {index} write: {error}"))?;
    }
    Ok(start.elapsed())
}

/// Sends `GET / HTTP/1.1` and returns its status code within `deadline`.
fn probe(port: u16, deadline: Duration) -> Result<u16, String> {
    let until = Instant::now() + deadline;
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, deadline)
        .map_err(|error| format!("connect: {error}"))?;
    let remaining = until.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("probe timed out before writing the request".to_owned());
    }
    stream
        .set_write_timeout(Some(remaining))
        .map_err(|error| format!("write timeout: {error}"))?;
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .map_err(|error| format!("write: {error}"))?;

    let mut response = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("probe timed out waiting for the response".to_owned());
        }
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|error| format!("read timeout: {error}"))?;
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                response.extend_from_slice(&buffer[..read]);
                if response.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(format!("probe timed out reading: {error}"));
            }
            Err(error) => return Err(format!("read: {error}")),
        }
    }

    let response = String::from_utf8_lossy(&response);
    response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| format!("no status line in response: {response:?}"))
}

/// Reads one byte from stdout and closes the read end, so later writes get `EPIPE`.
fn close_after_one_byte(stdout: ChildStdout, deadline: Duration) -> Result<(), String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut stdout = stdout;
        let mut byte = [0u8; 1];
        let result = stdout
            .read_exact(&mut byte)
            .map(|_| ())
            .map_err(|error| error.to_string());
        drop(stdout);
        let _ = sender.send(result);
    });
    receiver
        .recv_timeout(deadline)
        .map_err(|_| "no stdout byte arrived before the deadline".to_owned())?
}

fn send_sigint(pid: u32) {
    let status = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .expect("kill runs");
    assert!(status.success(), "SIGINT was delivered");
}

/// Waits until the daemon's caught-signal set names SIGINT (`/proc/<pid>/status`, `SigCgt`).
#[cfg(target_os = "linux")]
fn wait_drainable(pid: u32, deadline: Duration) -> bool {
    const SIGINT: u64 = 1 << (2 - 1);
    let status = format!("/proc/{pid}/status");
    let until = Instant::now() + deadline;
    while Instant::now() < until {
        let caught = std::fs::read_to_string(&status).ok().and_then(|text| {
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

#[cfg(not(target_os = "linux"))]
fn wait_drainable(_pid: u32, _deadline: Duration) -> bool {
    std::thread::sleep(Duration::from_millis(500));
    true
}

#[test]
fn undrained_stdout_does_not_block_the_relay() {
    let port = free_port();
    let (_temp, config_dir, data_dir) = scratch_config(port);
    let mut daemon = Daemon::spawn(port, &config_dir, &data_dir);
    assert!(
        wait_ready(port, READY_DEADLINE),
        "the daemon answered before the flood: {}",
        daemon.stderr_text()
    );

    // stdout stays in `daemon.stdout` and is never read.
    let flood_result = flood(port, FLOOD_DEADLINE);
    let probe_result = probe(port, PROBE_DEADLINE);

    assert!(
        flood_result.is_ok(),
        "the flood completed within {FLOOD_DEADLINE:?}: {flood_result:?}"
    );
    let code = probe_result.unwrap_or_else(|error| panic!("the HTTP probe answered: {error}"));
    assert_eq!(code, 404, "GET / answered after the flood");
    assert!(daemon.is_alive(), "the daemon is alive after the flood");

    assert!(
        wait_drainable(daemon.child.id(), READY_DEADLINE),
        "the daemon installed its SIGINT handler"
    );
    send_sigint(daemon.child.id());
    let status = daemon
        .wait_exit(SHUTDOWN_DEADLINE)
        .unwrap_or_else(|| panic!("the daemon exited within {SHUTDOWN_DEADLINE:?} after SIGINT"));
    assert_eq!(
        status.code(),
        Some(0),
        "exit code after SIGINT: {}",
        daemon.stderr_text()
    );
    daemon.join_stderr();
    let stderr = daemon.stderr_text();
    assert!(!stderr.contains("panicked"), "no panic on stderr: {stderr}");
}

#[test]
fn drained_stdout_still_delivers_the_normal_exit_line() {
    let port = free_port();
    let (_temp, config_dir, data_dir) = scratch_config(port);
    let mut daemon = Daemon::spawn(port, &config_dir, &data_dir);
    let stdout = daemon.stdout.take().expect("stdout is piped");
    daemon.stdout_thread = Some(std::thread::spawn(move || {
        let mut stdout = stdout;
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    }));
    assert!(
        wait_ready(port, READY_DEADLINE),
        "the daemon answered before the flood: {}",
        daemon.stderr_text()
    );

    let flood_result = flood(port, FLOOD_DEADLINE);
    let probe_result = probe(port, PROBE_DEADLINE);

    assert!(
        flood_result.is_ok(),
        "the flood completed within {FLOOD_DEADLINE:?}: {flood_result:?}"
    );
    let code = probe_result.unwrap_or_else(|error| panic!("the HTTP probe answered: {error}"));
    assert_eq!(code, 404, "GET / answered after the flood");

    assert!(
        wait_drainable(daemon.child.id(), READY_DEADLINE),
        "the daemon installed its SIGINT handler"
    );
    send_sigint(daemon.child.id());
    let status = daemon
        .wait_exit(SHUTDOWN_DEADLINE)
        .unwrap_or_else(|| panic!("the daemon exited within {SHUTDOWN_DEADLINE:?} after SIGINT"));
    assert_eq!(
        status.code(),
        Some(0),
        "exit code after SIGINT: {}",
        daemon.stderr_text()
    );
    daemon.join_stderr();
    let stdout = daemon.join_stdout();
    let stdout = String::from_utf8_lossy(&stdout);
    assert!(
        stdout.contains("drained; exiting"),
        "normal exit delivered its final line: {stdout}"
    );
    let stderr = daemon.stderr_text();
    assert!(!stderr.contains("panicked"), "no panic on stderr: {stderr}");
}

#[test]
fn broken_stdout_pipe_does_not_panic_or_stop_service() {
    let port = free_port();
    let (_temp, config_dir, data_dir) = scratch_config(port);
    let mut daemon = Daemon::spawn(port, &config_dir, &data_dir);
    assert!(
        wait_ready(port, READY_DEADLINE),
        "the daemon answered before the flood: {}",
        daemon.stderr_text()
    );
    let stdout = daemon.stdout.take().expect("stdout is piped");
    close_after_one_byte(stdout, READY_DEADLINE)
        .unwrap_or_else(|error| panic!("stdout byte: {error}"));

    let flood_result = flood(port, FLOOD_DEADLINE);
    let probe_result = probe(port, PROBE_DEADLINE);

    assert!(
        flood_result.is_ok(),
        "the flood completed within {FLOOD_DEADLINE:?}: {flood_result:?}"
    );
    let code = probe_result.unwrap_or_else(|error| panic!("the HTTP probe answered: {error}"));
    assert_eq!(code, 404, "GET / answered after the flood");
    assert!(daemon.is_alive(), "the daemon is alive after the flood");

    assert!(
        wait_drainable(daemon.child.id(), READY_DEADLINE),
        "the daemon installed its SIGINT handler"
    );
    send_sigint(daemon.child.id());
    let status = daemon
        .wait_exit(SHUTDOWN_DEADLINE)
        .unwrap_or_else(|| panic!("the daemon exited within {SHUTDOWN_DEADLINE:?} after SIGINT"));
    assert_eq!(
        status.code(),
        Some(0),
        "exit code after SIGINT: {}",
        daemon.stderr_text()
    );
    daemon.join_stderr();
    let stderr = daemon.stderr_text();
    assert!(!stderr.contains("panicked"), "no panic on stderr: {stderr}");
}

#[test]
fn exit_flush_drains_records_queued_behind_a_full_stdout_pipe() {
    let port = free_port();
    let (_temp, config_dir, data_dir) = scratch_config(port);
    let mut daemon = Daemon::spawn(port, &config_dir, &data_dir);
    assert!(
        wait_ready(port, READY_DEADLINE),
        "the daemon answered before the flood: {}",
        daemon.stderr_text()
    );
    let flood_result = flood_connections(port, EXIT_FLUSH_CONNECTIONS, FLOOD_DEADLINE);
    assert!(
        flood_result.is_ok(),
        "the flood completed within {FLOOD_DEADLINE:?}: {flood_result:?}"
    );
    assert!(daemon.is_alive(), "the daemon is alive after the flood");

    assert!(
        wait_drainable(daemon.child.id(), READY_DEADLINE),
        "the daemon installed its SIGINT handler"
    );
    send_sigint(daemon.child.id());
    // Keep stdout unread while the daemon drains and enters its exit flush: the writer thread
    // is blocked on the full pipe and `drained; exiting` is still queued.
    std::thread::sleep(EXIT_FLUSH_DRAIN_DELAY);
    let stdout = daemon.stdout.take().expect("stdout is piped");
    daemon.stdout_thread = Some(std::thread::spawn(move || {
        let mut stdout = stdout;
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    }));

    let status = daemon
        .wait_exit(SHUTDOWN_DEADLINE)
        .unwrap_or_else(|| panic!("the daemon exited within {SHUTDOWN_DEADLINE:?} after SIGINT"));
    assert_eq!(
        status.code(),
        Some(0),
        "exit code after SIGINT: {}",
        daemon.stderr_text()
    );
    daemon.join_stderr();
    let stdout = daemon.join_stdout();
    let stdout = String::from_utf8_lossy(&stdout);
    assert!(
        stdout.contains("drained; exiting"),
        "the exit flush delivered queued records ({} bytes read)",
        stdout.len()
    );
    let stderr = daemon.stderr_text();
    assert!(!stderr.contains("panicked"), "no panic on stderr: {stderr}");
}
