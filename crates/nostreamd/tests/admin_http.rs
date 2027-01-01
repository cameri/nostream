//! AC8 — one listener, one port, in the real binary: the admin surface answers HTTP and the
//! WebSocket upgrade answers the wire on the same socket (D1, R1).
//!
//! | case | what it proves |
//! |---|---|
//! | `the_daemon_serves_the_admin_page_and_the_wire_on_one_port` | `GET /admin/` is HTML, `GET /admin/session` without a cookie is 401, and a WebSocket client's first frame is the NIP-42 challenge |
//! | `the_daemon_publishes_its_status_document` | `<config>/relay-status.json` appears, is rewritten, and carries a fresh `maintenance` row |
//! | `the_daemon_serves_the_metrics_endpoint_from_the_environment` | `METRICS_ENABLED=true` with `METRICS_TOKEN` serves `GET /metrics`, no bearer is 401, and an empty switch is 404 |
//! | `a_missing_console_directory_refuses_to_start` | with `admin.enabled`, a working directory whose `resources/` has no `admin/` exits 1 before serving, and stderr names `dashboard.html` and `--console-root` (#1330) |
//! | `a_relocated_console_root_serves_the_page_and_assets` | `--console-root` serves `GET /admin/` and every asset with 200 from a directory that is not `<cwd>/resources` (#1330) |

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The daemon child, killed when the test ends.
struct Daemon {
    child: Child,
    port: u16,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The fixture password hash `hashAdminPassword` writes for `hunter2` (salt `0x07`).
const PASSWORD_HASH: &str = "scrypt:BwcHBwcHBwcHBwcHBwcHBw==:r5daXU05UJ9EUDu45YoHMWUoQCmkVbwINYNntY1/dwrJPOt3fTi/1IWw1wp9+YXRj1Vm6IpFi+gSU0JdqZvWIw==";

impl Daemon {
    /// Waits up to `limit` for the child to exit, returning its status and everything it wrote
    /// to stderr. Panics if it is still running.
    fn exit_within(&mut self, limit: Duration) -> (std::process::ExitStatus, String) {
        let deadline = Instant::now() + limit;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("the child's status") {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "the daemon was still running after {limit:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut stderr = String::new();
        let mut pipe = self.child.stderr.take().expect("stderr is piped");
        pipe.read_to_string(&mut stderr)
            .expect("stderr is readable");
        (status, stderr)
    }
}

/// The workspace root: the directory whose `resources/` holds the shipped defaults and console.
fn workspace() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A working directory whose `resources/` holds the shipped defaults and nothing else — no
/// `admin/` — which is what a daemon needs to load its settings.
fn defaults_only_cwd() -> tempfile::TempDir {
    let cwd = tempfile::tempdir().expect("a working directory");
    let resources = cwd.path().join("resources");
    std::fs::create_dir_all(&resources).expect("resources/");
    std::fs::copy(
        workspace().join("resources").join("default-settings.yaml"),
        resources.join("default-settings.yaml"),
    )
    .expect("the shipped defaults");
    cwd
}

/// Starts `nostreamd` on a port it took from an ephemeral bind and released, with `env` set on
/// the child.
fn start_daemon(env: &[(&str, &str)]) -> (Daemon, tempfile::TempDir) {
    start_daemon_with_settings(admin_settings, env)
}

/// Settings with the admin surface on and the test password, for a daemon on `port`.
fn admin_settings(port: u16) -> String {
    format!(
        "info:\n  name: Example\n  relay_url: ws://127.0.0.1:{port}\nadmin:\n  enabled: true\n  passwordHash: \"{PASSWORD_HASH}\"\neventStore:\n  backend: lmdb\n"
    )
}

/// Starts `nostreamd` with settings built from the chosen port.
fn start_daemon_with_settings(
    settings_for: impl FnOnce(u16) -> String,
    env: &[(&str, &str)],
) -> (Daemon, tempfile::TempDir) {
    launch(settings_for, env, &workspace(), &[])
}

/// [`start_daemon`] from the working directory `cwd`, with `args` after the usual flags.
fn spawn_daemon(
    env: &[(&str, &str)],
    cwd: &std::path::Path,
    args: &[&str],
) -> (Daemon, tempfile::TempDir) {
    launch(admin_settings, env, cwd, args)
}

/// Starts `nostreamd` from `cwd` with settings built from the chosen port, `args` after the
/// usual flags, and `env` set on the child.
fn launch(
    settings_for: impl FnOnce(u16) -> String,
    env: &[(&str, &str)],
    cwd: &std::path::Path,
    args: &[&str],
) -> (Daemon, tempfile::TempDir) {
    let temp = tempfile::tempdir().expect("tempdir");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");

    // The port is taken and released, as the task asks: the daemon binds it next.
    let listener = TcpListener::bind("127.0.0.1:0").expect("an ephemeral port");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);

    let settings = settings_for(port);
    let mut file = std::fs::File::create(config_dir.join("settings.yaml")).expect("settings");
    file.write_all(settings.as_bytes()).expect("write settings");

    let mut command = Command::new(env!("CARGO_BIN_EXE_nostreamd"));
    command
        .arg("--config-dir")
        .arg(&config_dir)
        .arg("--listen-port")
        .arg(port.to_string())
        .arg("--log-level")
        .arg("info")
        // The daemon opens a real store (#1206): a scratch LMDB root beside the settings.
        .arg("--data-dir")
        .arg(temp.path().join("data"))
        .args(args)
        .current_dir(cwd)
        .env("SECRET", "a-test-secret")
        // One runtime worker, so a verification that ran on the runtime would stall the
        // listener: `main.rs` builds the runtime with `.worker_threads(WORKER_COUNT)`.
        .env("WORKER_COUNT", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (name, value) in env {
        command.env(name, value);
    }
    let child = command.spawn().expect("the daemon starts");

    (Daemon { child, port }, temp)
}

/// One HTTP/1.1 request, returning the status and the body.
async fn request(port: u16, path: &str) -> (u16, String) {
    request_with(port, path, &[]).await
}

/// One `GET` carrying `headers`, returning the status and the body.
async fn request_with(port: u16, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let mut head = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.expect("write");
    let mut response = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await;
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    (status, body)
}

/// One request carrying `headers`, returning the status, the response head and the body.
async fn request_with_head(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.expect("write");
    let mut response = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await;
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or(("", ""));
    (status, head.to_owned(), body.to_owned())
}

/// One `POST` with a JSON body, returning the status and the body.
async fn post_json(port: u16, path: &str, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.expect("write");
    let mut response = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut response)).await;
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    (status, body)
}

/// Polls `GET /admin/session` until the daemon answers, or ten seconds pass.
async fn wait_for_daemon(port: u16) -> u16 {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last = 0u16;
    while Instant::now() < deadline {
        if let Ok(addr) = format!("127.0.0.1:{port}").parse::<SocketAddr>()
            && tokio::net::TcpStream::connect(addr).await.is_ok()
        {
            let (status, _) = request(port, "/admin/session").await;
            if status != 0 {
                return status;
            }
            last = status;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    last
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_serves_the_admin_page_and_the_wire_on_one_port() {
    let (daemon, _temp) = start_daemon(&[]);
    let port = daemon.port;

    let session_status = wait_for_daemon(port).await;
    assert_eq!(session_status, 401, "GET /admin/session without a cookie");

    let (status, body) = request(port, "/admin/session").await;
    assert_eq!(status, 401);
    assert_eq!(body, "{\"error\":\"Unauthorized\"}");

    let (status, body) = request(port, "/admin/").await;
    assert_eq!(status, 200, "GET /admin/");
    assert!(
        body.starts_with("<!DOCTYPE html>"),
        "the page is HTML: {}",
        &body[..body.len().min(80)]
    );
    assert!(
        body.contains("/admin/assets/dashboard.js"),
        "the page's scripts"
    );

    // The same port still speaks the wire: the first frame is the NIP-42 challenge.
    let (mut client, response) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/"))
            .await
            .expect("the WebSocket handshake");
    // The upgrade is outside the admin router, so it carries none of its security headers.
    for name in [
        "strict-transport-security",
        "x-content-type-options",
        "x-frame-options",
        "referrer-policy",
        "x-dns-prefetch-control",
        "x-download-options",
        "x-permitted-cross-domain-policies",
        "x-xss-protection",
        "cross-origin-opener-policy",
        "cross-origin-resource-policy",
        "origin-agent-cluster",
    ] {
        assert!(
            !response.headers().contains_key(name),
            "the 101 carries no {name}"
        );
    }
    use futures_util::StreamExt;
    let message = tokio::time::timeout(Duration::from_secs(2), client.next())
        .await
        .expect("a frame within two seconds")
        .expect("a frame")
        .expect("a text frame");
    let text = message.to_string();
    assert!(
        text.starts_with("[\"AUTH\",\""),
        "the NIP-42 challenge is the first frame: {text}"
    );

    // A path outside the admin surface is an HTTP 404, not a dropped socket.
    let (status, body) = request(port, "/healthz").await;
    assert_eq!(status, 404, "the daemon is an HTTP server with one mount");
    assert_eq!(body, "Not Found");
}

/// The NIP-11 document answers on the public listener even when the admin surface is switched
/// off, and the non-NIP-11 root keeps its existing behaviour.
#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_serves_nip11_with_admin_disabled() {
    let (daemon, _temp) = start_daemon_with_settings(
        |port| {
            format!(
                "info:\n  name: Example\n  relay_url: ws://127.0.0.1:{port}\nadmin:\n  enabled: false\neventStore:\n  backend: lmdb\npeering:\n  enabled: true\n  contact: mailto:ops@example.com\n  endpoint: wss://relay.example.com\n  minRequestPowDifficulty: 8\n  scopes:\n    - kinds: [1, 6]\n      windowSeconds: 3600\n  terms:\n    - amount: 1000\n      unit: msats\n      period: 2592000\n"
            )
        },
        &[],
    );
    let port = daemon.port;

    // The admin gate answers 404 with the surface off; reaching that answer means the
    // listener is up.
    assert_eq!(wait_for_daemon(port).await, 404);

    let (status, head, body) =
        request_with_head(port, "GET", "/", &[("Accept", "application/nostr+json")]).await;
    assert_eq!(status, 200, "the NIP-11 document: {body}");
    let head = head.to_ascii_lowercase();
    assert!(
        head.contains("content-type: application/nostr+json"),
        "the NIP-11 content type: {head}"
    );
    assert!(
        head.contains("access-control-allow-origin: *"),
        "the capture's permissive CORS: {head}"
    );
    let document: Value = serde_json::from_str(&body).expect("a JSON document");
    assert!(
        document["self"].as_str().is_some_and(|key| key.len() == 64),
        "self is the relay key: {document}"
    );
    assert!(
        document["supported_nips"]
            .as_array()
            .is_some_and(|nips| !nips.is_empty()),
        "supported_nips: {document}"
    );
    assert_eq!(document["peering"]["enabled"], true);
    assert_eq!(document["peering"]["contact"], "mailto:ops@example.com");
    assert_eq!(document["peering"]["endpoint"], "wss://relay.example.com");
    assert_eq!(document["peering"]["min_pow_difficulty"], 8);
    assert_eq!(
        document["peering"]["scopes"],
        serde_json::json!([{ "kinds": [1, 6], "window_seconds": 3600 }])
    );
    assert_eq!(
        document["peering"]["terms"],
        serde_json::json!([{ "amount": 1000, "unit": "msats", "period": 2592000 }])
    );

    // Repeated `Accept` headers are combined, as the capture's helper does.
    let (status, _head, body) = request_with_head(
        port,
        "GET",
        "/",
        &[
            ("Accept", "text/html"),
            ("Accept", "application/nostr+json"),
        ],
    )
    .await;
    assert_eq!(status, 200, "the second Accept header: {body}");

    // A browser preflight carries `Accept: */*`, not the GET's NIP-11 token.
    let (status, head, _) = request_with_head(
        port,
        "OPTIONS",
        "/",
        &[("Accept", "*/*"), ("Access-Control-Request-Method", "GET")],
    )
    .await;
    assert_eq!(status, 204, "the preflight: {head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("access-control-allow-origin: *"),
        "the preflight CORS: {head}"
    );

    // Without the explicit NIP-11 accept header, the root keeps the admin router's behaviour.
    let (status, body) = request(port, "/").await;
    assert_eq!(status, 404);
    assert_eq!(body, "Not Found");

    // A zero-quality token is not an explicit accept.
    let (status, _) = request_with(port, "/", &[("Accept", "application/nostr+json;q=0")]).await;
    assert_eq!(status, 404);

    // The WebSocket upgrade on the same listener is unaffected.
    let (mut client, _response) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/"))
            .await
            .expect("the WebSocket handshake");
    use futures_util::StreamExt;
    let message = tokio::time::timeout(Duration::from_secs(2), client.next())
        .await
        .expect("a frame within two seconds")
        .expect("a frame")
        .expect("a text frame");
    assert!(message.to_string().starts_with("[\"AUTH\",\""));
}

/// D15 — scrypt runs on the blocking pool. With **one** runtime worker (`WORKER_COUNT=1`, the
/// value `main.rs` hands `.worker_threads`), a verification that ran on the runtime would leave
/// the listener unable to answer until it finished: measured, the synchronous path returns from
/// `GET /admin/session` after about 1.7 s, and the offloaded one in about 13 ms. The bound is
/// **500 ms** — far above the offload's cost and far below the synchronous path's.
#[tokio::test(flavor = "multi_thread")]
async fn a_login_verification_does_not_stall_the_listener() {
    let (daemon, _temp) = start_daemon(&[]);
    let port = daemon.port;
    assert_eq!(wait_for_daemon(port).await, 401);

    // The wire is live before the login starts: the NIP-42 challenge is the first frame.
    let (mut client, _response) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/"))
            .await
            .expect("the WebSocket handshake");
    use futures_util::StreamExt;
    let challenge = tokio::time::timeout(Duration::from_secs(2), client.next())
        .await
        .expect("the NIP-42 challenge")
        .expect("a frame")
        .expect("a text frame");
    assert!(challenge.to_string().starts_with("[\"AUTH\",\""));

    let login =
        tokio::spawn(
            async move { post_json(port, "/admin/login", "{\"password\":\"hunter2\"}").await },
        );
    // Let the request reach the daemon before the probe goes out.
    tokio::time::sleep(Duration::from_millis(50)).await;

    let started = Instant::now();
    let (status, _body) = request(port, "/admin/session").await;
    let elapsed = started.elapsed();
    println!("listener answered in {elapsed:?}");
    assert_eq!(status, 401, "the listener answered during the verification");
    assert!(
        elapsed < Duration::from_millis(500),
        "the listener answered in {elapsed:?} with one runtime worker; the bound is 500 ms \
         (offload ~13 ms, a verification on the runtime ~1.7 s)"
    );

    let (status, _body) = login.await.expect("the login task");
    assert_eq!(
        status, 200,
        "the login completes after the listener answered"
    );
}

/// The status document's keys, and whether its `maintenance` row carries a heartbeat the
/// daemon published.
fn published_document(raw: &str) -> Option<Value> {
    let document: Value = serde_json::from_str(raw).ok()?;
    let fresh = document["workers"].as_array()?.iter().any(|row| {
        row["type"] == "maintenance" && row["stale"] == false && row["heartbeat"].is_object()
    });

    fresh.then_some(document)
}

/// R6 and R7 — the only criterion that proves a writer runs: the daemon's own process writes
/// `<config>/relay-status.json` at start, rewrites it on its cadence, and its `maintenance` row
/// is fresh because the heartbeat publisher in the same process published one.
#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_publishes_its_status_document() {
    let (daemon, temp) = start_daemon(&[]);
    wait_for_daemon(daemon.port).await;
    let path = temp.path().join("config").join("relay-status.json");

    // Three cadences: the writer's first tick cannot race the heartbeat publisher's, so the
    // reading is a document whose row is already fresh.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut document = None;
    while Instant::now() < deadline {
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Some(parsed) = published_document(&raw)
        {
            document = Some(parsed);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let document = document.expect("the daemon publishes a status document within 15 s");

    let keys: BTreeSet<&str> = document
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "generatedAt",
            "uptimeSeconds",
            "activeConnections",
            "relayPubkey",
            "workers"
        ]),
        "the document's five keys: {document}"
    );
    // The relay's own identity, so the door reports the key this process signs with.
    let relay_pubkey = document["relayPubkey"]
        .as_str()
        .expect("the document names the relay's key");
    assert_eq!(relay_pubkey.len(), 64, "{relay_pubkey}");
    assert!(
        relay_pubkey
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')),
        "x-only hex: {relay_pubkey}"
    );
    assert_eq!(
        document["activeConnections"],
        serde_json::json!(0),
        "nothing is connected to this daemon: {document}"
    );
    assert!(
        document["uptimeSeconds"].is_number(),
        "uptime is a number: {document}"
    );

    // Two writes, not one: the modification time moves within the poll.
    let first = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .expect("the file's modification time");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut rewritten = false;
    while Instant::now() < deadline {
        let later = std::fs::metadata(&path).and_then(|metadata| metadata.modified());
        if later.is_ok_and(|later| later > first) {
            rewritten = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(rewritten, "the writer rewrites the document on its cadence");
}

/// R9 — the environment reaches the real binary. `METRICS_ENABLED=true` with
/// `METRICS_TOKEN=probe-token` serves the exposition to a bearer-tokened scrape and answers
/// `401` without it; a second daemon with `METRICS_ENABLED=""` set explicitly answers `404`,
/// so the empty value overrides the test runner's environment rather than relying on the
/// variable being absent.
#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_serves_the_metrics_endpoint_from_the_environment() {
    let (daemon, _temp) = start_daemon(&[
        ("METRICS_ENABLED", "true"),
        ("METRICS_TOKEN", "probe-token"),
    ]);
    let port = daemon.port;
    wait_for_daemon(port).await;

    let (status, body) =
        request_with(port, "/metrics", &[("authorization", "Bearer probe-token")]).await;
    assert_eq!(status, 200, "/metrics with the bearer token: {body}");
    assert!(
        body.contains("# TYPE nostream_connections_total counter"),
        "the exposition's type line: {body}"
    );
    assert!(
        body.lines()
            .any(|line| line == "nostream_connections_total 0"),
        "nothing connected to this daemon: {body}"
    );

    let (status, body) = request(port, "/metrics").await;
    assert_eq!(status, 401, "/metrics without the bearer token");
    assert_eq!(body, "{\"error\":\"Unauthorized\"}");

    let (daemon, _temp) = start_daemon(&[("METRICS_ENABLED", "")]);
    let port = daemon.port;
    wait_for_daemon(port).await;

    let (status, body) = request(port, "/metrics").await;
    assert_eq!(status, 404, "an empty METRICS_ENABLED leaves the path off");
    assert_eq!(body, "Not Found");
}

/// #1330 — with `admin.enabled: true`, a working directory whose `resources/` has no `admin/`
/// refuses the start before the daemon serves, and stderr names the missing console file.
#[test]
fn a_missing_console_directory_refuses_to_start() {
    let cwd = defaults_only_cwd();
    let (mut daemon, _temp) = spawn_daemon(&[], cwd.path(), &[]);

    let (status, stderr) = daemon.exit_within(Duration::from_secs(30));

    assert_eq!(status.code(), Some(1), "the start is refused: {stderr}");
    assert!(
        stderr.contains("dashboard.html") && stderr.contains("is missing"),
        "stderr names the missing console file: {stderr}"
    );
    assert!(
        stderr.contains("--console-root"),
        "stderr names the flag: {stderr}"
    );
}

/// #1330 — `--console-root` serves the page and every asset from a directory that is not
/// `<cwd>/resources`; the working directory here has no console at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_relocated_console_root_serves_the_page_and_assets() {
    let cwd = defaults_only_cwd();
    let console_root = tempfile::tempdir().expect("a console root");
    let shipped = workspace().join("resources").join("admin");
    let relocated = console_root.path().join("admin");
    std::fs::create_dir_all(relocated.join("assets")).expect("the assets directory");
    std::fs::copy(
        shipped.join("dashboard.html"),
        relocated.join("dashboard.html"),
    )
    .expect("the page");
    let mut assets = Vec::new();
    for entry in std::fs::read_dir(shipped.join("assets")).expect("the shipped assets") {
        let name = entry.expect("an asset").file_name();
        let name = name.into_string().expect("a UTF-8 asset name");
        std::fs::copy(
            shipped.join("assets").join(&name),
            relocated.join("assets").join(&name),
        )
        .expect("an asset");
        assets.push(name);
    }
    assert!(
        assets.iter().any(|name| name == "dashboard.js"),
        "the shipped assets: {assets:?}"
    );

    let root = console_root.path().to_str().expect("a UTF-8 path");
    let (daemon, _temp) = spawn_daemon(&[], cwd.path(), &["--console-root", root]);
    let port = daemon.port;
    assert_eq!(wait_for_daemon(port).await, 401, "the daemon answers");

    let (status, body) = request(port, "/admin/").await;
    assert_eq!(status, 200, "GET /admin/ from the relocated root");
    assert!(
        body.starts_with("<!DOCTYPE html>"),
        "the page is HTML: {}",
        &body[..body.len().min(80)]
    );
    for name in &assets {
        let (status, _body) = request(port, &format!("/admin/assets/{name}")).await;
        assert_eq!(
            status, 200,
            "GET /admin/assets/{name} from the relocated root"
        );
    }
}
