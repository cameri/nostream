//! The security header set on every admin-router response, and the two deliberate exclusions.
//!
//! **Deliberately excluded: `GET /metrics`.** The scrape router is built and merged after the
//! admin router's layers, so no admin layer — this one included — reaches it (ADR 0021,
//! decision 1): a metrics scraper is not a browser, and a path exception inside an otherwise
//! unconditional layer would be worse than the exclusion. The exclusion is proven by
//! `the_scrape_endpoint_stays_outside_the_header_layer`.
//!
//! **Deliberately excluded: the WebSocket 101.** The upgrade is answered by `nostream-relay`
//! before HTTP dispatch, carries no document and no browser security semantics, and setting a
//! header there would mean `accept_hdr_async_with_config`, a transport change outside this
//! job. The exclusion is proven by `the_daemon_serves_the_admin_page_and_the_wire_on_one_port`
//! in `crates/nostreamd/tests/admin_http.rs`.
//!
//! The eleven name/value pairs below are written as literals on purpose: importing them from
//! `controllers::security_headers` would let a wrong value in the layer satisfy its own test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{Fixture, Response, TestServer};
use nostream_admin::PrometheusMetrics;
use nostream_relay::connection_cap::ConnectionCap;
use nostream_relay::metrics::RelayMetrics;
use tokio::io::AsyncWriteExt;

/// Helmet 8.3.0's defaults, as v3 sends them (`src/utils/security-headers.ts:15`).
const SECURITY_HEADERS: [(&str, &str); 11] = [
    (
        "strict-transport-security",
        "max-age=31536000; includeSubDomains",
    ),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "SAMEORIGIN"),
    ("referrer-policy", "no-referrer"),
    ("x-dns-prefetch-control", "off"),
    ("x-download-options", "noopen"),
    ("x-permitted-cross-domain-policies", "none"),
    ("x-xss-protection", "0"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
    ("origin-agent-cluster", "?1"),
];

/// The scrape endpoint's token, as the scrape target configures it.
const TOKEN: &str = "sekrit";

fn assert_every_security_header(response: &Response) {
    for (name, value) in SECURITY_HEADERS {
        assert_eq!(
            response.header(name),
            Some(value),
            "{name} on a {} response",
            response.status
        );
    }
}

fn assert_no_security_header(response: &Response) {
    for (name, _value) in SECURITY_HEADERS {
        assert_eq!(
            response.header(name),
            None,
            "{name} stays unset on a {} response",
            response.status
        );
    }
}

#[tokio::test]
async fn the_console_page_carries_every_security_header() {
    let server = TestServer::start().await;

    let response = server.get("/admin/").await;

    assert_eq!(response.status, 200);
    assert_eq!(response.content_type(), "text/html; charset=utf8");
    assert_every_security_header(&response);
}

#[tokio::test]
async fn the_static_assets_carry_every_security_header() {
    let server = TestServer::start().await;

    for (path, content_type) in [
        (
            "/admin/assets/dashboard.js",
            "text/javascript; charset=utf-8",
        ),
        ("/admin/assets/dashboard.css", "text/css; charset=utf-8"),
    ] {
        let response = server.get(path).await;

        assert_eq!(response.status, 200, "{path}");
        assert_eq!(response.content_type(), content_type, "{path}");
        assert_every_security_header(&response);
    }
}

#[tokio::test]
async fn the_json_routes_carry_every_security_header() {
    let server = TestServer::start().await;

    let unauthorized = server.get("/admin/session").await;
    assert_eq!(unauthorized.status, 401);
    assert_eq!(unauthorized.content_type(), "application/json");
    assert_eq!(unauthorized.text(), "{\"error\":\"Unauthorized\"}");
    assert_every_security_header(&unauthorized);

    let cookie = server.login().await;
    let settings = server.get_with("/admin/settings", &cookie).await;
    assert_eq!(settings.status, 200);
    assert_eq!(settings.content_type(), "application/json");
    assert_every_security_header(&settings);
}

#[tokio::test]
async fn the_metrics_stream_carries_every_security_header() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let response = server.get_with("/admin/metrics", &cookie).await;

    assert_eq!(response.status, 200);
    assert_eq!(response.content_type(), "text/event-stream; charset=utf-8");
    assert_every_security_header(&response);
}

#[tokio::test]
async fn the_admin_fallback_carries_every_security_header() {
    let server = TestServer::start().await;

    for path in ["/admin/nope", "/", "/healthz"] {
        let response = server.get(path).await;

        assert_eq!(response.status, 404, "{path}");
        assert_eq!(response.content_type(), "text/plain", "{path}");
        assert_eq!(response.text(), "Not Found", "{path}");
        assert_every_security_header(&response);
    }
}

#[tokio::test]
async fn the_disabled_surface_carries_every_security_header() {
    let server =
        TestServer::start_with(Fixture::default().with("admin.enabled", serde_json::json!(false)))
            .await;

    let response = server.get("/admin/").await;

    assert_eq!(response.status, 404);
    assert_eq!(response.content_type(), "text/plain");
    assert_eq!(response.text(), "Not Found");
    assert_every_security_header(&response);
}

#[tokio::test]
async fn the_scrape_endpoint_stays_outside_the_header_layer() {
    let counters = Arc::new(RelayMetrics::default());
    let server = TestServer::start_with(Fixture {
        metrics: Some(Arc::new(PrometheusMetrics {
            token: Some(TOKEN.as_bytes().to_vec()),
            counters,
            connections: Arc::new(ConnectionCap::new(usize::MAX)),
        })),
        ..Fixture::default()
    })
    .await;

    let response = server
        .request(
            "GET",
            "/metrics",
            &[("authorization", "Bearer sekrit")],
            None,
        )
        .await;

    assert_eq!(response.status, 200);
    assert_eq!(
        response.content_type(),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    assert_no_security_header(&response);
    assert_eq!(
        response.header("content-security-policy"),
        None,
        "the scrape endpoint is outside the CSP layer too"
    );
}

#[tokio::test]
async fn the_page_carries_exactly_one_content_security_policy() {
    let server = TestServer::start().await;

    let response = server.get("/admin/").await;

    let policies: Vec<&str> = response
        .headers
        .iter()
        .filter(|(name, _value)| name.eq_ignore_ascii_case("content-security-policy"))
        .map(|(_name, value)| value.as_str())
        .collect();
    assert_eq!(policies.len(), 1, "one CSP header: {policies:?}");
    assert!(
        policies[0].contains("'nonce-"),
        "the CSP carries a nonce: {}",
        policies[0]
    );
}

#[tokio::test]
async fn the_layer_can_be_mounted_on_another_router() {
    let router = axum::Router::new()
        .route("/", axum::routing::get(|| async { "ok" }))
        .layer(axum::middleware::from_fn(nostream_admin::security_headers));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _handle = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(
            format!("GET / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
    stream.flush().await.unwrap();
    let response = common::read_response(&mut stream).await;

    assert_eq!(response.status, 200);
    assert_eq!(response.text(), "ok");
    assert_every_security_header(&response);
}

#[tokio::test]
async fn the_hsts_header_is_the_v3_string() {
    let server = TestServer::start().await;

    let response = server.get("/admin/").await;

    assert_eq!(
        response.header("strict-transport-security"),
        Some("max-age=31536000; includeSubDomains"),
        "exact HSTS, with no preload token"
    );
}

#[tokio::test]
async fn no_embedder_policy_is_added() {
    let server = TestServer::start().await;

    let response = server.get("/admin/").await;

    assert_eq!(
        response.header("cross-origin-embedder-policy"),
        None,
        "COEP would block the console's Grafana iframes"
    );
}
