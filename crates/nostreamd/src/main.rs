//! `nostreamd` — the relay daemon entry point.
//!
//! `anyhow` is used at this binary boundary only; the library carries the typed errors.

use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use nostream_config::SettingsPaths;
use nostream_core::clock::SystemClock;
use nostream_core::lifecycle::{ShutdownState, drain_timeout};
use nostream_core::nip05::Nip05Fetch;
use nostream_core::random::SystemRandom;
use nostream_core::relay_key::RelayKeySource;
use nostream_core::wot::WotGraph;
use nostream_relay::{Relay, relay::RelayConfig};
use nostream_services::services::wot_graph_service::WotGraphService;
use nostream_services::{HttpClient, ReqwestClient, ServiceContext};
use nostreamd::{DaemonError, settings_gate, telemetry};

#[derive(Debug, Parser)]
#[command(name = "nostreamd", about = "The nostream relay daemon")]
struct Cli {
    /// The configuration directory (overrides NOSTR_CONFIG_DIR).
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,

    /// The store root: the LMDB backend keeps its store at `<DIR>/lmdb`, the layout
    /// `nostream-cli --data-dir` and `migrate pg-to-lmdb --target` use. Required when
    /// `eventStore.backend` is `lmdb`; the Postgres backend reads `DB_*` and ignores it.
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,

    /// The directory the admin console is served from: it holds `admin/dashboard.html` and the
    /// console's files in `admin/assets/`. Defaults to `<cwd>/resources`, beside the shipped
    /// defaults. With `admin.enabled: true` the daemon refuses to start when either is missing
    /// there, naming the missing path.
    #[arg(long, value_name = "DIR")]
    console_root: Option<PathBuf>,

    /// Validate the effective settings and exit.
    #[arg(long)]
    check: bool,

    /// Override the listen port (otherwise PORT, then RELAY_PORT, then 8008, mirroring
    /// `src/app/worker.ts:32`).
    #[arg(long)]
    listen_port: Option<u16>,

    /// Override the log level (info, debug, warn, error).
    ///
    /// In `--mcp-stdio` mode the MCP SDK's (`rmcp`) debug/trace lines are suppressed, whatever
    /// set the level, so a request's arguments never reach the log; nostream's own debug lines
    /// are unaffected.
    #[arg(long)]
    log_level: Option<String>,

    /// Serve the admin MCP server on stdin/stdout and exit when stdin closes. Binds no socket.
    ///
    /// Every call is decided by a scoped token document, delivered either by a regular file
    /// (`--admin-token-file <path>`, re-read on every call, so deleting or rewriting it revokes
    /// or narrows the credential) or on an inherited descriptor
    /// (`--admin-token-fd <n>`, read once at start and valid for the life of the process).
    /// Exactly one of the two is required. Either way the target must be a regular file that
    /// carries no group or other permission — 0600 is the usual mode; a 0644 file refuses the
    /// start — and at most 4 KiB.
    ///
    /// The document is `{"scopes": ["write"]}`; a document with no scopes grants the read tools
    /// (`settings_get`, `list_events`, `get_event`, `relay_status`, `user_get`, `invoices_list`,
    /// `invoices_get`, `reports_list` and `maintenance_last_run`), and the "write" scope adds
    /// `settings_set`, `delete_event`, `reports_action`, `user_admin` and `maintenance_run`.
    /// An unknown scope refuses to start, naming it. The mode also needs `admin.enabled: true` in
    /// the settings.
    ///
    /// NOSTREAM_ADMIN_TOKEN is retired: a console session token does not authenticate this mode,
    /// and setting the variable makes the mode refuse to start.
    #[arg(long)]
    mcp_stdio: bool,

    /// The token document the MCP mode reads, on every call. A regular file of at most 4 KiB that
    /// carries no group or other permission (0600 is the usual mode) or the mode refuses to
    /// start; deleting or rewriting the file is the revocation.
    #[arg(
        long,
        value_name = "PATH",
        requires = "mcp_stdio",
        conflicts_with = "admin_token_fd"
    )]
    admin_token_file: Option<PathBuf>,

    /// The same token document on an inherited descriptor (conventionally 3), read once at
    /// start: the credential then lives as long as the process. The descriptor's target is held
    /// to the same rule as `--admin-token-file`: a regular file of at most 4 KiB with no group or
    /// other permission.
    #[arg(
        long,
        value_name = "N",
        requires = "mcp_stdio",
        conflicts_with = "admin_token_file"
    )]
    admin_token_fd: Option<i32>,
}

fn main() -> ExitCode {
    match process() {
        Ok(code) => code,
        Err(error) => report_error(&error, &mut |line| eprintln!("{line}")),
    }
}

/// Emits a process error line and returns the exit code the daemon contract gives it.
fn report_error(error: &anyhow::Error, emit: &mut impl FnMut(&str)) -> ExitCode {
    if let Some(daemon_error) = error.downcast_ref::<DaemonError>() {
        match daemon_error {
            DaemonError::InvalidSettings { count } => {
                emit(&format!("settings invalid: {count} issues"));
                return ExitCode::from(2);
            }
            DaemonError::NotImplemented { module } => {
                emit(&format!("not implemented in Phase 1 (job 005): {module}"));
                return ExitCode::from(1);
            }
            other => {
                emit(&format!("{other}"));
                return ExitCode::from(1);
            }
        }
    }
    emit(&format!("{error}"));
    ExitCode::from(1)
}

fn process() -> anyhow::Result<ExitCode> {
    let cli = Cli::parse();
    let outcome = run(cli);
    telemetry::flush();
    Ok(outcome?)
}

fn run(cli: Cli) -> Result<ExitCode, DaemonError> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let paths = match &cli.config_dir {
        Some(dir) => SettingsPaths::from_config_dir(&cwd, dir),
        None => SettingsPaths::resolve(&cwd),
    };

    let outcome =
        nostream_config::load(&paths).map_err(|error| DaemonError::Setup(error.to_string()))?;
    settings_gate::apply_settings_gate(&outcome, cli.check)?;
    if cli.check {
        return Ok(ExitCode::SUCCESS);
    }

    let settings = outcome.settings;

    // R9's payments refusal belongs to the relay path only, and is checked below, after the
    // `--mcp-stdio` branch returns: the stdio door serves no payments, and D19 retired `SECRET`
    // as a prerequisite for it, so a payment-enabled instance without one can still open it.

    let writer = if cli.mcp_stdio {
        telemetry::LogWriter::Stderr
    } else {
        telemetry::LogWriter::Stdout
    };
    telemetry::init(
        &settings,
        telemetry::resolve_filter(cli.log_level.as_deref()),
        writer,
    )
    .map_err(|error| DaemonError::Setup(error.to_string()))?;

    let config_dir = paths.config_base_dir;

    // R17: the MCP mode serves stdin/stdout and returns; it binds no socket, so
    // `--listen-port` is not read on this path. It opens the same store the relay door does.
    let port = cli
        .listen_port
        .or_else(|| {
            std::env::var("PORT")
                .ok()
                .and_then(|value| value.parse().ok())
        })
        .or_else(|| {
            std::env::var("RELAY_PORT")
                .ok()
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(8008u16);
    let listen = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));

    // R4: `WORKER_COUNT`, then `workers.count`, then the CPU count.
    let worker_threads = nostream_services::scheduler::resolve_worker_count(
        std::env::var("WORKER_COUNT").ok().as_deref(),
        settings
            .workers
            .as_ref()
            .map(|workers| workers.count)
            .unwrap_or(0),
    );

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .enable_all()
        .build()
        .map_err(|error| DaemonError::Setup(format!("tokio runtime: {error}")))?;

    if cli.mcp_stdio {
        // R26, R27: the credential is resolved before the pipe is served, so a retired variable
        // or a document this door cannot accept fails the start rather than every call.
        let credential = nostreamd::mcp_stdio::resolve_credential(
            cli.admin_token_file.as_deref(),
            cli.admin_token_fd,
        )?;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        return runtime.block_on(async move {
            nostreamd::mcp_stdio::serve(
                cwd,
                config_dir,
                credential,
                Arc::new(settings),
                cli.data_dir,
            )
            .await?;
            Ok(ExitCode::SUCCESS)
        });
    }

    // R9: payments cannot be enabled without a usable `SECRET`. This is the capture's one
    // startup refusal (`src/app/app.ts:86-94`) and it exits 1, not `InvalidSettings`' 2. It is
    // checked here, after the stdio mode has returned, because that door serves no payments.
    if payments_enabled(&settings) && secret_missing() {
        return Err(DaemonError::MissingSecret);
    }

    // #1330: the console is checked before the listener binds, so a misplaced console refuses
    // the start, naming the file, instead of answering 500 for the page once a browser asks.
    let console_root = cli.console_root.unwrap_or_else(|| cwd.join("resources"));
    if admin_enabled(&settings) {
        nostreamd::admin_http::check_console_root(&console_root)?;
    }

    let data_dir = cli.data_dir;
    runtime.block_on(async move {
        serve(listen, settings, config_dir, data_dir, port, console_root).await
    })
}

fn payments_enabled(settings: &nostream_config::Settings) -> bool {
    settings
        .payments
        .as_ref()
        .is_some_and(|payments| payments.enabled)
}

fn admin_enabled(settings: &nostream_config::Settings) -> bool {
    settings.admin.as_ref().is_some_and(|admin| admin.enabled)
}

fn secret_missing() -> bool {
    !matches!(
        std::env::var("SECRET"),
        Ok(secret) if !secret.is_empty() && secret != "changeme"
    )
}

async fn serve(
    listen: SocketAddr,
    settings: nostream_config::Settings,
    config_dir: PathBuf,
    data_dir: Option<PathBuf>,
    port: u16,
    console_root: PathBuf,
) -> Result<ExitCode, DaemonError> {
    let acceptor = nostreamd::Acceptor::bind(listen).await?;
    let shutdown = ShutdownState::new();

    let settings = Arc::new(settings);

    // R3: the backend is resolved once, logged, and shared by every worker.
    let backend = nostream_storage::event_store::resolved_backend(&settings, false)
        .map_err(|error| DaemonError::Setup(format!("event store backend: {error}")))?;
    tracing::info!(backend = ?backend, "event store backend resolved");

    // The two bounds are the operator's; `from_settings` is where they are read.
    let mut relay_config = RelayConfig::from_settings(&settings);
    // The drain deadline is the operator's, as are the two port-only NIP-77 read-budget
    // bounds, which stay out of the shared settings document so a Rust rollback cannot
    // reject settings saved with them (#1689).
    relay_config.drain_timeout = drain_timeout();
    if let Ok(raw) = std::env::var("NIP77_MAX_CONCURRENT_READS") {
        match raw.parse::<usize>() {
            Ok(value)
                if value > 0
                    && value <= nostream_relay::reconciliation_budget::MAX_CONCURRENT_READS =>
            {
                relay_config.nip77_max_concurrent_reads = value;
            }
            _ => tracing::warn!(
                value = %raw,
                "ignoring NIP77_MAX_CONCURRENT_READS; expected a positive semaphore count"
            ),
        }
    }
    if let Ok(raw) = std::env::var("NIP77_MAX_READ_DURATION_MS") {
        match raw.parse::<u64>() {
            Ok(value)
                if value > 0
                    && value <= nostream_relay::reconciliation_budget::MAX_READ_DURATION_MS =>
            {
                relay_config.nip77_max_read_duration = Duration::from_millis(value);
            }
            _ => tracing::warn!(
                value = %raw,
                "ignoring NIP77_MAX_READ_DURATION_MS; expected a positive millisecond count"
            ),
        }
    }

    // #1206: one opened backend; the relay and the services take their bundles from it.
    let repositories = nostreamd::stores::open(backend, &settings, data_dir.as_deref(), &|key| {
        std::env::var(key).ok()
    })
    .await?;
    tracing::info!(backend = ?backend, "event store opened");
    let service_stores = Arc::new(nostream_services::ServiceStores::from(&repositories));
    let wot: Arc<dyn WotGraph> = Arc::new(WotGraphService::new(
        Arc::clone(&settings),
        Arc::clone(&service_stores.events),
    ));
    let relay_keys = RelayKeySource::from_env();
    // The relay's identity, resolved once where the environment is read and handed to the
    // published document: the door reports it and never derives one of its own.
    let relay_public_key = relay_keys.try_public_key(&settings.info.relay_url);

    let relay = Relay::new(
        (*settings).clone(),
        Arc::new(nostream_relay::handlers::Stores::from(&repositories)),
        wot,
        Arc::new(SystemClock),
        relay_keys.clone(),
        Arc::new(SystemRandom),
        relay_config,
    );

    // The NIP-05 proxy mode is read once, with the same environment lookup the stores use:
    // `pin` is the only mode that honours `HTTPS_PROXY` (ADR 0023, D3).
    let nip05_proxy =
        nostream_services::nip05_egress::resolve_proxy(settings.nip05.as_ref(), &|key| {
            std::env::var(key).ok()
        });
    let client = Arc::new(
        ReqwestClient::with_nip05_proxy(
            Arc::new(nostream_services::http::SystemResolver),
            nip05_proxy,
        )
        .map_err(|error| DaemonError::Setup(error.to_string()))?,
    );
    let http: Arc<dyn HttpClient> = client.clone();
    let fetch: Arc<dyn Nip05Fetch> = client;
    let context = ServiceContext {
        settings: Arc::clone(&settings),
        clock: Arc::new(SystemClock),
        random: Arc::new(SystemRandom),
        keys: Arc::new(relay_keys),
        stores: Arc::clone(&service_stores),
        hub: relay.hub(),
        http: Arc::clone(&http),
        fetch: Arc::clone(&fetch),
        config_dir: config_dir.clone(),
    };

    // R8: one `relay.restarted` row per process. A failure is logged, never fatal.
    if let Err(error) =
        nostream_services::services::operator_notification_service::enqueue_relay_restarted(
            &service_stores,
            env!("CARGO_PKG_VERSION"),
            port,
        )
        .await
    {
        match error {
            nostream_storage::StorageError::NotImplemented { module } => tracing::warn!(
                module,
                "the notification outbox is not wired; the relay.restarted notification was not enqueued"
            ),
            error => {
                tracing::warn!(error = %error, "unable to enqueue the relay.restarted notification");
            }
        }
    }

    // R12: the admin surface is composed from the pieces this function already built — the
    // same `Arc<ServiceStores>`, the same HTTP and NIP-05 seams, `SECRET` as a value.
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let admin_paths = SettingsPaths::from_config_dir(&cwd, config_dir.clone());
    // R9: the scrape endpoint's switch and token are read once, here, before the `Arc<Relay>`
    // moves into the accept task; what `compose` receives is the resolved state, never the
    // environment.
    let metrics = nostreamd::admin_http::prometheus_metrics_from_env(
        Arc::clone(relay.metrics()),
        Arc::clone(relay.connection_cap()),
    );
    let (admin_state, admin_router) = nostreamd::admin_http::compose(
        admin_paths,
        console_root,
        Arc::clone(&service_stores),
        Arc::clone(&http),
        Arc::clone(&fetch),
        metrics,
    )?;
    nostreamd::admin_http::warn_when_the_surface_has_no_secret(&admin_state);

    tracing::info!(at = %acceptor.local_addr(), "the acceptor is listening");

    // R7: the status writer's handle on the cap is taken before the `Arc<Relay>` moves into
    // the accept task.
    let status_connections = Arc::clone(relay.connection_cap());
    let connection_shutdown = shutdown.clone();
    let nip77_available = nostream_relay::nip77::is_nip77_active(&settings)
        && relay.reconciliation_budget().max_concurrent() > 0;
    let http_fallback = nostreamd::admin_http::AdminHttp::new(
        admin_router,
        Arc::clone(&admin_state),
        Arc::clone(&settings),
        relay_public_key,
        nip77_available,
    );
    let accept_task =
        tokio::spawn(acceptor.run_with_http(relay, http_fallback, connection_shutdown));

    let heartbeat_state = Arc::clone(&admin_state);
    let heartbeat_shutdown = shutdown.clone();
    let heartbeat_task = tokio::spawn(async move {
        nostreamd::admin_http::publish_heartbeats(heartbeat_state, heartbeat_shutdown).await
    });

    let status_state = Arc::clone(&admin_state);
    let status_shutdown = shutdown.clone();
    let status_task = tokio::spawn(async move {
        nostreamd::admin_http::publish_status(
            status_state,
            status_connections,
            relay_public_key,
            status_shutdown,
        )
        .await
    });

    let workers_context = context.clone();
    let workers_shutdown = shutdown.clone();
    let workers_task = tokio::spawn(async move {
        nostreamd::workers::spawn_workers(workers_context, workers_shutdown).await
    });

    let tor_context = context.clone();
    let tor_shutdown = shutdown.clone();
    let tor_task = tokio::spawn(async move {
        nostreamd::workers::spawn_tor(tor_context, tor_shutdown, port).await
    });

    wait_for_signal().await;
    tracing::info!("signal received; draining");

    shutdown.begin_draining();
    let accept_result = accept_task
        .await
        .map_err(|error| DaemonError::Setup(format!("acceptor task: {error}")));
    let workers_result = workers_task
        .await
        .map_err(|error| DaemonError::Setup(format!("workers task: {error}")))
        .and_then(std::convert::identity);
    let tor_result = tor_task
        .await
        .map_err(|error| DaemonError::Setup(format!("tor task: {error}")))
        .and_then(std::convert::identity);
    let heartbeat_result = heartbeat_task
        .await
        .map_err(|error| DaemonError::Setup(format!("heartbeat task: {error}")));
    let status_result = status_task
        .await
        .map_err(|error| DaemonError::Setup(format!("status task: {error}")));
    for (name, result) in [
        ("acceptor", accept_result),
        ("workers", workers_result),
        ("tor", tor_result),
        ("heartbeats", heartbeat_result),
        ("status", status_result),
    ] {
        if let Err(error) = result {
            tracing::warn!(task = name, error = %error, "background task ended with an error");
        }
    }

    tracing::info!("drained; exiting");
    Ok(ExitCode::SUCCESS)
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        // A failing signal registration is a process setup failure, not a runtime event:
        // warn and fall back to a plain ctrl-c wait so the daemon still drains.
        let sigint = signal(SignalKind::interrupt());
        let sigterm = signal(SignalKind::terminate());
        if let (Ok(mut sigint), Ok(mut sigterm)) = (sigint, sigterm) {
            tokio::select! {
                _ = sigint.recv() => {}
                _ = sigterm.recv() => {}
            }
            return;
        }
        tracing::warn!("signal registration failed; falling back to ctrl-c");
        let _ = tokio::signal::ctrl_c().await;
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn report(error: anyhow::Error) -> (ExitCode, String) {
        let mut output = String::new();
        let exit = report_error(&error, &mut |line| {
            output.push_str(line);
            output.push('\n');
        });
        (exit, output)
    }

    #[test]
    fn report_error_keeps_the_daemon_exit_and_message_contract() {
        let (exit, output) = report(anyhow::Error::new(DaemonError::InvalidSettings {
            count: 3,
        }));
        assert_eq!(exit, ExitCode::from(2));
        assert_eq!(output, "settings invalid: 3 issues\n");

        let (exit, output) = report(anyhow::Error::new(DaemonError::NotImplemented {
            module: "m",
        }));
        assert_eq!(exit, ExitCode::from(1));
        assert_eq!(output, "not implemented in Phase 1 (job 005): m\n");

        let (exit, output) = report(anyhow::Error::new(DaemonError::Setup("boom".to_owned())));
        assert_eq!(exit, ExitCode::from(1));
        assert_eq!(output, "daemon setup failed: boom\n");

        let (exit, output) = report(anyhow::anyhow!("plain failure"));
        assert_eq!(exit, ExitCode::from(1));
        assert_eq!(output, "plain failure\n");
    }
}
