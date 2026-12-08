//! `GET <prefix>/metrics`: the scrape endpoint's path, credential arms and body (AC8–AC13).
//!
//! Every case drives the real router over a hand-written HTTP/1.1 request, the same harness the
//! console's own targets use, and compares the served body with R5's zero-state block.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{Fixture, Response, TestServer};
use nostream_admin::PrometheusMetrics;
use nostream_relay::connection_cap::ConnectionCap;
use nostream_relay::metrics::RelayMetrics;

/// The token AC8's fixture configures.
const TOKEN: &str = "sekrit";

/// R5's zero-state body, byte for byte.
const ZERO_STATE: &str = r#"# HELP nostream_connections_active Current number of active WebSocket connections
# TYPE nostream_connections_active gauge
nostream_connections_active 0

# HELP nostream_connections_total Total WebSocket connections since process start
# TYPE nostream_connections_total counter
nostream_connections_total 0

# HELP nostream_events_received_total Events received from clients
# TYPE nostream_events_received_total counter

# HELP nostream_events_accepted_total Events accepted by the event handler
# TYPE nostream_events_accepted_total counter
nostream_events_accepted_total 0

# HELP nostream_events_rejected_total Events rejected before storage
# TYPE nostream_events_rejected_total counter

# HELP nostream_subscriptions_active Current active REQ subscriptions
# TYPE nostream_subscriptions_active gauge
nostream_subscriptions_active 0

# HELP nostream_eose_duration_seconds Time from REQ received to EOSE admitted
# TYPE nostream_eose_duration_seconds histogram
nostream_eose_duration_seconds_bucket{le="0.01"} 0
nostream_eose_duration_seconds_bucket{le="0.05"} 0
nostream_eose_duration_seconds_bucket{le="0.1"} 0
nostream_eose_duration_seconds_bucket{le="0.5"} 0
nostream_eose_duration_seconds_bucket{le="1"} 0
nostream_eose_duration_seconds_bucket{le="5"} 0
nostream_eose_duration_seconds_bucket{le="+Inf"} 0
nostream_eose_duration_seconds_sum 0.000
nostream_eose_duration_seconds_count 0
"#;

/// The endpoint's state over `counters`, with `token` as the configured credential.
fn endpoint(token: Option<&str>, counters: Arc<RelayMetrics>) -> Arc<PrometheusMetrics> {
    Arc::new(PrometheusMetrics {
        token: token.map(|token| token.as_bytes().to_vec()),
        counters,
        connections: Arc::new(ConnectionCap::new(usize::MAX)),
    })
}

/// A server whose endpoint is enabled with [`TOKEN`], and the counters it renders.
async fn enabled() -> (TestServer, Arc<RelayMetrics>) {
    let counters = Arc::new(RelayMetrics::default());
    let server = TestServer::start_with(Fixture {
        metrics: Some(endpoint(Some(TOKEN), Arc::clone(&counters))),
        ..Fixture::default()
    })
    .await;

    (server, counters)
}

/// `GET path` carrying `Authorization: Bearer <token>`.
async fn scrape(server: &TestServer, path: &str, token: &str) -> Response {
    let authorization = format!("Bearer {token}");

    server
        .request(
            "GET",
            path,
            &[("authorization", authorization.as_str())],
            None,
        )
        .await
}

/// One whole line of the body.
fn assert_line(body: &str, line: &str) {
    assert!(
        body.lines().any(|candidate| candidate == line),
        "the body has no line `{line}`:\n{body}"
    );
}

#[tokio::test]
async fn the_bearer_token_serves_the_exposition() {
    let (server, _counters) = enabled().await;

    let response = scrape(&server, "/metrics", TOKEN).await;

    assert_eq!(response.status, 200);
    assert_eq!(
        response.content_type(),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    assert_eq!(response.text(), ZERO_STATE);
}

#[tokio::test]
async fn the_exposition_reports_the_counters_the_state_holds() {
    let (server, counters) = enabled().await;

    counters.event_received(1);
    counters.event_received(1);
    counters.event_received(7);
    counters.event_accepted();
    counters.event_rejected("invalid: event id does not match");
    counters.observe_eose_millis(30);
    counters.connection_accepted();
    counters.subscription_added();
    counters.subscription_added();

    let response = scrape(&server, "/metrics", TOKEN).await;
    assert_eq!(response.status, 200);

    let body = response.text();

    for line in [
        "nostream_connections_active 0",
        "nostream_connections_total 1",
        "nostream_events_received_total{kind=\"1\"} 2",
        "nostream_events_received_total{kind=\"7\"} 1",
        "nostream_events_accepted_total 1",
        "nostream_events_rejected_total{reason=\"invalid\"} 1",
        "nostream_subscriptions_active 2",
        "nostream_eose_duration_seconds_bucket{le=\"0.01\"} 0",
        "nostream_eose_duration_seconds_bucket{le=\"0.05\"} 1",
        "nostream_eose_duration_seconds_bucket{le=\"0.1\"} 1",
        "nostream_eose_duration_seconds_bucket{le=\"0.5\"} 1",
        "nostream_eose_duration_seconds_bucket{le=\"1\"} 1",
        "nostream_eose_duration_seconds_bucket{le=\"5\"} 1",
        "nostream_eose_duration_seconds_bucket{le=\"+Inf\"} 1",
        "nostream_eose_duration_seconds_sum 0.030",
        "nostream_eose_duration_seconds_count 1",
    ] {
        assert_line(&body, line);
    }

    assert!(
        !body.contains("nostream_events_rejected_total{reason=\"blocked\""),
        "a reason nobody hit prints no series:\n{body}"
    );
    assert!(
        !body.contains("kind=\"other\""),
        "no kind overflowed the cap:\n{body}"
    );
}

#[tokio::test]
async fn the_disabled_endpoint_answers_not_found() {
    let server = TestServer::start_with(Fixture::default()).await;

    for headers in [&[][..], &[("authorization", "Bearer sekrit")][..]] {
        let response = server.request("GET", "/metrics", headers, None).await;

        assert_eq!(response.status, 404, "{headers:?}");
        assert!(
            response.content_type().starts_with("text/plain"),
            "{}",
            response.content_type()
        );
        assert_eq!(response.text(), "Not Found");
    }
}

#[tokio::test]
async fn a_missing_token_answers_unauthorized() {
    let (server, _counters) = enabled().await;

    let response = server.get("/metrics").await;

    assert_unauthorized(&response);
}

#[tokio::test]
async fn a_wrong_token_answers_unauthorized() {
    let (server, _counters) = enabled().await;

    let response = scrape(&server, "/metrics", "not-the-token").await;

    assert_unauthorized(&response);
}

#[tokio::test]
async fn a_non_bearer_header_answers_unauthorized() {
    let (server, _counters) = enabled().await;

    for authorization in ["bearer sekrit", "Basic sekrit", "sekrit"] {
        let response = server
            .request("GET", "/metrics", &[("authorization", authorization)], None)
            .await;

        assert_unauthorized(&response);
    }
}

#[tokio::test]
async fn an_enabled_endpoint_with_no_configured_token_answers_unauthorized() {
    let counters = Arc::new(RelayMetrics::default());
    let server = TestServer::start_with(Fixture {
        metrics: Some(endpoint(None, counters)),
        ..Fixture::default()
    })
    .await;

    let response = scrape(&server, "/metrics", TOKEN).await;

    assert_unauthorized(&response);
}

fn assert_unauthorized(response: &Response) {
    assert_eq!(response.status, 401);
    assert_eq!(response.content_type(), "application/json");
    assert_eq!(response.text(), "{\"error\":\"Unauthorized\"}");
}

#[tokio::test]
async fn the_enabled_endpoint_is_outside_the_admin_gate() {
    let counters = Arc::new(RelayMetrics::default());
    let server = TestServer::start_with(
        Fixture {
            metrics: Some(endpoint(Some(TOKEN), counters)),
            ..Fixture::default()
        }
        .with("admin.enabled", serde_json::json!(false)),
    )
    .await;

    let response = scrape(&server, "/metrics", TOKEN).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.text(), ZERO_STATE);
    assert!(
        response.header("content-security-policy").is_none(),
        "the scrape endpoint is outside the CSP layer"
    );

    for path in ["/admin/session", "/admin/metrics"] {
        let response = scrape(&server, path, TOKEN).await;

        assert_eq!(response.status, 404, "{path}");
        assert!(response.content_type().starts_with("text/plain"), "{path}");
        assert_eq!(response.text(), "Not Found", "{path}");
    }
}

#[tokio::test]
async fn the_metrics_token_authenticates_no_admin_route() {
    let (server, _counters) = enabled().await;

    for path in ["/admin/session", "/admin/metrics"] {
        let response = scrape(&server, path, TOKEN).await;

        assert_unauthorized(&response);
    }

    assert_eq!(scrape(&server, "/metrics", TOKEN).await.status, 200);
}

#[tokio::test]
async fn a_path_prefix_moves_the_endpoint() {
    let counters = Arc::new(RelayMetrics::default());
    let server = TestServer::start_with(
        Fixture {
            metrics: Some(endpoint(Some(TOKEN), counters)),
            ..Fixture::default()
        }
        .with(
            "info.relay_url",
            serde_json::json!("wss://relay.example/foo"),
        ),
    )
    .await;

    let response = scrape(&server, "/foo/metrics", TOKEN).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.text(), ZERO_STATE);

    let response = scrape(&server, "/metrics", TOKEN).await;
    assert_eq!(response.status, 404, "the unprefixed path is not mounted");
    assert_eq!(response.text(), "Not Found");
}
