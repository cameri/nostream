//! `--mcp-stdio`: the admin MCP server on stdin/stdout, in a process of its own.
//!
//! It composes an [`AdminState`](nostream_admin::AdminState) of its own over the same config
//! directory rather than sharing the console's: `--mcp-stdio` returns before the daemon's
//! `serve` loop would start, so the two modes are alternatives, and running both against one
//! directory is outside ADR 0012 D9 — the audit file and the settings write each assume one
//! writer per configuration (D18).
//!
//! The mode binds **no socket** — `nostreamd` stays the crate that binds, and this mode is not
//! one of its listeners (D13). It opens **the same store the relay door opens**, through
//! [`crate::stores::open`] with the same settings and `--data-dir` (#1206), so the store-backed
//! tools read and write real rows. The two doors hold independent handles in two processes, not
//! one shared value (D7, D18). On LMDB that makes this mode the second process ADR 0012 D9 named:
//! the search-index check is serialised between them by the store's file lock, and the record's
//! remaining rule — a rebuild must not overlap another process's writes — holds for two processes
//! of one version, because the first to open makes the marker current.
//!
//! The credential is this mode's own and comes from its two flags, never the environment: the
//! variable that used to carry a console session token is retired, and a mode started with it
//! refuses to run rather than quietly ignoring it (R26, D19). The server takes the credential as
//! a value and re-reads a file-delivered document on every call, so a rewrite or a deletion is
//! the revocation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nostream_config::SettingsPaths;
use nostream_core::nip05::Nip05Fetch;
use nostream_mcp::Credential;
use nostream_services::HttpClient;
use rmcp::ServiceExt;
use rmcp::model::Implementation;

use crate::DaemonError;

/// The variable that carried a console session token to this mode, until it was retired (R26).
pub const RETIRED_TOKEN_ENV: &str = "NOSTREAM_ADMIN_TOKEN";

/// The credential the mode's flags name (R27): exactly one of the two, and never the environment.
///
/// Every refusal here happens before the pipe is served, so a half-migrated deployment fails to
/// start with the fix named instead of answering `Unauthorized` to every call.
pub fn resolve_credential(file: Option<&Path>, fd: Option<i32>) -> Result<Credential, DaemonError> {
    if std::env::var_os(RETIRED_TOKEN_ENV).is_some() {
        return Err(DaemonError::Setup(format!(
            "{RETIRED_TOKEN_ENV} is retired: a console session token does not authenticate \
             --mcp-stdio. Start the mode with --admin-token-file <path> (a regular file with no \
             group or other permission, 0600 being the usual mode) or --admin-token-fd <n>."
        )));
    }
    match (file, fd) {
        (Some(path), None) => Credential::from_file(path).map_err(start_up),
        (None, Some(fd)) => Credential::from_descriptor(fd).map_err(start_up),
        (None, None) => Err(DaemonError::Setup(
            "--mcp-stdio needs a credential: pass --admin-token-file <path> or \
             --admin-token-fd <n>"
                .to_owned(),
        )),
        (Some(_), Some(_)) => Err(DaemonError::Setup(
            "--mcp-stdio takes one credential, not two: pass --admin-token-file <path> or \
             --admin-token-fd <n>"
                .to_owned(),
        )),
    }
}

fn start_up(error: nostream_mcp::McpError) -> DaemonError {
    DaemonError::Setup(error.to_string())
}

/// Serves the MCP server on stdin/stdout until the peer closes stdin, then returns.
pub async fn serve(
    cwd: PathBuf,
    config_dir: PathBuf,
    credential: Credential,
    settings: Arc<nostream_config::Settings>,
    data_dir: Option<PathBuf>,
) -> Result<(), DaemonError> {
    // The same store the relay door opens (#1206): the tools read and write real rows.
    let backend = nostream_storage::event_store::resolved_backend(&settings, false)
        .map_err(|error| DaemonError::Setup(format!("event store backend: {error}")))?;
    let repositories = crate::stores::open(backend, &settings, data_dir.as_deref(), &|key| {
        std::env::var(key).ok()
    })
    .await?;
    let stores = Arc::new(nostream_services::ServiceStores::from(&repositories));
    let nip05_proxy =
        nostream_services::nip05_egress::resolve_proxy(settings.nip05.as_ref(), &|key| {
            std::env::var(key).ok()
        });
    let client = Arc::new(
        nostream_services::ReqwestClient::with_nip05_proxy(
            Arc::new(nostream_services::http::SystemResolver),
            nip05_proxy,
        )
        .map_err(|error| DaemonError::Setup(error.to_string()))?,
    );
    let http: Arc<dyn HttpClient> = client.clone();
    let fetch: Arc<dyn Nip05Fetch> = client;
    let paths = SettingsPaths::from_config_dir(&cwd, config_dir);
    // This mode serves no HTTP, so there is no scrape endpoint to expose: `None` is the
    // switch's off state and not a fallback (ADR 0021, assumption 12).
    let (state, _router) =
        crate::admin_http::compose(paths, cwd.join("resources"), stores, http, fetch, None)?;

    let server = nostream_mcp::AdminMcp::new(
        state,
        credential,
        Implementation::new(nostream_mcp::MCP_SERVER_NAME, env!("CARGO_PKG_VERSION")),
    );

    // The one forced line: it is what tells a reader — and AC5's first case — that the banner
    // went to stderr rather than into the JSON-RPC stream (R18).
    tracing::info!("mcp server on stdio");

    let service = match server.serve(rmcp::transport::stdio()).await {
        Ok(service) => service,
        // A peer that closes stdin before the handshake has gone away without asking for
        // anything: there is nothing left to serve, and that is not a failure (R17).
        Err(rmcp::service::ServerInitializeError::ConnectionClosed(context)) => {
            tracing::info!(%context, "the peer closed stdin before the MCP handshake");
            return Ok(());
        }
        Err(error) => return Err(DaemonError::Setup(format!("mcp stdio: {error}"))),
    };
    service
        .waiting()
        .await
        .map_err(|error| DaemonError::Setup(format!("mcp stdio: {error}")))?;
    Ok(())
}
