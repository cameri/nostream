//! The one outbound HTTP seam. Mirrors the `axios` instances the capture's payment
//! processors, notification channels and NIP-05 verifier create.
//!
//! Only a 2xx status is a success (`validateStatus: 200 <= s < 300`,
//! `src/services/notification-channels.ts:45,64,90,115`), and a failure carries the status
//! that arrived so a caller can apply the invoice walk's 404 rule. Tests drive this trait
//! with a recording double; [`ReqwestClient`] is the process's transport.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use nostream_core::error::FetchError;
use nostream_core::nip05::{FetchOutcome, Nip05Fetch};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use thiserror::Error;

use crate::error::ServicesError;
use crate::nip05_egress;

/// What one request answered: the status and the body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// One outbound request future, in the style of the relay's seam traits.
pub type HttpFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpResponse, ServicesError>> + Send + 'a>>;

/// The HTTP operations the services need: a GET and a POST with headers.
pub trait HttpClient: Send + Sync {
    /// GETs `url` with `headers` within `timeout`, failing on a non-2xx status.
    fn get<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
        timeout: Duration,
    ) -> HttpFuture<'a>;

    /// POSTs `body` to `url` with `headers` within `timeout`, failing on a non-2xx status.
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
        body: &'a str,
        timeout: Duration,
    ) -> HttpFuture<'a>;
}

/// The process's transport (`axios` in the capture).
///
/// One client serves the payment processors and the notification channels, whose URLs are the
/// operator's to choose, including a self-hosted processor on a private address. The NIP-05
/// fetch has two paths: the direct one builds a per-request client over [`GuardedResolver`];
/// with `nip05.proxy: pin`, [`nip05_egress`] opens a pinned CONNECT tunnel over the undecorated
/// resolver and applies the any-private rule itself (ADR 0023, D2).
#[derive(Clone)]
pub struct ReqwestClient {
    client: reqwest::Client,
    /// The direct NIP-05 path's resolver: vetted addresses only.
    nip05_guarded_resolver: Arc<GuardedResolver>,
    /// The tunnel's resolver, undecorated: [`nip05_egress`] applies the v3 "refuse when any
    /// address is private" rule itself (ADR 0023, D2).
    nip05_tunnel_resolver: Arc<dyn Resolve>,
    /// `Some` when `nip05.proxy: pin` and a proxy URL was resolved at composition.
    nip05_egress: Option<nip05_egress::Egress>,
}

impl std::fmt::Debug for ReqwestClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReqwestClient")
            .finish_non_exhaustive()
    }
}

/// The capture's `maxRedirects: 1` on the processors' axios instances
/// (`src/factories/payments-processors/*.ts`). This one client serves every caller, so the
/// notification channels follow at most one redirect, where their bare `axios.post` follows
/// up to five (`src/services/notification-channels.ts:42`).
const MAX_REDIRECTS: usize = 1;

impl ReqwestClient {
    /// A client with the default TLS configuration that follows at most one redirect.
    pub fn new() -> Result<Self, ServicesError> {
        Self::with_nip05_resolver(Arc::new(SystemResolver))
    }

    /// A client whose NIP-05 fetch resolves names through `resolver`, guarded by
    /// [`GuardedResolver`], and connects directly.
    pub fn with_nip05_resolver(resolver: Arc<dyn Resolve>) -> Result<Self, ServicesError> {
        Self::with_nip05_proxy(resolver, None)
    }

    /// A client whose NIP-05 fetch resolves names through `resolver` and, when `proxy` is set,
    /// reaches them through that proxy with the address it checks.
    pub fn with_nip05_proxy(
        resolver: Arc<dyn Resolve>,
        proxy: Option<String>,
    ) -> Result<Self, ServicesError> {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        Self::with_nip05_proxy_config(
            resolver,
            proxy,
            Duration::from_millis(nip05_egress::SETUP_TIMEOUT_MS),
            roots,
        )
    }

    fn with_nip05_proxy_config(
        resolver: Arc<dyn Resolve>,
        proxy: Option<String>,
        setup_timeout: Duration,
        roots: rustls::RootCertStore,
    ) -> Result<Self, ServicesError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS))
            .build()
            .map_err(|error| ServicesError::Configuration(format!("http client: {error}")))?;
        let nip05_egress = match proxy {
            Some(proxy_url) => Some(nip05_egress::Egress {
                proxy_url,
                tls: nip05_egress::client_config(roots)?,
                setup_timeout,
            }),
            None => None,
        };

        Ok(Self {
            client,
            nip05_guarded_resolver: Arc::new(GuardedResolver::new(Arc::clone(&resolver))),
            nip05_tunnel_resolver: resolver,
            nip05_egress,
        })
    }

    /// The test seam: the same construction with a short setup deadline and the test's roots.
    #[cfg(test)]
    pub(crate) fn with_nip05_proxy_test(
        resolver: Arc<dyn Resolve>,
        proxy: Option<String>,
        setup_timeout: Duration,
        roots: rustls::RootCertStore,
    ) -> Result<Self, ServicesError> {
        Self::with_nip05_proxy_config(resolver, proxy, setup_timeout, roots)
    }
}

/// `getaddrinfo`, the resolver a client gets when nothing else is installed.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemResolver;

impl Resolve for SystemResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();

        Box::pin(async move {
            // Port 0: reqwest replaces it with the scheme's default, and a URL's explicit port
            // overrides it.
            let addresses = tokio::net::lookup_host((host.clone(), 0))
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;

            Ok(Box::new(addresses) as Addrs)
        })
    }
}

/// A resolver that drops every address [`is_public_address`] refuses, failing the resolution
/// when nothing public is left.
///
/// Filtering here rather than after the connection keeps the TLS name and the `Host` header on
/// the original host, and the address set reqwest connects to is the one that was vetted, so a
/// second lookup cannot swap in a private address.
pub struct GuardedResolver {
    inner: Arc<dyn Resolve>,
}

impl GuardedResolver {
    /// Wraps `inner`.
    pub fn new(inner: Arc<dyn Resolve>) -> Self {
        Self { inner }
    }
}

impl std::fmt::Debug for GuardedResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GuardedResolver")
            .finish_non_exhaustive()
    }
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let inner = Arc::clone(&self.inner);

        Box::pin(async move {
            let host = name.as_str().to_owned();
            let addresses = inner.resolve(name).await?;
            let public: Vec<SocketAddr> = addresses
                .filter(|address| is_public_address(address.ip()))
                .collect();

            if public.is_empty() {
                return Err(format!(
                    "refusing to resolve {host}: every address is private, loopback, \
                     link-local, multicast or unspecified"
                )
                .into());
            }

            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

/// Whether `address` may be dialled: public unicast space only.
///
/// v3 refuses a name when **any** resolved address is private
/// (`origin/main:src/utils/safe-lookup.ts:34-47`, `:55-67`, read at `943fd7a2`). The direct
/// path here drops private addresses and refuses only when none is left, so a stored NIP-05
/// domain must not reach the host's own network; the tunnel applies v3's any-private rule
/// instead (AC11).
///
/// An IPv6 form that carries an IPv4 in its payload (NAT64, 6to4, Teredo, and the deprecated
/// IPv4-compatible and IPv4-translated forms) is judged on that embedded IPv4, never on the
/// prefix itself — see [`embedded_ipv4`]. A network-specific NAT64 prefix inside
/// `64:ff9b::/32` is refused outright instead: its IPv4 sits at a position only the prefix
/// length tells.
pub fn is_public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        // `::ffff:127.0.0.1` is loopback whatever the family says.
        IpAddr::V6(address) => {
            let segments = address.segments();

            // D32: `64:ff9b::/32` outside the well-known `/96` is RFC 6052's
            // network-specific space (RFC 8215's 64:ff9b:1::/48 is the realistic occupant),
            // where the IPv4's position depends on the prefix length, which the address
            // does not carry. No extraction is possible, so the address is refused.
            if segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2..6] != [0, 0, 0, 0] {
                return false;
            }

            match address.to_ipv4_mapped() {
                Some(mapped) => is_public_v4(mapped),
                None => match embedded_ipv4(address) {
                    Some(embedded) => is_public_v4(embedded),
                    None => {
                        !(address.is_loopback()
                            || address.is_unspecified()
                            || address.is_multicast()
                            // fc00::/7 unique local.
                            || (segments[0] & 0xfe00) == 0xfc00
                            // fe80::/10 link-local.
                            || (segments[0] & 0xffc0) == 0xfe80
                            // fec0::/10 deprecated site-local.
                            || (segments[0] & 0xffc0) == 0xfec0)
                    }
                },
            }
        }
    }
}

/// The IPv4 an IPv6 embedding form carries, or `None` when the address is not one.
///
/// A NIP-05 domain is author-controlled, so these forms must reach the same v4 refusal list
/// a plain IPv4 does; the rule is the embedded address's, never the prefix's —
/// `64:ff9b::808:808` stays public while `64:ff9b::a9fe:a9fe` does not. `to_ipv4_mapped`
/// covers only `::ffff:0:0/96`, so each form is extracted by hand:
///
/// - NAT64 `64:ff9b::/96` (RFC 6052): the payload is the low 32 bits.
/// - 6to4 `2002::/16` (RFC 3056): the payload is bits 16–47; bits 48–63 are the SLA ID, not
///   the address.
/// - Teredo `2001::/32` (RFC 4380): the client's IPv4 is the low 32 bits, inverted.
/// - IPv4-compatible `::/96` (RFC 4291 §2.5.5.1, deprecated): the low 32 bits. This also
///   matches `::` and `::1`, which extract `0.0.0.0` and `0.0.0.1` and so stay refused.
/// - IPv4-translated `::ffff:0:0:0/96` (RFC 2765): the low 32 bits; its `ffff` sits at
///   segment 4, so `to_ipv4_mapped` declines it.
///
/// A network-specific NAT64 prefix inside `64:ff9b::/32` is never extracted:
/// [`is_public_address`] refuses it before reaching here.
fn embedded_ipv4(address: Ipv6Addr) -> Option<Ipv4Addr> {
    let segments = address.segments();
    let octets = address.octets();

    match (segments[0], segments[1]) {
        // 64:ff9b::/96 well-known NAT64: the first 96 bits are the prefix itself, so
        // segments 2–5 must be zero for the low 32 bits to be the payload.
        (0x0064, 0xff9b) if segments[2..6] == [0, 0, 0, 0] => Some(Ipv4Addr::new(
            octets[12], octets[13], octets[14], octets[15],
        )),
        // 2002::/16 6to4: the embedded v4 is bits 16–47; the two bytes after it are the
        // RFC 3056 SLA ID and are ignored.
        (0x2002, _) => Some(Ipv4Addr::new(octets[2], octets[3], octets[4], octets[5])),
        // 2001::/32 Teredo: the client's v4 is the low 32 bits inverted.
        (0x2001, 0x0000) => Some(Ipv4Addr::new(
            !octets[12],
            !octets[13],
            !octets[14],
            !octets[15],
        )),
        // ::/96 IPv4-compatible: the low 32 bits are the payload once segments 2–5 are zero.
        (0, 0) if segments[2..6] == [0, 0, 0, 0] => Some(Ipv4Addr::new(
            octets[12], octets[13], octets[14], octets[15],
        )),
        // ::ffff:0:0:0/96 IPv4-translated: segments 2–5 are `[0, 0, 0xffff, 0]`, with the
        // payload still in the low 32 bits.
        (0, 0) if segments[2..6] == [0, 0, 0xffff, 0] => Some(Ipv4Addr::new(
            octets[12], octets[13], octets[14], octets[15],
        )),
        _ => None,
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();

    !(address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_unspecified()
        || address.is_broadcast()
        // 0.0.0.0/8, "this network".
        || first == 0
        // 100.64.0.0/10, carrier-grade NAT.
        || (first == 100 && (64..=127).contains(&second))
        // 192.0.0.0/24 and 198.18.0.0/15, protocol assignments and benchmarking.
        || (first == 192 && second == 0)
        || (first == 198 && (second & 0xfe) == 18))
}

async fn send(
    request: reqwest::RequestBuilder,
    timeout: Duration,
) -> Result<HttpResponse, ServicesError> {
    let response = request
        .timeout(timeout)
        .send()
        .await
        .map_err(|error| ServicesError::Http {
            status: error.status().map(|status| status.as_u16()),
            // The URL is the credential for the Telegram and webhook channels, and this
            // message reaches the daemon log and both notification tables.
            message: error.without_url().to_string(),
        })?;

    let status = response.status().as_u16();
    let bytes = response
        .bytes()
        .await
        .map_err(|error| ServicesError::Http {
            status: Some(status),
            message: error.without_url().to_string(),
        })?;
    let body = String::from_utf8_lossy(&bytes).into_owned();

    if !(200..300).contains(&status) {
        return Err(ServicesError::Http {
            status: Some(status),
            message: format!("HTTP status {status}"),
        });
    }

    Ok(HttpResponse { status, body })
}

impl HttpClient for ReqwestClient {
    fn get<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
        timeout: Duration,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            let mut request = self.client.get(url);

            for (name, value) in headers {
                request = request.header(name, value);
            }

            send(request, timeout).await
        })
    }

    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: &'a [(String, String)],
        body: &'a str,
        timeout: Duration,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            let mut request = self.client.post(url).body(body.to_owned());

            for (name, value) in headers {
                request = request.header(name, value);
            }

            send(request, timeout).await
        })
    }
}

/// A target the NIP-05 fetch may dial: `https` on a host that is not `localhost`, not a
/// private literal, and not an IPv6 literal.
///
/// v3's `isRedirectTargetSafe` (`origin/main:src/utils/nip05.ts:139-163`, read at `943fd7a2`)
/// is the same predicate applied to redirect hops. It is applied to the initial URL here as
/// well; the direct path's host names are then decided by [`GuardedResolver`], and the
/// tunnel's by its own any-private check.
pub(crate) fn is_redirect_target_safe(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }

    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();

    if host == "localhost" || host == "0.0.0.0" || host.ends_with(".localhost") {
        return false;
    }

    // NIP-05 hosts are domain names; any bracketed IPv6 literal is refused.
    if host.starts_with('[') && host.ends_with(']') {
        return false;
    }

    match host.parse::<IpAddr>() {
        Ok(address) => is_public_address(address),
        Err(_) => true,
    }
}

#[derive(Debug)]
pub(crate) enum RedirectDecision {
    /// Not a redirect: the response is the answer, whatever the budget.
    Answer,
    /// A redirect inside the budget: follow it once [`is_redirect_target_safe`] allows.
    Follow,
}

/// Why a redirect hop could not be followed.
#[derive(Debug, Error)]
pub(crate) enum RedirectError {
    /// The redirect budget was exhausted.
    #[error("too many redirects")]
    TooManyRedirects,
}

/// The NIP-05 redirect rule — the statuses followed and the hop budget — in one place, shared
/// by the direct policy and the tunnel (ADR 0023, D5). `previous` is the number of requests
/// already made in this fetch, the initial one included, which is what reqwest's
/// `Attempt::previous()` counts; a fetch that has followed `max_redirects` hops has made
/// `max_redirects + 1` requests, so the next redirect is refused.
pub(crate) fn redirect_decision(
    status: u16,
    previous: usize,
    max_redirects: usize,
) -> Result<RedirectDecision, RedirectError> {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return Ok(RedirectDecision::Answer);
    }

    if previous > max_redirects {
        return Err(RedirectError::TooManyRedirects);
    }

    Ok(RedirectDecision::Follow)
}

/// The typed refusal for a redirect target [`is_redirect_target_safe`] rejects.
pub(crate) fn refused_redirect(target: &reqwest::Url) -> FetchError {
    FetchError::UnsafeRedirect {
        target: target.to_string(),
    }
}

/// The typed error for a response body over the caller's cap.
pub(crate) fn body_over_cap(max_bytes: usize) -> FetchError {
    FetchError::BodyTooLarge { max_bytes }
}

/// v3's `beforeRedirect` over `maxRedirects`: each hop is checked before it is
/// followed, and a refused target aborts the fetch.
fn nip05_redirect_policy(max_redirects: usize) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        match redirect_decision(
            attempt.status().as_u16(),
            attempt.previous().len(),
            max_redirects,
        ) {
            Ok(RedirectDecision::Follow) => {}
            Ok(RedirectDecision::Answer) => return attempt.stop(),
            Err(reason) => return attempt.error(reason),
        }
        if !is_redirect_target_safe(attempt.url()) {
            let refusal = refused_redirect(attempt.url());
            return attempt.error(refusal);
        }

        attempt.follow()
    })
}

impl Nip05Fetch for ReqwestClient {
    fn get<'a>(
        &'a self,
        url: &'a str,
        timeout_ms: u64,
        max_bytes: usize,
        max_redirects: usize,
    ) -> Pin<Box<dyn Future<Output = Result<FetchOutcome, nostream_core::CoreError>> + Send + 'a>>
    {
        Box::pin(async move {
            // The URL comes from a stored identifier, so it is checked before anything is
            // dialled. A host name passes here and is decided by its addresses in
            // `GuardedResolver`; a literal is decided outright.
            let target = reqwest::Url::parse(url).map_err(|source| {
                nostream_core::CoreError::Fetch(FetchError::UrlParse {
                    context: "NIP-05 url",
                    source,
                })
            })?;

            if !is_redirect_target_safe(&target) {
                return Err(nostream_core::CoreError::Fetch(
                    FetchError::UnsafeFetchTarget {
                        target: target.host_str().unwrap_or("<no host>").to_owned(),
                    },
                ));
            }

            // With a proxy configured, every hop is a tunnel opened below reqwest: reqwest's
            // own tunnel would write the host name into the CONNECT line (ADR 0023, D1).
            if let Some(egress) = &self.nip05_egress {
                return nip05_egress::fetch(
                    egress,
                    &self.nip05_tunnel_resolver,
                    url,
                    timeout_ms,
                    max_bytes,
                    max_redirects,
                )
                .await;
            }

            let client = reqwest::Client::builder()
                .redirect(nip05_redirect_policy(max_redirects))
                .timeout(Duration::from_millis(timeout_ms))
                // This client serves only the NIP-05 path; the shared client's processors may
                // legitimately point at a private address.
                .dns_resolver(Arc::clone(&self.nip05_guarded_resolver))
                // The proxy is the operator's choice and is honoured only for `nip05.proxy:
                // pin`; without this reqwest's `auto_sys_proxy` would route every direct
                // verification through `HTTPS_PROXY`.
                .no_proxy()
                .build()
                .map_err(|source| {
                    nostream_core::CoreError::Fetch(FetchError::Transport {
                        source: Box::new(source),
                    })
                })?;

            let mut response = client.get(url).send().await.map_err(|source| {
                nostream_core::CoreError::Fetch(FetchError::TransportChain {
                    source: Box::new(source),
                })
            })?;

            let status = response.status().as_u16();
            let mut body = Vec::new();

            while let Some(chunk) = response.chunk().await.map_err(|source| {
                nostream_core::CoreError::Fetch(FetchError::Transport {
                    source: Box::new(source),
                })
            })? {
                if body.len() + chunk.len() > max_bytes {
                    return Err(nostream_core::CoreError::Fetch(body_over_cap(max_bytes)));
                }

                body.extend_from_slice(&chunk);
            }

            Ok(FetchOutcome { status, body })
        })
    }
}

/// POSTs `body` as JSON with `headers`, which is every processor's request.
pub async fn post_json(
    client: &dyn HttpClient,
    url: &str,
    headers: &[(String, String)],
    body: &serde_json::Value,
    timeout: Duration,
) -> Result<HttpResponse, ServicesError> {
    let body = serde_json::to_string(body)
        .map_err(|error| ServicesError::Configuration(format!("request body: {error}")))?;
    let mut request_headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    request_headers.extend_from_slice(headers);

    client.post(url, &request_headers, &body, timeout).await
}

/// Parses a response body as JSON.
pub fn parse_json(response: &HttpResponse) -> Result<serde_json::Value, ServicesError> {
    serde_json::from_str(&response.body)
        .map_err(|error| ServicesError::Payment(format!("invalid response body: {error}")))
}

/// Joins a configured base URL and a path, tolerating either side's trailing slash.
pub fn join_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::{HashMap, VecDeque};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use nostream_config::settings::{Nip05Mode, Nip05Proxy, Nip05Settings};
    use nostream_core::nip05::{FetchOutcome, Nip05Fetch, VerificationOutcome};
    use reqwest::dns::{Addrs, Name, Resolve, Resolving};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio_rustls::TlsAcceptor;

    use super::{
        GuardedResolver, HttpClient, RedirectDecision, RedirectError, ReqwestClient,
        is_public_address, is_redirect_target_safe, redirect_decision,
    };
    use crate::nip05_egress::{authority, parse_proxy, resolve_proxy, target_port};

    /// A resolver that answers from a table, so no test needs DNS.
    #[derive(Debug, Default)]
    struct FakeResolver {
        answers: HashMap<String, Vec<IpAddr>>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeResolver {
        fn new(answers: &[(&str, &[&str])]) -> Arc<Self> {
            Arc::new(Self {
                answers: answers
                    .iter()
                    .map(|(name, addresses)| {
                        (
                            (*name).to_owned(),
                            addresses
                                .iter()
                                .map(|address| address.parse().expect("an ip address"))
                                .collect(),
                        )
                    })
                    .collect(),
                asked: Mutex::new(Vec::new()),
            })
        }

        fn asked(&self) -> Vec<String> {
            self.asked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }
    }

    impl Resolve for FakeResolver {
        fn resolve(&self, name: Name) -> Resolving {
            let host = name.as_str().to_owned();
            self.asked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(host.clone());
            let answers = self.answers.get(&host).cloned().unwrap_or_default();

            Box::pin(async move {
                let addresses: Vec<SocketAddr> = answers
                    .into_iter()
                    .map(|address| SocketAddr::new(address, 0))
                    .collect();

                Ok(Box::new(addresses.into_iter()) as Addrs)
            })
        }
    }

    /// `Some` when `url` parses, so a typo fails the comparison instead of the test helper.
    fn safe(url: &str) -> Option<bool> {
        reqwest::Url::parse(url)
            .ok()
            .map(|url| is_redirect_target_safe(&url))
    }

    #[test]
    fn a_redirect_target_is_safe_only_on_https_and_on_public_hosts() {
        assert_eq!(
            safe("https://relay.example.com/.well-known/nostr.json?name=alice"),
            Some(true)
        );
        assert_eq!(safe("https://8.8.8.8/nostr.json"), Some(true));
        assert_eq!(safe("https://172.32.0.1/nostr.json"), Some(true));

        assert_eq!(safe("http://relay.example.com/nostr.json"), Some(false));
        assert_eq!(safe("https://localhost/nostr.json"), Some(false));
        assert_eq!(safe("https://relay.localhost/nostr.json"), Some(false));
        assert_eq!(safe("https://0.0.0.0/nostr.json"), Some(false));
        assert_eq!(safe("https://127.0.0.1/nostr.json"), Some(false));
        assert_eq!(safe("https://10.1.2.3/nostr.json"), Some(false));
        assert_eq!(safe("https://172.16.0.1/nostr.json"), Some(false));
        assert_eq!(safe("https://172.31.255.255/nostr.json"), Some(false));
        assert_eq!(safe("https://192.168.1.1/nostr.json"), Some(false));
        assert_eq!(safe("https://169.254.169.254/nostr.json"), Some(false));
        assert_eq!(safe("https://224.0.0.1/nostr.json"), Some(false));
        assert_eq!(safe("https://[::1]/nostr.json"), Some(false));
    }

    /// One owner for the redirect budget. `previous` counts the initial request (reqwest's
    /// `Attempt::previous()`), so `max_redirects` hops are followed and the next is refused.
    #[test]
    fn nip05_redirect_decision() {
        use RedirectDecision::{Answer, Follow};

        // max = 1: the first redirect (one request made) is followed; the second (two) is not.
        assert!(matches!(redirect_decision(302, 1, 1), Ok(Follow)));
        let refusal = redirect_decision(302, 2, 1).unwrap_err();
        assert!(matches!(refusal, RedirectError::TooManyRedirects));
        assert_eq!(refusal.to_string(), "too many redirects");

        // max = 2: two hops; the third redirect refuses.
        assert!(matches!(redirect_decision(307, 2, 2), Ok(Follow)));
        assert_eq!(
            redirect_decision(307, 3, 2).unwrap_err().to_string(),
            "too many redirects"
        );

        // max = 0: a fetch may not redirect at all.
        assert_eq!(
            redirect_decision(301, 1, 0).unwrap_err().to_string(),
            "too many redirects"
        );

        // The five followed statuses, and the statuses that are answers whatever the budget.
        for status in [301, 302, 303, 307, 308] {
            assert!(matches!(redirect_decision(status, 1, 1), Ok(Follow)));
        }
        for status in [200, 204, 300, 304, 400, 500] {
            assert!(matches!(redirect_decision(status, 9, 1), Ok(Answer)));
        }
    }

    #[test]
    fn the_typed_fetch_refusals_render_exactly() {
        assert_eq!(
            nostream_core::error::FetchError::UnsafeRedirect {
                target: "https://localhost/x".to_owned(),
            }
            .to_string(),
            "refused redirect to unsafe target: https://localhost/x"
        );
        assert_eq!(
            nostream_core::error::FetchError::BodyTooLarge { max_bytes: 4096 }.to_string(),
            "response body exceeds 4096 bytes"
        );
    }

    /// A stored NIP-05 domain must not reach the host's own network. The name passes the URL
    /// predicate and is refused by its resolved addresses.
    #[tokio::test]
    async fn a_name_that_resolves_to_private_space_is_refused() {
        for answer in [
            "127.0.0.1",
            "10.0.0.5",
            "192.168.1.10",
            "169.254.169.254",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.5",
            "0.0.0.0",
        ] {
            let resolver = FakeResolver::new(&[("intranet.test", &[answer])]);
            let client =
                ReqwestClient::with_nip05_resolver(Arc::clone(&resolver) as Arc<dyn Resolve>)
                    .expect("client");

            let error = Nip05Fetch::get(
                &client,
                "https://intranet.test/.well-known/nostr.json?name=alice",
                200,
                4_096,
                1,
            )
            .await
            .expect_err("a private address is refused");

            assert!(
                error
                    .to_string()
                    .contains("refusing to resolve intranet.test"),
                "{answer}: {error}"
            );
            assert_eq!(
                resolver.asked(),
                vec!["intranet.test".to_owned()],
                "the name reached the guard"
            );
        }
    }

    /// A mixed answer keeps only the public address, so a host that publishes both is still
    /// reachable and never dials the private one. The guard is driven directly, so no test
    /// connects to anything.
    #[tokio::test]
    async fn a_public_address_still_passes_the_guard() {
        let resolver = FakeResolver::new(&[("relay.example.com", &["127.0.0.1", "93.184.216.34"])]);
        let guard = GuardedResolver::new(Arc::clone(&resolver) as Arc<dyn Resolve>);

        let addresses: Vec<SocketAddr> = guard
            .resolve("relay.example.com".parse().expect("a dns name"))
            .await
            .expect("a public address survives")
            .collect();

        assert_eq!(
            addresses,
            vec![SocketAddr::new(
                "93.184.216.34".parse().expect("an ip address"),
                0
            )],
            "the private half is dropped and the public one kept"
        );
        assert_eq!(
            resolver.asked(),
            vec!["relay.example.com".to_owned()],
            "the guard resolved the name rather than refusing it"
        );
    }

    /// The initial URL is checked before the resolver runs, and before anything is dialled.
    #[tokio::test]
    async fn the_initial_url_is_checked_before_the_resolver() {
        for url in [
            "http://relay.example.com/.well-known/nostr.json",
            "https://127.0.0.1/.well-known/nostr.json",
            "https://169.254.169.254/latest/meta-data",
            "https://[::1]/.well-known/nostr.json",
            "https://localhost/.well-known/nostr.json",
        ] {
            let resolver = FakeResolver::new(&[]);
            let client =
                ReqwestClient::with_nip05_resolver(Arc::clone(&resolver) as Arc<dyn Resolve>)
                    .expect("client");

            let error = Nip05Fetch::get(&client, url, 200, 4_096, 1)
                .await
                .expect_err("an unsafe initial URL is refused");

            assert!(
                error
                    .to_string()
                    .starts_with("refused NIP-05 fetch to unsafe target"),
                "{url}: {error}"
            );
            assert!(resolver.asked().is_empty(), "{url}: nothing was resolved");
        }
    }

    #[test]
    fn the_address_predicate_covers_every_reserved_range() {
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.0.1",
            "169.254.169.254",
            "224.0.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "100.64.0.1",
            "198.18.0.1",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
        ] {
            let address: IpAddr = address.parse().expect("an ip address");
            assert!(!is_public_address(address), "{address} is not public");
        }

        for address in [
            "8.8.8.8",
            "93.184.216.34",
            "172.32.0.1",
            "2606:4700:4700::1111",
            "2001:db8::1",
        ] {
            let address: IpAddr = address.parse().expect("an ip address");
            assert!(is_public_address(address), "{address} is public");
        }

        assert!(!is_public_address(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_public_address(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    }

    /// A NIP-05 domain is author-controlled, so an IPv6 form wrapping a private IPv4 — NAT64
    /// `64:ff9b::/96`, 6to4 `2002::/16`, Teredo `2001::/32` — is refused by its embedded
    /// address, never by its prefix: the same form wrapping a public one stays diallable.
    #[test]
    fn embedded_ipv4_v6_forms_are_refused() {
        for address in [
            // NAT64 64:ff9b::/96, wrapping 169.254.169.254 and 127.0.0.1.
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::7f00:1",
            // 6to4 2002::/16, wrapping 169.254.169.254 and 127.0.0.1.
            "2002:a9fe:a9fe::1",
            "2002:7f00:1::1",
            // Teredo 2001::/32, client v4 inverted: 10.0.0.1 and 127.0.0.1.
            "2001:0:4136:e378:8000:63bf:f5ff:fffe",
            "2001:0:4136:e378:8000:63bf:80ff:fffe",
            // The embedded v4 hits the v4-only ranges too: CGN 100.64/10, 192.0.0.0/24,
            // benchmarking 198.18/15, 0/8 and the broadcast address.
            "64:ff9b::6440:1",
            "64:ff9b::c000:1",
            "64:ff9b::c612:1",
            "64:ff9b::1",
            "64:ff9b::ffff:ffff",
        ] {
            let address: IpAddr = address.parse().expect("an ip address");
            assert!(!is_public_address(address), "{address} is not public");
        }

        for address in [
            // NAT64 and 6to4 wrapping 8.8.8.8, and 1.1.1.1.
            "64:ff9b::808:808",
            "64:ff9b::101:101",
            "2002:808:808::1",
            // A non-zero SLA ID (RFC 3056) is not part of the embedded v4.
            "2002:808:808:1::1",
            // Teredo with the client v4 inverted to 8.8.8.8.
            "2001:0:4136:e378:8000:63bf:f7f7:f7f7",
        ] {
            let address: IpAddr = address.parse().expect("an ip address");
            assert!(is_public_address(address), "{address} is public");
        }
    }

    /// The deprecated IPv4-compatible `::/96` and IPv4-translated `::ffff:0:0:0/96` forms
    /// carry their IPv4 in the low 32 bits, so the embedded address decides (D31). A
    /// network-specific `64:ff9b::/32` prefix carries no extractable IPv4 — its position
    /// depends on the prefix length — and is refused outright (D32).
    #[test]
    fn deprecated_and_network_specific_forms_are_refused() {
        for literal in [
            // IPv4-compatible ::/96 wrapping 127.0.0.1 and 169.254.169.254.
            "::127.0.0.1",
            "::a9fe:a9fe",
            // IPv4-translated ::ffff:0:0:0/96 wrapping 127.0.0.1 and 169.254.169.254.
            "::ffff:0:127.0.0.1",
            "::ffff:0:169.254.169.254",
            // RFC 8215's local-use 64:ff9b:1::/48, refused by D32 whether or not its low
            // 32 bits name a private address.
            "64:ff9b:1::a9fe:a9fe",
            "64:ff9b:1::808:808",
        ] {
            let address: IpAddr = literal.parse().expect("an ip address");
            assert!(!is_public_address(address), "{literal} is not public");
        }

        for literal in [
            // A compatible or translated form wrapping 8.8.8.8 stays diallable, and the
            // well-known NAT64 /96 does not move.
            "::808:808",
            "::ffff:0:808:808",
            "64:ff9b::808:808",
        ] {
            let address: IpAddr = literal.parse().expect("an ip address");
            assert!(is_public_address(address), "{literal} is public");
        }
    }

    /// The Telegram and webhook URLs carry their credential in the path, and this text reaches
    /// the daemon log, the delivery log and the outbox row.
    #[tokio::test]
    async fn a_transport_failure_does_not_carry_the_request_url() {
        let client = ReqwestClient::new().expect("client");
        let error = HttpClient::get(
            &client,
            "https://127.0.0.1:1/bot123456:SECRETTOKEN/sendMessage",
            &[],
            Duration::from_secs(1),
        )
        .await
        .expect_err("nothing listens on port 1");

        assert!(
            !error.to_string().contains("SECRETTOKEN"),
            "the URL is the credential: {error}"
        );
    }

    // --- the NIP-05 egress harness ------------------------------------------------------

    /// Anything the tunnel wraps: a socket, a TLS stream, a boxed either.
    trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
    impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}
    type BoxStream = Box<dyn AsyncStream>;

    type RelayHandler =
        dyn Fn(BoxStream, usize) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync;

    type Lookup = Box<dyn Fn(&str) -> Option<String>>;

    /// A certificate generated with the `openssl` binary at test time (A5), DER-encoded.
    struct TestCertificate {
        cert: Vec<u8>,
        key: Vec<u8>,
    }

    fn openssl(args: &[&str]) -> Vec<u8> {
        let output = std::process::Command::new("openssl")
            .args(args)
            .output()
            .expect("openssl runs (A5)");
        assert!(
            output.status.success(),
            "openssl {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        output.stdout
    }

    /// `CA:FALSE` is mandatory: a default `req -x509` writes `CA:TRUE`, which rustls-webpki
    /// refuses as an end entity (`CaUsedAsEndEntity`).
    fn certificate(name: &str, san: &str) -> TestCertificate {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let cert_pem = dir.path().join("cert.pem");
        let key_pem = dir.path().join("key.pem");
        let cert = cert_pem.to_str().expect("a utf-8 path");
        let key = key_pem.to_str().expect("a utf-8 path");
        openssl(&[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            &format!("/CN={name}"),
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            &format!("subjectAltName={san}"),
            "-keyout",
            key,
            "-out",
            cert,
        ]);

        TestCertificate {
            cert: openssl(&["x509", "-in", cert, "-outform", "der"]),
            key: openssl(&["pkcs8", "-topk8", "-nocrypt", "-in", key, "-outform", "der"]),
        }
    }

    fn server_config(certificate: &TestCertificate) -> Arc<rustls::ServerConfig> {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(certificate.cert.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(certificate.key.clone())),
        )
        .expect("the test certificate");

        Arc::new(config)
    }

    /// The test root store: the certificates served, and nothing else.
    fn roots(certificates: &[&TestCertificate]) -> rustls::RootCertStore {
        let mut roots = rustls::RootCertStore::empty();
        for certificate in certificates {
            roots
                .add(CertificateDer::from(certificate.cert.clone()))
                .expect("a test root");
        }

        roots
    }

    /// The head as read, terminator included.
    async fn read_http_head(stream: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>, ()> {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];

        loop {
            if head.ends_with(b"\r\n\r\n") {
                return Ok(head);
            }
            if head.len() > 64 * 1024 {
                return Err(());
            }
            if stream.read(&mut byte).await.map_err(|_| ())? == 0 {
                return Err(());
            }
            head.push(byte[0]);
        }
    }

    fn parse_request(head: &[u8]) -> (String, Option<String>) {
        let text = String::from_utf8_lossy(head);
        let mut lines = text.split("\r\n");
        let request_line = lines.next().unwrap_or_default().to_owned();
        let mut host = None;
        for line in lines {
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("host")
            {
                host = Some(value.trim().to_owned());
            }
        }

        (request_line, host)
    }

    fn response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut bytes = format!("HTTP/1.1 {status}\r\n");
        for (name, value) in headers {
            bytes.push_str(&format!("{name}: {value}\r\n"));
        }
        bytes.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        let mut bytes = bytes.into_bytes();
        bytes.extend_from_slice(body);

        bytes
    }

    fn pubkey() -> String {
        "ab".repeat(32)
    }

    fn document(name: &str, pubkey: &str) -> Vec<u8> {
        format!(r#"{{"names":{{"{name}":"{pubkey}"}}}}"#).into_bytes()
    }

    fn nip05_settings(proxy: Option<Nip05Proxy>) -> Nip05Settings {
        Nip05Settings {
            mode: Nip05Mode::Enabled,
            verify_expiration: None,
            verify_update_frequency: None,
            max_consecutive_failures: None,
            domain_whitelist: None,
            domain_blacklist: None,
            proxy,
        }
    }

    fn lookup(pairs: &[(&str, &str)]) -> Lookup {
        let pairs: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();

        Box::new(move |key: &str| pairs.get(key).cloned())
    }

    fn connect_authorities(heads: &[Vec<u8>]) -> Vec<String> {
        heads
            .iter()
            .map(|head| {
                String::from_utf8_lossy(head)
                    .split("\r\n")
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("CONNECT ")
                    .trim_end_matches(" HTTP/1.1")
                    .to_owned()
            })
            .collect()
    }

    async fn tunnel_head(stream: &mut BoxStream, heads: &Arc<Mutex<Vec<Vec<u8>>>>) -> Vec<u8> {
        let head = read_http_head(stream).await.expect("a CONNECT head");
        heads.lock().unwrap().push(head.clone());

        head
    }

    /// Answers the CONNECT and pipes the tunnel to the origin, as an operator's proxy does.
    async fn accept_tunnel(stream: &mut BoxStream, origin: SocketAddr) {
        stream
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await
            .expect("the CONNECT reply");
        let mut upstream = TcpStream::connect(origin)
            .await
            .expect("the origin answers");
        let _ = tokio::io::copy_bidirectional(stream, &mut upstream).await;
    }

    fn bind_listener() -> (std::net::TcpListener, SocketAddr) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("an address");

        (listener, addr)
    }

    struct Relay {
        addr: SocketAddr,
        connections: Arc<AtomicUsize>,
    }

    impl Relay {
        fn port(&self) -> u16 {
            self.addr.port()
        }

        fn proxy_url(&self) -> String {
            format!("http://127.0.0.1:{}", self.addr.port())
        }
    }

    /// What the relay handler recorded, in connection order.
    fn recorded(heads: &Arc<Mutex<Vec<Vec<u8>>>>) -> Vec<Vec<u8>> {
        heads.lock().unwrap().clone()
    }

    fn spawn_relay(handler: Arc<RelayHandler>) -> Relay {
        let (listener, addr) = bind_listener();
        let connections = Arc::new(AtomicUsize::new(0));

        {
            let connections = Arc::clone(&connections);
            tokio::spawn(async move {
                let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let index = connections.fetch_add(1, Ordering::SeqCst);
                    let handler = Arc::clone(&handler);
                    tokio::spawn(async move { handler(Box::new(stream), index).await });
                }
            });
        }

        Relay { addr, connections }
    }

    /// A relay reached over TLS, so an `https:` proxy URL has somewhere to land.
    fn spawn_tls_relay(certificate: &TestCertificate, handler: Arc<RelayHandler>) -> Relay {
        let (listener, addr) = bind_listener();
        let acceptor = TlsAcceptor::from(server_config(certificate));
        let connections = Arc::new(AtomicUsize::new(0));

        {
            let connections = Arc::clone(&connections);
            tokio::spawn(async move {
                let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let index = connections.fetch_add(1, Ordering::SeqCst);
                    let acceptor = acceptor.clone();
                    let handler = Arc::clone(&handler);
                    tokio::spawn(async move {
                        if let Ok(tls) = acceptor.accept(stream).await {
                            handler(Box::new(tls), index).await;
                        }
                    });
                }
            });
        }

        Relay { addr, connections }
    }

    #[derive(Clone, Debug)]
    struct OriginRequest {
        sni: Option<String>,
        request_line: String,
        host: Option<String>,
    }

    #[derive(Clone)]
    enum OriginReply {
        Bytes(Vec<u8>),
        /// Complete the handshake, read the request and never write.
        Hold,
    }

    struct Origin {
        addr: SocketAddr,
        requests: Arc<Mutex<Vec<OriginRequest>>>,
        connections: Arc<AtomicUsize>,
    }

    fn spawn_origin<F>(certificate: &TestCertificate, respond: F) -> Origin
    where
        F: Fn(&OriginRequest) -> OriginReply + Send + Sync + 'static,
    {
        let (listener, addr) = bind_listener();
        let acceptor = TlsAcceptor::from(server_config(certificate));
        let respond = Arc::new(respond);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));

        {
            let requests = Arc::clone(&requests);
            let connections = Arc::clone(&connections);
            tokio::spawn(async move {
                let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    connections.fetch_add(1, Ordering::SeqCst);
                    let acceptor = acceptor.clone();
                    let respond = Arc::clone(&respond);
                    let requests = Arc::clone(&requests);
                    tokio::spawn(async move {
                        let Ok(mut tls) = acceptor.accept(stream).await else {
                            return;
                        };
                        let sni = tls.get_ref().1.server_name().map(str::to_owned);
                        let Ok(head) = read_http_head(&mut tls).await else {
                            return;
                        };
                        let (request_line, host) = parse_request(&head);
                        let request = OriginRequest {
                            sni,
                            request_line,
                            host,
                        };
                        let reply = respond(&request);
                        requests.lock().unwrap().push(request);

                        match reply {
                            OriginReply::Bytes(bytes) => {
                                let _ = tls.write_all(&bytes).await;
                            }
                            OriginReply::Hold => {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                            }
                        }
                    });
                }
            });
        }

        Origin {
            addr,
            requests,
            connections,
        }
    }

    async fn verify_reason(client: &ReqwestClient, identifier: &str) -> String {
        let outcome = nostream_core::nip05::verify(client, identifier, &pubkey()).await;
        assert!(
            matches!(outcome, VerificationOutcome::Error { .. }),
            "expected an error, got {outcome:?}"
        );
        let VerificationOutcome::Error { reason } = outcome else {
            unreachable!()
        };

        reason
    }

    fn tunnel_client(
        resolver: Arc<FakeResolver>,
        proxy: Option<String>,
        setup_timeout: Duration,
        certificates: &[&TestCertificate],
    ) -> ReqwestClient {
        ReqwestClient::with_nip05_proxy_test(
            resolver as Arc<dyn Resolve>,
            proxy,
            setup_timeout,
            roots(certificates),
        )
        .expect("client")
    }

    // --- AC4: selection ----------------------------------------------------------------

    #[test]
    fn nip05_egress_proxy_selection() {
        let pin = nip05_settings(Some(Nip05Proxy::Pin));
        let disabled = nip05_settings(Some(Nip05Proxy::Disabled));

        assert_eq!(
            resolve_proxy(Some(&pin), &lookup(&[("HTTPS_PROXY", "http://p:1")])),
            Some("http://p:1".to_owned())
        );
        assert_eq!(
            resolve_proxy(
                Some(&pin),
                &lookup(&[
                    ("HTTPS_PROXY", "http://up:1"),
                    ("https_proxy", "http://low:1")
                ])
            ),
            Some("http://up:1".to_owned()),
            "the uppercase name wins"
        );
        assert_eq!(
            resolve_proxy(
                Some(&pin),
                &lookup(&[("HTTPS_PROXY", ""), ("https_proxy", "http://low:1")])
            ),
            Some("http://low:1".to_owned()),
            "an empty value falls through"
        );
        assert_eq!(resolve_proxy(Some(&pin), &lookup(&[])), None);
        assert_eq!(
            resolve_proxy(Some(&disabled), &lookup(&[("HTTPS_PROXY", "http://p:1")])),
            None
        );
        assert_eq!(
            resolve_proxy(None, &lookup(&[("HTTPS_PROXY", "http://p:1")])),
            None
        );
        assert_eq!(
            resolve_proxy(
                Some(&pin),
                &lookup(&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "*")])
            ),
            Some("http://p:1".to_owned()),
            "NO_PROXY is never read"
        );
    }

    // --- AC5: the CONNECT request ------------------------------------------------------

    #[test]
    fn nip05_egress_connect_request() {
        let proxy = parse_proxy("http://127.0.0.1:3128").expect("an http proxy");
        let v4: IpAddr = "93.184.216.34".parse().expect("an address");
        let v6: IpAddr = "2606:4700::1".parse().expect("an address");

        assert_eq!(
            proxy.connect_request(&authority(v4, 443)),
            b"CONNECT 93.184.216.34:443 HTTP/1.1\r\nHost: 93.184.216.34:443\r\n\r\n".to_vec()
        );
        assert_eq!(
            proxy.connect_request(&authority(v6, 443)),
            b"CONNECT [2606:4700::1]:443 HTTP/1.1\r\nHost: [2606:4700::1]:443\r\n\r\n".to_vec()
        );

        let url =
            reqwest::Url::parse("https://good.example:8443/.well-known/nostr.json?name=alice")
                .expect("a url");
        assert_eq!(target_port(&url), 8443);
        assert_eq!(
            proxy.connect_request(&authority(v4, target_port(&url))),
            b"CONNECT 93.184.216.34:8443 HTTP/1.1\r\nHost: 93.184.216.34:8443\r\n\r\n".to_vec()
        );

        let credentials = parse_proxy("http://relay:p%40ss@127.0.0.1:3128").expect("an http proxy");
        assert_eq!(
            credentials.connect_request(&authority(v4, 443)),
            b"CONNECT 93.184.216.34:443 HTTP/1.1\r\nHost: 93.184.216.34:443\r\nProxy-Authorization: Basic cmVsYXk6cEBzcw==\r\n\r\n".to_vec()
        );

        let error = parse_proxy("socks5://127.0.0.1:1080").expect_err("socks is refused");
        assert!(matches!(
            &error,
            nostream_core::CoreError::Fetch(nostream_core::error::FetchError::UnsupportedProxyScheme { scheme })
                if scheme == "socks5"
        ));
        assert_eq!(
            error.to_string(),
            "unsupported proxy protocol socks5: for NIP-05"
        );
    }

    // --- AC6: the pin is used ----------------------------------------------------------

    #[tokio::test]
    async fn nip05_egress_pin_reaches_the_origin_by_its_address() {
        let origin_certificate = certificate("good.example", "DNS:good.example");
        let public_key = pubkey();
        let body = document("alice", &public_key);
        let origin = spawn_origin(&origin_certificate, {
            let body = body.clone();
            move |_| OriginReply::Bytes(response("200 OK", &[], &body))
        });
        let origin_addr = origin.addr;

        let heads = Arc::new(Mutex::new(Vec::new()));
        let relay = spawn_relay(Arc::new({
            let heads = Arc::clone(&heads);
            move |mut stream: BoxStream, _: usize| {
                let heads = Arc::clone(&heads);
                Box::pin(async move {
                    tunnel_head(&mut stream, &heads).await;
                    accept_tunnel(&mut stream, origin_addr).await;
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }
        }));

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let settings = nip05_settings(Some(Nip05Proxy::Pin));
        let proxy_url = relay.proxy_url();
        let proxy = resolve_proxy(Some(&settings), &lookup(&[("HTTPS_PROXY", &proxy_url)]));
        assert_eq!(proxy, Some(proxy_url));

        let client = tunnel_client(
            Arc::clone(&resolver),
            proxy,
            Duration::from_secs(5),
            &[&origin_certificate],
        );
        let outcome =
            nostream_core::nip05::verify(&client, "alice@good.example", &public_key).await;
        assert_eq!(outcome, VerificationOutcome::Verified);

        assert_eq!(relay.connections.load(Ordering::SeqCst), 1);
        assert_eq!(
            recorded(&heads),
            vec![b"CONNECT 203.0.113.7:443 HTTP/1.1\r\nHost: 203.0.113.7:443\r\n\r\n".to_vec()],
            "the proxy is told the checked address, and nothing else"
        );

        let requests = origin.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].sni.as_deref(), Some("good.example"));
        assert_eq!(
            requests[0].request_line,
            "GET /.well-known/nostr.json?name=alice HTTP/1.1"
        );
        assert_eq!(requests[0].host.as_deref(), Some("good.example"));
    }

    // --- AC7: the authority carries the address, and an alien name is refused ----------

    #[tokio::test]
    async fn nip05_egress_a_misrouted_tunnel_is_refused() {
        let origin_certificate = certificate("other.example", "DNS:other.example");
        let origin = spawn_origin(&origin_certificate, |_| {
            OriginReply::Bytes(response("200 OK", &[], b"{}"))
        });
        let origin_addr = origin.addr;

        let heads = Arc::new(Mutex::new(Vec::new()));
        let relay = spawn_relay(Arc::new({
            let heads = Arc::clone(&heads);
            move |mut stream: BoxStream, _: usize| {
                let heads = Arc::clone(&heads);
                Box::pin(async move {
                    let head = tunnel_head(&mut stream, &heads).await;
                    let authority = String::from_utf8_lossy(&head)
                        .split("\r\n")
                        .next()
                        .unwrap_or_default()
                        .trim_start_matches("CONNECT ")
                        .trim_end_matches(" HTTP/1.1")
                        .to_owned();
                    if authority == "203.0.113.7:443" {
                        accept_tunnel(&mut stream, origin_addr).await;
                    } else {
                        let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                    }
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }
        }));

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(
            resolver,
            Some(relay.proxy_url()),
            Duration::from_secs(5),
            &[&origin_certificate],
        );

        let reason = verify_reason(&client, "alice@good.example").await;
        assert!(
            reason.contains("NotValidForName") || reason.contains("not valid for name"),
            "{reason}"
        );

        assert_eq!(recorded(&heads).len(), 1);
        assert_eq!(
            recorded(&heads),
            vec![b"CONNECT 203.0.113.7:443 HTTP/1.1\r\nHost: 203.0.113.7:443\r\n\r\n".to_vec()]
        );
        assert!(
            origin.requests.lock().unwrap().is_empty(),
            "no request byte may follow a name mismatch"
        );
    }

    // --- AC8: a certificate for another name is refused --------------------------------

    #[tokio::test]
    async fn nip05_egress_a_certificate_for_another_name_is_refused() {
        let origin_certificate = certificate("good.example", "DNS:good.example");
        let origin = spawn_origin(&origin_certificate, |_| {
            OriginReply::Bytes(response("200 OK", &[], b"{}"))
        });
        let origin_addr = origin.addr;

        let heads = Arc::new(Mutex::new(Vec::new()));
        let relay = spawn_relay(Arc::new({
            let heads = Arc::clone(&heads);
            move |mut stream: BoxStream, _: usize| {
                let heads = Arc::clone(&heads);
                Box::pin(async move {
                    tunnel_head(&mut stream, &heads).await;
                    accept_tunnel(&mut stream, origin_addr).await;
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }
        }));

        let resolver = FakeResolver::new(&[("other.example", &["203.0.113.8"])]);
        let client = tunnel_client(
            resolver,
            Some(relay.proxy_url()),
            Duration::from_secs(5),
            &[&origin_certificate],
        );

        let reason = verify_reason(&client, "alice@other.example").await;
        assert!(
            reason.contains("NotValidForName") || reason.contains("not valid for name"),
            "{reason}"
        );

        assert_eq!(
            recorded(&heads),
            vec![b"CONNECT 203.0.113.8:443 HTTP/1.1\r\nHost: 203.0.113.8:443\r\n\r\n".to_vec()]
        );
        assert!(origin.requests.lock().unwrap().is_empty());
    }

    // --- AC9: a refused or unreachable proxy fails closed ------------------------------

    #[tokio::test]
    async fn nip05_egress_a_refused_or_unreachable_proxy_fails_closed() {
        let origin_certificate = certificate("good.example", "DNS:good.example");
        let origin = spawn_origin(&origin_certificate, |_| {
            OriginReply::Bytes(response("200 OK", &[], b"{}"))
        });

        let relay = spawn_relay(Arc::new(|mut stream: BoxStream, _: usize| {
            Box::pin(async move {
                let _ = read_http_head(&mut stream).await;
                let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
            }) as Pin<Box<dyn Future<Output = ()> + Send>>
        }));

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(
            Arc::clone(&resolver),
            Some(relay.proxy_url()),
            Duration::from_secs(5),
            &[&origin_certificate],
        );
        let reason = verify_reason(&client, "alice@good.example").await;
        assert!(
            reason.contains(&format!(
                "proxy 127.0.0.1:{} refused CONNECT to good.example: HTTP/1.1 403 Forbidden",
                relay.port()
            )),
            "{reason}"
        );
        assert_eq!(relay.connections.load(Ordering::SeqCst), 1);
        assert_eq!(resolver.asked(), vec!["good.example".to_owned()]);
        assert!(origin.requests.lock().unwrap().is_empty());
        assert_eq!(origin.connections.load(Ordering::SeqCst), 0);

        // (b) no listener at the proxy's address
        let (listener, addr) = bind_listener();
        drop(listener);
        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(
            resolver,
            Some(format!("http://{addr}")),
            Duration::from_secs(5),
            &[&origin_certificate],
        );
        let reason = verify_reason(&client, "alice@good.example").await;
        assert!(
            reason.contains(&format!(
                "could not reach proxy 127.0.0.1:{} for good.example",
                addr.port()
            )),
            "{reason}"
        );
        assert!(origin.requests.lock().unwrap().is_empty());
        assert_eq!(origin.connections.load(Ordering::SeqCst), 0);
    }

    // --- AC10: a refused address moves on ---------------------------------------------

    #[tokio::test]
    async fn nip05_egress_a_refused_address_moves_on() {
        let origin_certificate = certificate("good.example", "DNS:good.example");
        let public_key = pubkey();
        let body = document("alice", &public_key);
        let origin = spawn_origin(&origin_certificate, {
            let body = body.clone();
            move |_| OriginReply::Bytes(response("200 OK", &[], &body))
        });
        let origin_addr = origin.addr;

        let heads = Arc::new(Mutex::new(Vec::new()));
        let relay = spawn_relay(Arc::new({
            let heads = Arc::clone(&heads);
            move |mut stream: BoxStream, index: usize| {
                let heads = Arc::clone(&heads);
                Box::pin(async move {
                    tunnel_head(&mut stream, &heads).await;
                    if index == 0 {
                        let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                    } else {
                        accept_tunnel(&mut stream, origin_addr).await;
                    }
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }
        }));

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7", "203.0.113.9"])]);
        let client = tunnel_client(
            resolver,
            Some(relay.proxy_url()),
            Duration::from_secs(5),
            &[&origin_certificate],
        );

        let outcome =
            nostream_core::nip05::verify(&client, "alice@good.example", &public_key).await;
        assert_eq!(outcome, VerificationOutcome::Verified);
        assert_eq!(
            connect_authorities(&recorded(&heads)),
            vec!["203.0.113.7:443".to_owned(), "203.0.113.9:443".to_owned()]
        );
        assert_eq!(relay.connections.load(Ordering::SeqCst), 2);
    }

    // --- AC11: one private address refuses the name before the proxy -------------------

    #[tokio::test]
    async fn nip05_egress_a_name_with_a_private_address_is_refused() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("an address");

        let resolver = FakeResolver::new(&[("rebind.example", &["203.0.113.7", "127.0.0.1"])]);
        let client = tunnel_client(
            Arc::clone(&resolver),
            Some(format!("http://{addr}")),
            Duration::from_secs(1),
            &[],
        );

        let reason = verify_reason(&client, "alice@rebind.example").await;
        assert_eq!(
            reason,
            "refused NIP-05 target rebind.example resolving to a private address"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(300), listener.accept())
                .await
                .is_err(),
            "the proxy was contacted for a name with a private address"
        );
        assert_eq!(resolver.asked(), vec!["rebind.example".to_owned()]);
    }

    // --- AC12: the setup deadline closes the proxy socket -----------------------------

    #[tokio::test]
    async fn nip05_egress_setup_deadline_closes_the_proxy_socket() {
        let closed = Arc::new(AtomicBool::new(false));
        let relay = spawn_relay(Arc::new({
            let closed = Arc::clone(&closed);
            move |mut stream: BoxStream, _: usize| {
                let closed = Arc::clone(&closed);
                Box::pin(async move {
                    let _ = read_http_head(&mut stream).await;
                    let mut byte = [0u8; 1];
                    if let Ok(Ok(0)) =
                        tokio::time::timeout(Duration::from_secs(1), stream.read(&mut byte)).await
                    {
                        closed.store(true, Ordering::SeqCst);
                    }
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }
        }));

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(
            resolver,
            Some(relay.proxy_url()),
            Duration::from_millis(200),
            &[],
        );

        let reason = verify_reason(&client, "alice@good.example").await;
        assert_eq!(
            reason,
            format!(
                "timed out setting up a tunnel to good.example through proxy 127.0.0.1:{}",
                relay.port()
            )
        );
        assert_eq!(relay.connections.load(Ordering::SeqCst), 1);

        for _ in 0..50 {
            if closed.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(closed.load(Ordering::SeqCst), "the proxy saw no EOF");
    }

    // --- AC13: the CONNECT reply head is capped independently of chunking --------------

    /// A reply whose head is exactly `head_len` bytes before its terminator: the last header
    /// line's CRLF is the first two bytes of that terminator, as on the wire.
    fn padded_head(head_len: usize) -> Vec<u8> {
        let status = "HTTP/1.1 200 Connection established\r\n";
        let prefix = "X-Pad: ";
        let padding = head_len - status.len() - prefix.len();
        let head = format!("{status}{prefix}{}", "a".repeat(padding));
        assert_eq!(head.len(), head_len);

        head.into_bytes()
    }

    #[tokio::test]
    async fn nip05_egress_the_connect_reply_head_is_capped() {
        let origin_certificate = certificate("good.example", "DNS:good.example");
        let public_key = pubkey();
        let body = document("alice", &public_key);
        let origin = spawn_origin(&origin_certificate, {
            let body = body.clone();
            move |_| OriginReply::Bytes(response("200 OK", &[], &body))
        });
        let origin_addr = origin.addr;

        let plans = Arc::new(Mutex::new(Vec::<(usize, usize)>::new()));
        let tls_after_refusal = Arc::new(Mutex::new(Vec::<bool>::new()));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let relay = spawn_relay(Arc::new({
            let plans = Arc::clone(&plans);
            let heads = Arc::clone(&heads);
            let tls_after_refusal = Arc::clone(&tls_after_refusal);
            move |mut stream: BoxStream, index: usize| {
                let plans = Arc::clone(&plans);
                let heads = Arc::clone(&heads);
                let tls_after_refusal = Arc::clone(&tls_after_refusal);
                Box::pin(async move {
                    tunnel_head(&mut stream, &heads).await;
                    let (head_len, at) = plans.lock().unwrap()[index];
                    let mut reply = padded_head(head_len);
                    reply.extend_from_slice(b"\r\n\r\n");
                    let (first, second) = reply.split_at(at);
                    let _ = stream.write_all(first).await;
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    let _ = stream.write_all(second).await;

                    if head_len <= 8192 {
                        let mut upstream = TcpStream::connect(origin_addr)
                            .await
                            .expect("the origin answers");
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                    } else {
                        let mut byte = [0u8; 1];
                        let saw_tls = matches!(
                            tokio::time::timeout(
                                Duration::from_secs(1),
                                stream.read(&mut byte)
                            )
                            .await,
                            Ok(Ok(read)) if read > 0
                        );
                        tls_after_refusal.lock().unwrap().push(saw_tls);
                    }
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }
        }));

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(
            resolver,
            Some(relay.proxy_url()),
            Duration::from_secs(5),
            &[&origin_certificate],
        );
        let url = "https://good.example/.well-known/nostr.json?name=alice";

        for offset in 0..=4 {
            plans.lock().unwrap().push((8192, 8192 + offset));
            let outcome = Nip05Fetch::get(&client, url, 2_000, 64 * 1024, 1)
                .await
                .map_err(|error| format!("offset {offset}: {error}"))
                .expect("a head of 8192 is accepted");
            assert_eq!(
                outcome,
                FetchOutcome {
                    status: 200,
                    body: body.clone()
                },
                "offset {offset}"
            );
        }

        for offset in 0..=4 {
            plans.lock().unwrap().push((8193, 8193 + offset));
            let error = Nip05Fetch::get(&client, url, 2_000, 64 * 1024, 1)
                .await
                .expect_err("a head of 8193 is refused");
            assert!(
                error
                    .to_string()
                    .contains("refused CONNECT to good.example: response too large"),
                "offset {offset}: {error}"
            );
        }

        for _ in 0..100 {
            if tls_after_refusal.lock().unwrap().len() == 5 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            tls_after_refusal.lock().unwrap().clone(),
            vec![false; 5],
            "no TLS byte may follow a refused head"
        );
    }

    // --- AC14: redirects are checked and pinned again ---------------------------------

    #[tokio::test]
    async fn nip05_egress_a_redirect_is_checked_and_pinned_again() {
        let origin_certificate = certificate("good.example", "DNS:good.example,DNS:second.example");
        let public_key = pubkey();
        let body = document("alice", &public_key);
        let script = Arc::new(Mutex::new(VecDeque::<OriginReply>::new()));
        let origin = spawn_origin(&origin_certificate, {
            let script = Arc::clone(&script);
            move |_| {
                script
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("a scripted reply")
            }
        });
        let origin_addr = origin.addr;

        let heads = Arc::new(Mutex::new(Vec::new()));
        let relay = spawn_relay(Arc::new({
            let heads = Arc::clone(&heads);
            move |mut stream: BoxStream, _: usize| {
                let heads = Arc::clone(&heads);
                Box::pin(async move {
                    tunnel_head(&mut stream, &heads).await;
                    accept_tunnel(&mut stream, origin_addr).await;
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }
        }));

        let resolver = FakeResolver::new(&[
            ("good.example", &["203.0.113.7"]),
            ("second.example", &["203.0.113.9"]),
            ("private.example", &["203.0.113.10", "127.0.0.1"]),
        ]);
        let client = tunnel_client(
            resolver,
            Some(relay.proxy_url()),
            Duration::from_secs(5),
            &[&origin_certificate],
        );

        let location = "https://second.example/.well-known/nostr.json?name=alice";
        let redirect = |location: &str| {
            OriginReply::Bytes(response("302 Found", &[("Location", location)], b""))
        };

        // (a) one hop, pinned to the target's own address and name
        script.lock().unwrap().push_back(redirect(location));
        script
            .lock()
            .unwrap()
            .push_back(OriginReply::Bytes(response("200 OK", &[], &body)));
        let before = recorded(&heads).len();
        let outcome =
            nostream_core::nip05::verify(&client, "alice@good.example", &public_key).await;
        assert_eq!(outcome, VerificationOutcome::Verified);
        assert_eq!(
            connect_authorities(&recorded(&heads)[before..]),
            vec!["203.0.113.7:443".to_owned(), "203.0.113.9:443".to_owned()]
        );
        let sni: Vec<_> = origin
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter_map(|request| request.sni.clone())
            .collect();
        assert_eq!(
            sni,
            vec!["good.example".to_owned(), "second.example".to_owned()]
        );

        // (b) a second hop is beyond the budget
        script.lock().unwrap().push_back(redirect(location));
        script
            .lock()
            .unwrap()
            .push_back(redirect("https://good.example/again"));
        let before = recorded(&heads).len();
        let reason = verify_reason(&client, "alice@good.example").await;
        assert_eq!(reason, "too many redirects");
        assert_eq!(recorded(&heads).len() - before, 2);

        // (c) an unsafe target is refused after one CONNECT
        for target in [
            "https://localhost/x",
            "https://[::1]/x",
            "http://insecure.example/x",
        ] {
            script.lock().unwrap().push_back(redirect(target));
            let before = recorded(&heads).len();
            let reason = verify_reason(&client, "alice@good.example").await;
            assert_eq!(
                reason,
                format!("refused redirect to unsafe target: {target}")
            );
            assert_eq!(recorded(&heads).len() - before, 1, "{target}");
        }

        // (d) a target whose own addresses include a private one is refused before the proxy
        script
            .lock()
            .unwrap()
            .push_back(redirect("https://private.example/x"));
        let before = recorded(&heads).len();
        let reason = verify_reason(&client, "alice@good.example").await;
        assert_eq!(
            reason,
            "refused NIP-05 target private.example resolving to a private address"
        );
        assert!(
            !connect_authorities(&recorded(&heads)[before..])
                .iter()
                .any(|authority| authority.starts_with("203.0.113.10"))
        );

        // (e) a 3xx without `Location` is a status
        script
            .lock()
            .unwrap()
            .push_back(OriginReply::Bytes(response("302 Found", &[], b"")));
        let reason = verify_reason(&client, "alice@good.example").await;
        assert_eq!(reason, "HTTP status 302");
    }

    // --- AC15: disabled never opens the proxy, pin does --------------------------------

    #[tokio::test]
    async fn nip05_egress_disabled_never_opens_the_proxy() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("an address");
        let proxy_url = format!("http://{addr}");
        let env = lookup(&[("HTTPS_PROXY", &proxy_url)]);

        let disabled = nip05_settings(Some(Nip05Proxy::Disabled));
        let selection = resolve_proxy(Some(&disabled), &env);
        assert_eq!(selection, None);

        let resolver = FakeResolver::new(&[("intranet.test", &["127.0.0.1"])]);
        let client = tunnel_client(resolver, selection, Duration::from_secs(1), &[]);
        let error = Nip05Fetch::get(
            &client,
            "https://intranet.test/.well-known/nostr.json?name=alice",
            300,
            4_096,
            1,
        )
        .await
        .expect_err("a private address is refused");
        assert!(
            error
                .to_string()
                .contains("refusing to resolve intranet.test"),
            "{error}"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(300), listener.accept())
                .await
                .is_err(),
            "the disabled client dialled the proxy"
        );

        // the control: same listener, same settings, `pin`
        let pinned = nip05_settings(Some(Nip05Proxy::Pin));
        let selection = resolve_proxy(Some(&pinned), &env);
        assert_eq!(selection, Some(proxy_url));
        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(resolver, selection, Duration::from_secs(1), &[]);
        let fetch_client = client.clone();
        let fetch = tokio::spawn(async move {
            Nip05Fetch::get(
                &fetch_client,
                "https://good.example/.well-known/nostr.json?name=alice",
                300,
                4_096,
                1,
            )
            .await
        });

        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .expect("the control reaches the proxy")
            .expect("accept");
        let head = read_http_head(&mut stream).await.expect("a CONNECT head");
        assert!(
            head.starts_with(b"CONNECT 203.0.113.7:443 HTTP/1.1\r\n"),
            "{}",
            String::from_utf8_lossy(&head)
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(300), listener.accept())
                .await
                .is_err(),
            "exactly one connection"
        );
        let _ = fetch.await;
    }

    // --- AC16: HTTPS_PROXY is seen and ignored unless the mode is pin ------------------

    /// The proof runs in a child process, so `cargo test --workspace` — which cannot export a
    /// variable for one test — still runs it. The child is this binary with `--exact` and the
    /// one test name, a real `HTTPS_PROXY`, and a marker; the marker is a recursion guard only,
    /// and the branch that sees it runs the assertions (it never spawns). The parent asserts the
    /// child's stdio names that test as `ok` and reports `1 passed`, because a child whose
    /// filter matched nothing would exit 0 having proved nothing.
    #[test]
    fn nip05_egress_disabled_ignores_https_proxy() {
        if std::env::var("NIP05_EGRESS_CHILD").is_ok() {
            prove_disabled_ignores_https_proxy();
        } else {
            let binary = std::env::current_exe().expect("the test binary");
            let output = std::process::Command::new(binary)
                .args([
                    "--exact",
                    "http::tests::nip05_egress_disabled_ignores_https_proxy",
                ])
                .env("NIP05_EGRESS_CHILD", "1")
                .env("HTTPS_PROXY", "http://192.0.2.1:3128")
                .env("RUST_BACKTRACE", "1")
                .env_remove("https_proxy")
                .output()
                .expect("spawn the child proof");

            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let printed = || format!("--- stdout\n{stdout}\n--- stderr\n{stderr}");

            assert!(
                output.status.success(),
                "the child proof failed ({}):\n{}",
                output.status,
                printed()
            );
            assert!(
                stdout
                    .contains("test http::tests::nip05_egress_disabled_ignores_https_proxy ... ok"),
                "the child ran the wrong test ({}):\n{}",
                output.status,
                printed()
            );
            assert!(
                stdout.contains("1 passed; 0 failed"),
                "the child proved nothing ({}):\n{}",
                output.status,
                printed()
            );
        }
    }

    fn prove_disabled_ignores_https_proxy() {
        assert!(
            std::env::var("HTTPS_PROXY").is_ok_and(|value| !value.is_empty()),
            "the child runs with HTTPS_PROXY set by its parent"
        );
        let configured = std::env::var("HTTPS_PROXY").expect("the variable is set");
        let proxy_host = reqwest::Url::parse(&configured)
            .expect("a proxy URL")
            .host_str()
            .expect("a host")
            .to_owned();

        let settings = Nip05Settings {
            mode: Nip05Mode::Disabled,
            verify_expiration: None,
            verify_update_frequency: None,
            max_consecutive_failures: None,
            domain_whitelist: None,
            domain_blacklist: None,
            proxy: None,
        };
        let selection = resolve_proxy(Some(&settings), &|key| std::env::var(key).ok());
        assert_eq!(selection, None);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the child runtime");
        runtime.block_on(async {
            let resolver = FakeResolver::new(&[("intranet.test", &["127.0.0.1"])]);
            let client = ReqwestClient::with_nip05_proxy(resolver as Arc<dyn Resolve>, selection)
                .expect("client");
            let started = Instant::now();
            let error = Nip05Fetch::get(
                &client,
                "https://intranet.test/.well-known/nostr.json?name=alice",
                300,
                4_096,
                1,
            )
            .await
            .expect_err("a private address is refused");
            let reason = error.to_string();

            assert!(
                reason.contains("refusing to resolve intranet.test"),
                "{reason}"
            );
            assert!(
                !reason.contains(&proxy_host),
                "the direct path went through {proxy_host}: {reason}"
            );
            assert!(started.elapsed() < Duration::from_secs(2), "{reason}");
        });
    }

    // --- AC17: an https proxy is reached over TLS -------------------------------------

    #[tokio::test]
    async fn nip05_egress_an_https_proxy_is_reached_over_tls() {
        let proxy_certificate = certificate("127.0.0.1", "IP:127.0.0.1");
        let origin_certificate = certificate("good.example", "DNS:good.example");
        let public_key = pubkey();
        let body = document("alice", &public_key);
        let origin = spawn_origin(&origin_certificate, {
            let body = body.clone();
            move |_| OriginReply::Bytes(response("200 OK", &[], &body))
        });
        let origin_addr = origin.addr;

        let heads = Arc::new(Mutex::new(Vec::new()));
        let relay = spawn_tls_relay(
            &proxy_certificate,
            Arc::new({
                let heads = Arc::clone(&heads);
                move |mut stream: BoxStream, _: usize| {
                    let heads = Arc::clone(&heads);
                    Box::pin(async move {
                        tunnel_head(&mut stream, &heads).await;
                        accept_tunnel(&mut stream, origin_addr).await;
                    }) as Pin<Box<dyn Future<Output = ()> + Send>>
                }
            }),
        );

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(
            resolver,
            Some(format!("https://127.0.0.1:{}", relay.port())),
            Duration::from_secs(5),
            &[&proxy_certificate, &origin_certificate],
        );

        let outcome =
            nostream_core::nip05::verify(&client, "alice@good.example", &public_key).await;
        assert_eq!(outcome, VerificationOutcome::Verified);
        assert_eq!(
            recorded(&heads),
            vec![b"CONNECT 203.0.113.7:443 HTTP/1.1\r\nHost: 203.0.113.7:443\r\n\r\n".to_vec()]
        );
        assert_eq!(
            origin.requests.lock().unwrap()[0].sni.as_deref(),
            Some("good.example")
        );
    }

    // --- AC18: the body cap and the request deadline ----------------------------------

    #[tokio::test]
    async fn nip05_egress_the_body_cap_and_the_request_deadline() {
        let origin_certificate = certificate("good.example", "DNS:good.example");
        let oversized = response("200 OK", &[], &vec![b'x'; 4_097]);
        let script = Arc::new(Mutex::new(VecDeque::from([
            OriginReply::Bytes(oversized),
            OriginReply::Hold,
        ])));
        let origin = spawn_origin(&origin_certificate, {
            let script = Arc::clone(&script);
            move |_| {
                script
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("a scripted reply")
            }
        });
        let origin_addr = origin.addr;

        let relay = spawn_relay(Arc::new(move |mut stream: BoxStream, _: usize| {
            Box::pin(async move {
                let _ = read_http_head(&mut stream).await;
                accept_tunnel(&mut stream, origin_addr).await;
            }) as Pin<Box<dyn Future<Output = ()> + Send>>
        }));

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(
            resolver,
            Some(relay.proxy_url()),
            Duration::from_secs(5),
            &[&origin_certificate],
        );
        let url = "https://good.example/.well-known/nostr.json?name=alice";

        let error = Nip05Fetch::get(&client, url, 2_000, 4_096, 1)
            .await
            .expect_err("a body over the cap");
        assert_eq!(error.to_string(), "response body exceeds 4096 bytes");

        let started = Instant::now();
        let error = Nip05Fetch::get(&client, url, 200, 64 * 1024, 1)
            .await
            .expect_err("a silent origin times out");
        assert!(
            error
                .to_string()
                .contains("timed out after 200 ms fetching"),
            "{error}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    // --- AC22: `proxy: null` loads and means disabled ---------------------------------

    #[tokio::test]
    async fn nip05_egress_null_proxy_never_opens_the_proxy() {
        let config_dir = tempfile::TempDir::new().expect("tempdir");
        let settings_file = config_dir.path().join("settings.yaml");
        std::fs::write(&settings_file, "nip05:\n  mode: enabled\n  proxy: null\n")
            .expect("the document");
        let paths = nostream_config::SettingsPaths::from_config_dir(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")),
            config_dir.path(),
        );
        let outcome = nostream_config::load(&paths).expect("the settings load");
        assert_eq!(outcome.issues, Vec::new());
        assert!(!outcome.used_defaults);
        let settings = outcome.settings;
        assert_eq!(settings.nip05.as_ref().and_then(|nip05| nip05.proxy), None);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("an address");
        let env = lookup(&[("HTTPS_PROXY", &format!("http://{addr}"))]);
        let selection = resolve_proxy(settings.nip05.as_ref(), &env);
        assert_eq!(selection, None);

        let resolver = FakeResolver::new(&[("intranet.test", &["127.0.0.1"])]);
        let client = tunnel_client(resolver, selection, Duration::from_secs(1), &[]);
        let error = Nip05Fetch::get(
            &client,
            "https://intranet.test/.well-known/nostr.json?name=alice",
            300,
            4_096,
            1,
        )
        .await
        .expect_err("a private address is refused");
        assert!(
            error
                .to_string()
                .contains("refusing to resolve intranet.test"),
            "{error}"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(300), listener.accept())
                .await
                .is_err(),
            "the null proxy dialled the listener"
        );

        // the control: the same document with `proxy: pin`
        std::fs::write(&settings_file, "nip05:\n  mode: enabled\n  proxy: pin\n")
            .expect("the document");
        let outcome = nostream_config::load(&paths).expect("the settings load");
        let settings = outcome.settings;
        let env = lookup(&[("HTTPS_PROXY", &format!("http://{addr}"))]);
        let selection = resolve_proxy(settings.nip05.as_ref(), &env);
        assert!(selection.is_some());

        let resolver = FakeResolver::new(&[("good.example", &["203.0.113.7"])]);
        let client = tunnel_client(resolver, selection, Duration::from_secs(1), &[]);
        let fetch_client = client.clone();
        let fetch = tokio::spawn(async move {
            Nip05Fetch::get(
                &fetch_client,
                "https://good.example/.well-known/nostr.json?name=alice",
                300,
                4_096,
                1,
            )
            .await
        });

        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .expect("the control reaches the proxy")
            .expect("accept");
        let head = read_http_head(&mut stream).await.expect("a CONNECT head");
        assert!(
            head.starts_with(b"CONNECT 203.0.113.7:443 HTTP/1.1\r\n"),
            "{}",
            String::from_utf8_lossy(&head)
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(300), listener.accept())
                .await
                .is_err(),
            "exactly one connection"
        );
        let _ = fetch.await;
    }
}
