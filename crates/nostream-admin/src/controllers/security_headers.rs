//! The security header set every admin response carries. Mirrors
//! `src/utils/security-headers.ts`, where the capture mounts Helmet's defaults above every
//! Express response.
//!
//! **The CSP stays with `content_security`.** v3 disables Helmet's own
//! `contentSecurityPolicy` for the reason recorded at `src/utils/security-headers.ts:5-14`: a
//! second policy intersects with the nonce-bearing one and blocks the console's inline
//! scripts. This layer therefore never writes a `Content-Security-Policy`.
//!
//! The layer is applied in [`routes::mount`](crate::routes::mount) after `content_security`, so
//! it is the outermost layer and the `admin.enabled != true` 404 carries the set too. The
//! scrape route is built and merged after the admin router's layers, and the WebSocket upgrade
//! is answered by `nostream-relay` before HTTP dispatch, so neither carries these headers.

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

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

/// Stamps the eleven header names on every response the router produces.
pub async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    for (name, value) in SECURITY_HEADERS {
        response.headers_mut().insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    response
}
