//! The HTTP half of the one listener: `nostream-admin`'s router served over the sockets the
//! relay's accept loop hands over, plus the environment resolution the admin state needs.
//!
//! `nostream-admin` builds a `Router` and never binds (D13); this module is where the daemon
//! turns one accepted `TcpStream` into HTTP/1.1 for it (D1), through `hyper` and
//! `hyper-util`'s service adapter.
//!
//! The scrape endpoint's two environment variables are read here, once, and never behind the
//! edge (ADR 0021, decision 2): `METRICS_ENABLED` turns `GET <prefix>/metrics` on, and only for
//! the exact strings `true` and `1`; `METRICS_TOKEN` is the bearer token it accepts, and an
//! absent or empty value leaves the endpoint answering `401` to everything.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use nostream_admin::{AdminState, GrafanaSettings, PrometheusMetrics};
use nostream_config::settings::Settings;
use nostream_core::Pubkey;
use nostream_core::lifecycle::ShutdownState;
use nostream_relay::connection_cap::ConnectionCap;
use nostream_relay::metrics::RelayMetrics;
use nostream_relay::nip11;

use crate::DaemonError;

/// The HTTP fallback the relay's accept loop calls.
#[derive(Debug, Clone)]
pub struct AdminHttp {
    router: Router,
}

impl AdminHttp {
    /// Wraps a built router and puts the NIP-11 document in front of it.
    ///
    /// The document answers on the public root before the admin gate runs, so it is reachable
    /// with `admin.enabled: false`. Every other request continues to the admin router.
    pub fn new(
        router: Router,
        state: Arc<AdminState>,
        settings: Arc<Settings>,
        relay_pubkey: Option<Pubkey>,
        nip77_available: bool,
    ) -> Arc<Self> {
        let path_prefix =
            nostream_admin::utils::http::path_prefix_from_relay_url(&settings.info.relay_url);
        let router = router.layer(middleware::from_fn_with_state(
            Nip11State {
                state,
                settings,
                path_prefix,
                relay_pubkey,
                nip77_available,
            },
            nip11_middleware,
        ));
        Arc::new(Self { router })
    }
}

/// The state the NIP-11 middleware reads: the daemon's **running** settings (the ones every
/// relay handler enforces, not `AdminState::settings()`'s per-request reread), the admin state
/// (paths and clock), the mount prefix and the daemon's signing key.
#[derive(Clone)]
struct Nip11State {
    state: Arc<AdminState>,
    settings: Arc<Settings>,
    path_prefix: String,
    relay_pubkey: Option<Pubkey>,
    nip77_available: bool,
}

/// Serves the NIP-11 document at the public root before the admin surface runs.
///
/// The document is rebuilt per request: `peering`, `fees` and `self` follow the current
/// settings/status, and `limitation` follows the same settings the handlers enforce, so the
/// advertised bounds cannot drift from the enforced ones.
async fn nip11_middleware(
    State(nip11): State<Nip11State>,
    request: Request,
    next: Next,
) -> Response {
    if !is_nip11_request(&request, &nip11) {
        return next.run(request).await;
    }

    if request.method() == Method::OPTIONS {
        return with_cors(StatusCode::NO_CONTENT.into_response());
    }

    // The status document's key is authoritative while it is fresh; otherwise the daemon's
    // own signing key is. `resolve_self` keeps a parsable `info.self`/`info.pubkey` as the
    // last resort, matching the capture.
    let status_pubkey =
        nostream_admin::utils::status::read(nip11.state.paths(), nip11.state.clock().now_ms())
            .ok()
            .and_then(|published| published.document.relay_pubkey);
    let self_pubkey = nip11::resolve_self(&nip11.settings, status_pubkey.or(nip11.relay_pubkey));
    let document = nip11::document_with_nip77_available(
        &nip11.settings,
        env!("CARGO_PKG_VERSION"),
        self_pubkey,
        nip11.nip77_available,
    );

    let mut response = axum::Json(document).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/nostr+json"),
    );
    with_cors(response)
}

/// Whether the request is the NIP-11 probe: the public root, a GET/OPTIONS, and — for GET —
/// an explicit `application/nostr+json` accept token with a positive quality. A browser
/// preflight carries `Accept: */*`, so OPTIONS is accepted on the root without the token.
fn is_nip11_request(request: &Request, nip11: &Nip11State) -> bool {
    let get = request.method() == Method::GET;
    let options = request.method() == Method::OPTIONS;
    if !get && !options {
        return false;
    }
    if !is_root_path(request.uri().path(), &nip11.path_prefix) {
        return false;
    }

    options || has_nostr_json_accept(request.headers())
}

/// The public root, with or without the configured mount prefix.
fn is_root_path(path: &str, prefix: &str) -> bool {
    if path == "/" {
        return true;
    }
    if prefix.is_empty() {
        return false;
    }
    path == prefix || path == format!("{prefix}/")
}

/// `hasExplicitNostrJsonAcceptHeader`: any `application/nostr+json` token with `q > 0`
/// (or no `q`) across every `Accept` header value.
fn has_nostr_json_accept(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .any(|value| value.to_str().is_ok_and(accepts_nostr_json))
}

/// Whether one `Accept` value carries an acceptable `application/nostr+json` token.
fn accepts_nostr_json(value: &str) -> bool {
    value.split(',').any(|token| {
        let mut parts = token.split(';');
        let media = parts.next().unwrap_or_default().trim();
        if !media.eq_ignore_ascii_case("application/nostr+json") {
            return false;
        }
        parts.all(|parameter| {
            let parameter = parameter.trim().to_ascii_lowercase();
            let Some(raw) = parameter.strip_prefix("q=") else {
                return true;
            };
            raw.parse::<f32>().is_ok_and(|quality| quality > 0.0)
        })
    })
}

/// The CORS set the capture sends with the document and the preflight.
fn with_cors(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, OPTIONS"),
    );
    response
}

impl nostream_relay::dispatch::HttpFallback for AdminHttp {
    fn serve(
        &self,
        stream: tokio::net::TcpStream,
        peer: SocketAddr,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let router = nostream_admin::with_peer_address(self.router.clone(), peer);
        Box::pin(async move {
            let io = TokioIo::new(stream);
            let service = TowerToHyperService::new(router);
            if let Err(error) = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await
            {
                tracing::debug!(%peer, error = %error, "an HTTP connection ended with an error");
            }
        })
    }
}

/// Builds the admin state and its router.
pub fn compose(
    paths: nostream_config::SettingsPaths,
    resources_root: std::path::PathBuf,
    stores: Arc<nostream_services::ServiceStores>,
    http: Arc<dyn nostream_services::HttpClient>,
    fetch: Arc<dyn nostream_core::nip05::Nip05Fetch>,
    metrics: Option<Arc<PrometheusMetrics>>,
) -> Result<(Arc<AdminState>, Router), DaemonError> {
    let state = Arc::new(AdminState::new(nostream_admin::AdminStateConfig {
        paths,
        resources_root,
        secret: secret_from_env(),
        stores,
        http,
        fetch,
        limiter: None,
        login_verifier: None,
        clock: Arc::new(nostream_core::clock::SystemClock),
        grafana: grafana_from_env(),
        metrics_interval: metrics_interval_from_env(),
        worker_type: worker_type(),
        worker_index: worker_index(),
        worker_count_override: worker_count_override(),
        password_override: password_override(),
        metrics,
    }));

    let router = nostream_admin::mount(Arc::clone(&state));
    Ok((state, router))
}

/// Refuses a console root that cannot serve the console (#1330): `admin/dashboard.html` must be
/// a file and `admin/assets` a directory under `root`. The page handler reads the page per
/// request and answers `500` when it is gone, and the asset handler answers `404`, so without
/// this check a misplaced console only shows when a browser asks for it. The error names the
/// first missing path.
pub fn check_console_root(root: &std::path::Path) -> Result<(), DaemonError> {
    let console = root.join("admin");
    let page = console.join("dashboard.html");
    if !page.is_file() {
        return Err(DaemonError::ConsoleMissing { path: page });
    }
    let assets = console.join("assets");
    if !assets.is_dir() {
        return Err(DaemonError::ConsoleMissing { path: assets });
    }
    Ok(())
}

/// One warning when the surface is on and the session key is absent (R3): every login and
/// session check would answer `500` from then on.
pub fn warn_when_the_surface_has_no_secret(state: &AdminState) {
    let enabled = state
        .settings()
        .ok()
        .and_then(|settings| settings.admin.map(|admin| admin.enabled))
        .unwrap_or(false);
    if enabled && state.secret().is_none() {
        tracing::warn!(
            "admin.enabled is true and SECRET is not set; every admin login and session check will answer 500"
        );
    }
}

/// Publishes the `maintenance` heartbeat at start and every
/// [`nostream_admin::state::HEARTBEAT_INTERVAL`] until the drain (R11).
pub async fn publish_heartbeats(state: Arc<AdminState>, shutdown: ShutdownState) {
    state.publish_heartbeat("maintenance", None);
    let mut interval = tokio::time::interval(nostream_admin::state::HEARTBEAT_INTERVAL);
    interval.tick().await;
    loop {
        tokio::select! {
            _ = interval.tick() => state.publish_heartbeat("maintenance", None),
            _ = shutdown.wait_for_drain() => break,
        }
    }
}

/// Rewrites the relay status document at start and every
/// [`nostream_admin::utils::status::STATUS_INTERVAL`] until the drain (R6).
///
/// The document is the relay process's own facts — uptime, the live connection total, the worker
/// rows and the key the relay signs with — published for the MCP door, which runs in another
/// process. A failed assembly
/// or write is one warning carrying the path and the error; the loop continues, and a full
/// disk does not end the daemon.
pub async fn publish_status(
    state: Arc<AdminState>,
    connections: Arc<nostream_relay::connection_cap::ConnectionCap>,
    relay_pubkey: Option<nostream_core::Pubkey>,
    shutdown: ShutdownState,
) {
    let path = nostream_admin::utils::status::path(state.paths());
    let mut interval = tokio::time::interval(nostream_admin::utils::status::STATUS_INTERVAL);
    // `interval`'s first tick is immediate; consume it, as `publish_heartbeats` does, so the
    // loop's own write is the start's single write and the next is one cadence later.
    interval.tick().await;

    loop {
        let active = u64::try_from(connections.live_total()).unwrap_or(u64::MAX);

        match nostream_admin::utils::status::collect(&state, relay_pubkey, active) {
            Ok(document) => {
                if let Err(error) = nostream_admin::utils::status::write(&path, &document) {
                    tracing::warn!(
                        path = %path.display(),
                        %error,
                        "the relay status document was not written"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "the relay status document was not assembled"
                );
            }
        }

        tokio::select! {
            _ = interval.tick() => {}
            _ = shutdown.wait_for_drain() => break,
        }
    }
}

/// `SECRET` as a value: the crate reads no environment for it (R3, Assumption 9).
pub fn secret_from_env() -> Option<Vec<u8>> {
    match std::env::var("SECRET") {
        Ok(secret) if !secret.is_empty() && secret != "changeme" => Some(secret.into_bytes()),
        _ => None,
    }
}

/// `METRICS_ENABLED`: the scrape endpoint's switch, off unless it is exactly `true` or `1`.
pub const METRICS_ENABLED: &str = "METRICS_ENABLED";

/// `METRICS_TOKEN`: the bearer token the scrape endpoint accepts.
pub const METRICS_TOKEN: &str = "METRICS_TOKEN";

/// Parses `METRICS_ENABLED`: `true` only for exactly `true` or `1`, case-sensitively.
///
/// A pure function, because the value is read once at the daemon's edge and a case cannot set
/// the variable in-process (`std::env::set_var` is unavailable under this workspace's
/// `unsafe_code = "deny"`). `TRUE`, `True`, `yes`, `on` and `1 ` are typos in a deployment
/// file, and refusing them keeps one rule rather than a case-folding table (ADR 0021, decision
/// 2).
pub fn metrics_switch(value: Option<&str>) -> bool {
    matches!(value, Some("true") | Some("1"))
}

/// The scrape endpoint's state, or `None` when the switch is off.
///
/// An enabled endpoint without a token is `Some` with `token: None`, which answers `401` to
/// everything rather than falling back to `404` — a `404` would tell an operator the path is
/// wrong (ADR 0021, decision 2).
pub fn prometheus_metrics(
    enabled: bool,
    token: Option<&str>,
    counters: Arc<RelayMetrics>,
    connections: Arc<ConnectionCap>,
) -> Option<Arc<PrometheusMetrics>> {
    if !enabled {
        return None;
    }

    Some(Arc::new(PrometheusMetrics {
        token: token
            .filter(|token| !token.is_empty())
            .map(|token| token.as_bytes().to_vec()),
        counters,
        connections,
    }))
}

/// The environment's switch and token, read once, resolved into the endpoint's state.
pub fn prometheus_metrics_from_env(
    counters: Arc<RelayMetrics>,
    connections: Arc<ConnectionCap>,
) -> Option<Arc<PrometheusMetrics>> {
    let enabled = metrics_switch(std::env::var(METRICS_ENABLED).ok().as_deref());
    let token = std::env::var(METRICS_TOKEN).ok();

    prometheus_metrics(enabled, token.as_deref(), counters, connections)
}

/// `ADMIN_PASSWORD` when it is non-empty (Value 10).
pub fn password_override() -> Option<String> {
    std::env::var("ADMIN_PASSWORD")
        .ok()
        .filter(|password| !password.is_empty())
}

/// `GRAFANA_URL` and `GRAFANA_DASHBOARD_UID` with the capture's defaults (Value 44).
pub fn grafana_from_env() -> GrafanaSettings {
    nostream_admin::utils::grafana::settings(
        std::env::var("GRAFANA_URL").ok().as_deref(),
        std::env::var("GRAFANA_DASHBOARD_UID").ok().as_deref(),
    )
}

/// `ADMIN_METRICS_SSE_INTERVAL_MS` with the capture's floor (Value 27).
pub fn metrics_interval_from_env() -> Duration {
    nostream_admin::utils::metrics::resolve_interval(
        std::env::var("ADMIN_METRICS_SSE_INTERVAL_MS")
            .ok()
            .as_deref(),
    )
}

/// `WORKER_TYPE`, defaulting to the capture's `primary`.
pub fn worker_type() -> String {
    std::env::var("WORKER_TYPE").unwrap_or_else(|_| "primary".to_owned())
}

/// `WORKER_INDEX`, when set.
pub fn worker_index() -> Option<String> {
    std::env::var("WORKER_INDEX")
        .ok()
        .filter(|index| !index.is_empty())
}

/// `WORKER_COUNT`, when the operator set it (Value 40).
pub fn worker_count_override() -> Option<u32> {
    std::env::var("WORKER_COUNT")
        .ok()
        .and_then(|count| count.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `METRICS_ENABLED` accepts exactly `true` and `1`, case-sensitively (R7, AC14a).
    #[test]
    fn metrics_switch_accepts_only_true_and_one() {
        assert!(metrics_switch(Some("true")));
        assert!(metrics_switch(Some("1")));

        for value in [
            None,
            Some(""),
            Some("false"),
            Some("TRUE"),
            Some("True"),
            Some("yes"),
            Some("0"),
            Some(" true"),
            Some("1 "),
        ] {
            assert!(
                !metrics_switch(value),
                "{value:?} must not enable the endpoint"
            );
        }
    }

    /// `hasExplicitNostrJsonAcceptHeader`: an explicit media type with a positive quality.
    #[test]
    fn the_nip11_accept_probe_matches_the_capture() {
        let accept = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT, HeaderValue::from_static(value));
            headers
        };

        assert!(has_nostr_json_accept(&accept("application/nostr+json")));
        assert!(has_nostr_json_accept(&accept(
            "text/html, application/nostr+json;q=0.8"
        )));
        assert!(has_nostr_json_accept(&accept(
            "application/nostr+json; q=1"
        )));
        assert!(!has_nostr_json_accept(&accept(
            "application/nostr+json;q=0"
        )));
        assert!(!has_nostr_json_accept(&accept("text/html")));
        assert!(!has_nostr_json_accept(&accept(
            "application/nostr+json;q=nope"
        )));
        assert!(!has_nostr_json_accept(&HeaderMap::new()));

        // Repeated `Accept` headers are combined, as the capture's helper does.
        let mut repeated = HeaderMap::new();
        repeated.append(header::ACCEPT, HeaderValue::from_static("text/html"));
        repeated.append(
            header::ACCEPT,
            HeaderValue::from_static("application/nostr+json"),
        );
        assert!(has_nostr_json_accept(&repeated));
    }

    /// #1330: the check names the page when it is missing, then the assets directory, and passes
    /// a root that holds both.
    #[test]
    #[allow(clippy::expect_used)]
    fn the_console_check_names_the_first_missing_path() {
        let root = tempfile::tempdir().expect("a console root");
        let console = root.path().join("admin");
        let page = console.join("dashboard.html");
        let assets = console.join("assets");

        let refused = check_console_root(root.path()).expect_err("a root with no console");
        assert!(
            matches!(&refused, DaemonError::ConsoleMissing { path } if *path == page),
            "{refused}"
        );
        assert!(refused.to_string().contains("dashboard.html"), "{refused}");

        std::fs::create_dir_all(&console).expect("the console directory");
        std::fs::write(&page, "<!DOCTYPE html>").expect("the page");
        let refused = check_console_root(root.path()).expect_err("a root with no assets");
        assert!(
            matches!(&refused, DaemonError::ConsoleMissing { path } if *path == assets),
            "{refused}"
        );

        std::fs::create_dir_all(&assets).expect("the assets directory");
        assert!(check_console_root(root.path()).is_ok());
    }
}
