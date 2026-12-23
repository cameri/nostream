//! NIP-05 egress through an operator's HTTP or HTTPS proxy with a pinned address.
//!
//! This is v3's `PinnedProxyAgent` (`origin/main:src/utils/pinned-proxy-agent.ts:51`, read at
//! `943fd7a2` — the rewrite's v3 basis, `origin/main`, not the capture commit): the host is
//! resolved here, every address is checked, and the proxy is asked for `CONNECT <address>:443`
//! with the address that was checked, so the proxy can only connect where this relay validated.
//! TLS then runs through the tunnel with the host name as `servername`, so the certificate is
//! checked against the host and not the address. Every hop — a redirect target's included — is
//! resolved and pinned afresh.
//!
//! reqwest cannot pin a CONNECT authority: its tunnel writes the URI's host name into the
//! CONNECT line (`reqwest-0.12.28/src/connect.rs:811`, `:856`), so the tunnel below is built on
//! `hyper`'s client connection. There is no path from a failed CONNECT back to a direct
//! connection (ADR 0023).

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::TokioIo;
use nostream_config::settings::{Nip05Proxy, Nip05Settings};
use nostream_core::CoreError;
use nostream_core::error::{FetchError, ProxyRefusal};
use nostream_core::nip05::FetchOutcome;
use percent_encoding::percent_decode_str;
use reqwest::dns::{Name, Resolve};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::error::ServicesError;

/// v3's `DEFAULT_SETUP_TIMEOUT_MS`: one deadline around resolving the host, reaching
/// the proxy and the CONNECT (`origin/main:src/utils/pinned-proxy-agent.ts:8-10`, read at
/// `943fd7a2`). Its separate `CONNECT_TIMEOUT_MS` of the same 10 s is subsumed (ADR 0023, A4).
pub(crate) const SETUP_TIMEOUT_MS: u64 = 10_000;

/// v3's `MAX_RESPONSE_HEAD_BYTES` (`origin/main:src/utils/pinned-proxy-agent.ts:11`).
const MAX_RESPONSE_HEAD_BYTES: usize = 8 * 1024;

const HEAD_TERMINATOR: &[u8] = b"\r\n\r\n";

/// What one configured NIP-05 fetch needs besides the resolver: the proxy URL, parsed per
/// fetch (ADR 0023, D2), the TLS configuration, and the setup deadline.
#[derive(Clone)]
pub(crate) struct Egress {
    pub(crate) proxy_url: String,
    pub(crate) tls: Arc<rustls::ClientConfig>,
    pub(crate) setup_timeout: Duration,
}

/// Whether a verification's requests go through the proxy: only `pin` with a non-empty
/// `HTTPS_PROXY` (then `https_proxy`) does (`origin/main:src/utils/nip05.ts:45-55`, read at
/// `943fd7a2`). `NO_PROXY` is never read.
pub fn resolve_proxy(
    nip05: Option<&Nip05Settings>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let nip05 = nip05?;
    if nip05.proxy != Some(Nip05Proxy::Pin) {
        return None;
    }

    let non_empty = |key: &str| env(key).filter(|value| !value.is_empty());
    non_empty("HTTPS_PROXY").or_else(|| non_empty("https_proxy"))
}

/// The client TLS configuration, built from `ring`'s provider explicitly: no process default
/// provider is installed, so `ClientConfig::builder()` would panic.
pub(crate) fn client_config(
    roots: rustls::RootCertStore,
) -> Result<Arc<rustls::ClientConfig>, ServicesError> {
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|error| ServicesError::Configuration(format!("NIP-05 tunnel TLS: {error}")))?
    .with_root_certificates(roots)
    .with_no_client_auth();

    Ok(Arc::new(config))
}

/// The authority a CONNECT names: the checked address and the target's port, an IPv6 address in
/// brackets (`hostForAuthority`, `origin/main:src/utils/pinned-proxy-agent.ts:41`).
pub(crate) fn authority(address: IpAddr, port: u16) -> String {
    match address {
        IpAddr::V4(address) => format!("{address}:{port}"),
        IpAddr::V6(address) => format!("[{address}]:{port}"),
    }
}

/// The port a URL's tunnel is asked for: the URL's own, or 443
/// (`origin/main:src/utils/pinned-proxy-agent.ts:12`, `:118`).
pub(crate) fn target_port(url: &reqwest::Url) -> u16 {
    url.port_or_known_default().unwrap_or(443)
}

/// A parsed proxy URL. The host name is kept for the proxy's own connection and for the
/// messages; nothing of it reaches the CONNECT line.
#[derive(Debug)]
pub(crate) struct ProxyEndpoint {
    pub(crate) scheme: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    credentials: Option<String>,
}

impl ProxyEndpoint {
    /// `host:port` as v3's `proxy.host` renders it, IPv6 in brackets.
    pub(crate) fn host_port(&self) -> String {
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V6(_)) => format!("[{}]:{}", self.host, self.port),
            _ => format!("{}:{}", self.host, self.port),
        }
    }

    /// The CONNECT head, exactly: the request line, `Host`, and the credentials when the URL
    /// carries them (`origin/main:src/utils/pinned-proxy-agent.ts:179-184`).
    pub(crate) fn connect_request(&self, authority: &str) -> Vec<u8> {
        let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
        if let Some(credentials) = &self.credentials {
            request.push_str("Proxy-Authorization: Basic ");
            request.push_str(credentials);
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        request.into_bytes()
    }
}

/// Parses a proxy URL, refusing a scheme v3 refuses
/// (`origin/main:src/utils/pinned-proxy-agent.ts:65-67`).
pub(crate) fn parse_proxy(url: &str) -> Result<ProxyEndpoint, CoreError> {
    let parsed = reqwest::Url::parse(url).map_err(|source| {
        CoreError::Fetch(FetchError::UrlParse {
            context: "NIP-05 proxy url",
            source,
        })
    })?;
    let scheme = parsed.scheme().to_owned();

    if scheme != "http" && scheme != "https" {
        return Err(CoreError::Fetch(FetchError::UnsupportedProxyScheme {
            scheme,
        }));
    }

    let raw_host = parsed.host_str().ok_or_else(|| {
        CoreError::Fetch(FetchError::MissingHost {
            context: "NIP-05 proxy url",
        })
    })?;
    let host = raw_host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(raw_host)
        .to_owned();
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if scheme == "https" { 443 } else { 80 });
    let credentials = if parsed.username().is_empty() {
        None
    } else {
        let username = percent_decode_str(parsed.username()).decode_utf8_lossy();
        let password = parsed
            .password()
            .map(|password| {
                percent_decode_str(password)
                    .decode_utf8_lossy()
                    .into_owned()
            })
            .unwrap_or_default();
        Some(STANDARD.encode(format!("{username}:{password}")))
    };

    Ok(ProxyEndpoint {
        scheme,
        host,
        port,
        credentials,
    })
}

/// One fetched hop: the status, a redirect's `Location` when it is one, and the body.
struct Hop {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
}

/// Fetches `url` through the proxy, following at most `max_redirects` redirects, each hop as a
/// new tunnel resolved and pinned afresh (`origin/main:src/utils/nip05.ts:197`, `:206-211`).
pub(crate) async fn fetch(
    egress: &Egress,
    resolver: &Arc<dyn Resolve>,
    url: &str,
    timeout_ms: u64,
    max_bytes: usize,
    max_redirects: usize,
) -> Result<FetchOutcome, CoreError> {
    let proxy = parse_proxy(&egress.proxy_url)?;
    let mut current = reqwest::Url::parse(url).map_err(|source| {
        CoreError::Fetch(FetchError::UrlParse {
            context: "NIP-05 url",
            source,
        })
    })?;
    let mut redirects = 0;

    loop {
        let hop = hop(egress, &proxy, resolver, &current, timeout_ms, max_bytes).await?;

        let decision = crate::http::redirect_decision(hop.status, redirects + 1, max_redirects)
            .map_err(|error| match error {
                crate::http::RedirectError::TooManyRedirects => {
                    CoreError::Fetch(FetchError::TooManyRedirects)
                }
            })?;
        match decision {
            // The status set lives with the shared rule; a non-redirect status is the answer.
            crate::http::RedirectDecision::Answer => {
                return Ok(FetchOutcome {
                    status: hop.status,
                    body: hop.body,
                });
            }
            crate::http::RedirectDecision::Follow => {}
        }

        let Some(location) = hop.location else {
            return Ok(FetchOutcome {
                status: hop.status,
                body: hop.body,
            });
        };

        let target = current.join(&location).map_err(|source| {
            CoreError::Fetch(FetchError::UrlParse {
                context: "redirect location",
                source,
            })
        })?;

        if !crate::http::is_redirect_target_safe(&target) {
            return Err(CoreError::Fetch(crate::http::refused_redirect(&target)));
        }

        redirects += 1;
        current = target;
    }
}

/// One hop: set up the tunnel, then TLS, the request and the body under one `timeout_ms`.
async fn hop(
    egress: &Egress,
    proxy: &ProxyEndpoint,
    resolver: &Arc<dyn Resolve>,
    url: &reqwest::Url,
    timeout_ms: u64,
    max_bytes: usize,
) -> Result<Hop, CoreError> {
    let host = url
        .host_str()
        .ok_or_else(|| {
            CoreError::Fetch(FetchError::MissingHost {
                context: "NIP-05 url",
            })
        })?
        .to_owned();
    let port = target_port(url);

    let setup = async {
        let addresses = resolve_checked(resolver, &host).await?;
        let mut last_refusal: Option<FetchError> = None;

        for address in addresses {
            match open_tunnel(egress, proxy, &host, address, port).await {
                Ok(tunnel) => return Ok(tunnel),
                // v3 fails the whole tunnel when the proxy cannot be reached; only a refused
                // CONNECT moves on to the next checked address
                // (`origin/main:src/utils/pinned-proxy-agent.ts:113-150`).
                Err(TunnelFailure::Unreachable(error)) => return Err(CoreError::Fetch(error)),
                Err(TunnelFailure::Refused(error)) => last_refusal = Some(error),
            }
        }

        Err(CoreError::Fetch(last_refusal.unwrap_or_else(|| {
            FetchError::NoAddress { host: host.clone() }
        })))
    };

    let tunnel = match tokio::time::timeout(egress.setup_timeout, setup).await {
        Ok(tunnel) => tunnel?,
        Err(_) => {
            return Err(CoreError::Fetch(FetchError::SetupTimeout {
                host,
                proxy: proxy.host_port(),
            }));
        }
    };

    let exchange = async {
        let name = ServerName::try_from(host.clone()).map_err(|source| {
            CoreError::Fetch(FetchError::HostName {
                host: host.clone(),
                source: Box::new(source),
            })
        })?;
        let tls = TlsConnector::from(Arc::clone(&egress.tls))
            .connect(name, tunnel)
            .await
            .map_err(|source| {
                CoreError::Fetch(FetchError::Transport {
                    source: Box::new(source),
                })
            })?;

        request(tls, url, max_bytes).await
    };

    match tokio::time::timeout(Duration::from_millis(timeout_ms), exchange).await {
        Ok(hop) => hop,
        Err(_) => Err(CoreError::Fetch(FetchError::Timeout {
            url: url.to_string(),
            timeout_ms,
        })),
    }
}

/// Whether one tunnel attempt failed because the proxy is unreachable, or because it refused
/// the CONNECT.
enum TunnelFailure {
    Unreachable(FetchError),
    Refused(FetchError),
}

/// Resolves `host` and refuses the hop when **any** address is private
/// (`origin/main:src/utils/safe-lookup.ts:61-63`), unlike
/// [`crate::http::GuardedResolver`]'s filter-then-connect.
async fn resolve_checked(
    resolver: &Arc<dyn Resolve>,
    host: &str,
) -> Result<Vec<IpAddr>, CoreError> {
    let private = || {
        CoreError::Fetch(FetchError::PrivateTarget {
            host: host.to_owned(),
        })
    };

    if let Ok(address) = host.parse::<IpAddr>() {
        return if crate::http::is_public_address(address) {
            Ok(vec![address])
        } else {
            Err(private())
        };
    }

    let name = host.parse::<Name>().map_err(|source| {
        CoreError::Fetch(FetchError::HostName {
            host: host.to_owned(),
            source: Box::new(source),
        })
    })?;
    let resolved = resolver
        .resolve(name)
        .await
        .map_err(|source| CoreError::Fetch(FetchError::Transport { source }))?;
    let mut addresses = Vec::new();

    for address in resolved {
        if !crate::http::is_public_address(address.ip()) {
            return Err(private());
        }
        addresses.push(address.ip());
    }

    Ok(addresses)
}

/// Opens the proxy connection, optionally over TLS, sends the CONNECT and reads the reply head.
async fn open_tunnel(
    egress: &Egress,
    proxy: &ProxyEndpoint,
    host: &str,
    address: IpAddr,
    port: u16,
) -> Result<Box<dyn TunnelIo>, TunnelFailure> {
    let unreachable = |source: Box<dyn std::error::Error + Send + Sync>| {
        TunnelFailure::Unreachable(FetchError::ProxyUnreachable {
            proxy: proxy.host_port(),
            host: host.to_owned(),
            source,
        })
    };
    let refused = |reason: ProxyRefusal| {
        TunnelFailure::Refused(FetchError::ProxyRefused {
            proxy: proxy.host_port(),
            host: host.to_owned(),
            reason,
        })
    };

    let socket = TcpStream::connect((proxy.host.as_str(), proxy.port))
        .await
        .map_err(|error| unreachable(Box::new(error)))?;

    let mut stream: Box<dyn TunnelIo> = if proxy.scheme == "https" {
        let name = ServerName::try_from(proxy.host.clone())
            .map_err(|error| unreachable(Box::new(error)))?;
        let tls = TlsConnector::from(Arc::clone(&egress.tls))
            .connect(name, socket)
            .await
            .map_err(|error| unreachable(Box::new(error)))?;
        Box::new(tls)
    } else {
        Box::new(socket)
    };

    stream
        .write_all(&proxy.connect_request(&authority(address, port)))
        .await
        .map_err(|error| refused(ProxyRefusal::Io(error)))?;

    let head = match read_head(&mut stream).await {
        Ok(head) => head,
        Err(HeadError::TooLarge) => return Err(refused(ProxyRefusal::ResponseTooLarge)),
        Err(HeadError::Closed) => return Err(refused(ProxyRefusal::ConnectionClosed)),
        Err(HeadError::Io(error)) => return Err(refused(ProxyRefusal::Io(error))),
    };

    let head = String::from_utf8_lossy(&head);
    let status_line = head.split("\r\n").next().unwrap_or_default();

    match parse_status(status_line) {
        Some(status) if (200..300).contains(&status) => Ok(stream),
        _ => {
            let reason = if status_line.is_empty() {
                ProxyRefusal::MissingStatusLine
            } else {
                ProxyRefusal::StatusLine {
                    line: status_line.chars().take(100).collect(),
                }
            };
            Err(refused(reason))
        }
    }
}

/// The reply head, without its terminator, capped at [`MAX_RESPONSE_HEAD_BYTES`] measured
/// without the terminator so the same reply is accepted however it is split (`:190-199`).
enum HeadError {
    TooLarge,
    Closed,
    Io(std::io::Error),
}

// shortcut: one byte per socket read, so an over-read can never swallow the first TLS
// byte; upgrade when a CONNECT reply's head has to be read on a hot path, where the
// at-most-8-KiB of syscalls per reply matters.
async fn read_head(stream: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>, HeadError> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];

    loop {
        if head.ends_with(HEAD_TERMINATOR) {
            head.truncate(head.len() - HEAD_TERMINATOR.len());
            if head.len() > MAX_RESPONSE_HEAD_BYTES {
                return Err(HeadError::TooLarge);
            }
            return Ok(head);
        }

        // No terminator after this many bytes cannot become a head of at most the cap.
        if head.len() > MAX_RESPONSE_HEAD_BYTES + HEAD_TERMINATOR.len() - 1 {
            return Err(HeadError::TooLarge);
        }

        match stream.read(&mut byte).await {
            Ok(0) => return Err(HeadError::Closed),
            Ok(_) => head.push(byte[0]),
            Err(error) => return Err(HeadError::Io(error)),
        }
    }
}

fn parse_status(status_line: &str) -> Option<u16> {
    let mut parts = status_line.split(' ');
    let version = parts.next()?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return None;
    }
    let code = parts.next()?;
    if code.len() != 3 {
        return None;
    }

    code.parse().ok()
}

/// One `GET <path?query>` inside the tunnel: `Host` and `Accept`, nothing else
/// (`origin/main:src/utils/nip05.ts:193-202`).
async fn request<T>(stream: T, url: &reqwest::Url, max_bytes: usize) -> Result<Hop, CoreError>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|source| {
            CoreError::Fetch(FetchError::Stage {
                stage: "NIP-05 tunnel handshake",
                source: Box::new(source),
            })
        })?;
    let connection = tokio::spawn(connection);

    let mut target = url.path().to_owned();
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }

    let request = hyper::Request::builder()
        .method(hyper::Method::GET)
        .uri(&target)
        .header(hyper::header::HOST, host_header(url))
        .header(hyper::header::ACCEPT, "application/json")
        .body(Empty::<hyper::body::Bytes>::new())
        .map_err(|source| {
            CoreError::Fetch(FetchError::Stage {
                stage: "NIP-05 request",
                source: Box::new(source),
            })
        })?;

    let response = sender.send_request(request).await.map_err(|source| {
        CoreError::Fetch(FetchError::Stage {
            stage: "NIP-05 tunnel request",
            source: Box::new(source),
        })
    })?;
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(hyper::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    let mut body = response.into_body();
    let mut bytes = Vec::new();

    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|source| {
            CoreError::Fetch(FetchError::Stage {
                stage: "NIP-05 tunnel response",
                source: Box::new(source),
            })
        })?;

        if let Some(chunk) = frame.data_ref() {
            if bytes.len() + chunk.len() > max_bytes {
                return Err(CoreError::Fetch(crate::http::body_over_cap(max_bytes)));
            }

            bytes.extend_from_slice(chunk);
        }
    }

    drop(connection);

    Ok(Hop {
        status,
        location,
        body: bytes,
    })
}

fn host_header(url: &reqwest::Url) -> String {
    let host = url.host_str().unwrap_or_default();

    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

trait TunnelIo: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> TunnelIo for T {}
