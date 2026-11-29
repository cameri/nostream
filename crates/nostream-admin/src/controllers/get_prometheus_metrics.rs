//! `GET <prefix>/metrics`: the relay's counters as Prometheus text format 0.0.4.
//!
//! Not the console's SSE stream (`get_metrics.rs`, at `<prefix>/admin/metrics`): this handler
//! serves a scraper, is mounted outside the admin gate and reads no session cookie (ADR 0021,
//! decisions 1 and 2). Its one credential is the configured bearer token, compared in constant
//! time; the arms are decided in this order — no configured token, no `Authorization` header,
//! no `Bearer ` prefix, a mismatch — and every one of them answers the same `401`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::controllers::with_admin_controller_request_handler::error_message;
use crate::state::PrometheusMetrics;

/// The scheme the token rides in, exactly: the `Authorization` header's bytes after this
/// prefix are the presented token (ADR 0021, decision 2).
pub const BEARER_PREFIX: &str = "Bearer ";

/// The Prometheus text format's own version string, which is what a scraper's parser reads.
const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Serves the exposition, or the tree's `401 {"error":"Unauthorized"}`.
pub async fn handle(State(metrics): State<Arc<PrometheusMetrics>>, headers: HeaderMap) -> Response {
    let Some(token) = metrics.token.as_deref() else {
        return unauthorized();
    };

    let Some(presented) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix(BEARER_PREFIX))
    else {
        return unauthorized();
    };

    if !tokens_match(presented.as_bytes(), token) {
        return unauthorized();
    }

    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, CONTENT_TYPE)],
        nostream_relay::metrics::render(&metrics.counters, metrics.connections.live_total()),
    )
        .into_response()
}

/// The tree's unauthorized answer, byte for byte (`admin_auth_middleware.rs:62`).
fn unauthorized() -> Response {
    error_message(StatusCode::UNAUTHORIZED, "Unauthorized")
}

/// Whether `presented` is `configured`, in time that does not depend on where the first
/// difference is: one XOR-accumulated loop over the bytes.
///
/// A length mismatch answers `false` early. That leaks the configured token's length to a
/// caller who can time the response, and nothing else: the bytes are never compared, so no
/// prefix of a guess can be distinguished from another.
fn tokens_match(presented: &[u8], configured: &[u8]) -> bool {
    if presented.len() != configured.len() {
        return false;
    }

    let mut difference = 0u8;

    for (left, right) in presented.iter().zip(configured) {
        difference |= left ^ right;
    }

    difference == 0
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn an_equal_token_matches() {
        assert!(tokens_match(b"sekrit", b"sekrit"));
    }

    #[test]
    fn a_different_token_does_not_match() {
        assert!(!tokens_match(b"sekret", b"sekrit"));
        assert!(!tokens_match(b"xekrit", b"sekrit"));
    }

    #[test]
    fn a_length_mismatch_does_not_match() {
        assert!(!tokens_match(b"sekri", b"sekrit"));
        assert!(!tokens_match(b"sekritt", b"sekrit"));
        assert!(!tokens_match(b"", b"sekrit"));
    }
}
