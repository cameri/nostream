//! The background workers. Mirrors the capture's cluster primary and its worker types
//! (`src/app/app.ts:140-186`, `src/index.ts:11-27`): the maintenance pass and one DVM
//! orchestrator per configured worker run under [`Supervisor`], and the Tor task holds the
//! control connection that keeps the hidden service up until the drain.

use nostream_core::lifecycle::ShutdownState;
use nostream_services::ServiceContext;
use nostream_services::scheduler::{Supervisor, supervisor_drain_deadline_from_env};
use nostream_services::tor::{HiddenServiceOutcome, TorConfig, ensure_hidden_service};
use nostream_services::workers::{dvm_orchestrator, maintenance, membership_list};

use crate::error::DaemonError;

/// Starts the registered workers and returns when the supervisor drains, or earlier if every
/// worker has finished on its own (every registered kind loops until the drain).
///
/// Registered: one maintenance worker, one membership-list reconciler, and one DVM orchestrator
/// per `dvm.workers[i]`. The membership-list reconciler signs the kind-13534 list a keyless
/// `--mcp-stdio` sidecar wrote but could not publish. The relay-monitor worker is issue #865's
/// and is not registered here.
pub async fn spawn_workers(
    context: ServiceContext,
    shutdown: ShutdownState,
) -> Result<(), DaemonError> {
    let supervisor = build_workers(&context, shutdown)?;

    tracing::info!(workers = supervisor.len(), "workers registered");

    supervisor
        .run()
        .await
        .map_err(|error| DaemonError::Setup(format!("supervisor: {error}")))
}

/// The supervisor [`spawn_workers`] runs: one maintenance worker, one membership-list
/// reconciler and one DVM orchestrator per configured worker.
fn build_workers(
    context: &ServiceContext,
    shutdown: ShutdownState,
) -> Result<Supervisor, DaemonError> {
    let mut supervisor =
        Supervisor::new(shutdown).with_drain_deadline(supervisor_drain_deadline_from_env());

    let (_, maintenance_spec) = maintenance::maintenance_worker(context)
        .map_err(|error| worker_setup("maintenance worker", error))?;
    supervisor.register(maintenance_spec);

    supervisor.register(membership_list::membership_list_worker(context));

    for spec in dvm_orchestrator::dvm_specs(context)
        .map_err(|error| worker_setup("dvm orchestrator", error))?
    {
        supervisor.register(spec);
    }

    Ok(supervisor)
}

/// A worker that cannot be built is reported where it happens: `serve` only joins the task
/// after a drain, so without this the operator would see the failure after SIGINT.
fn worker_setup(role: &str, error: nostream_services::ServicesError) -> DaemonError {
    let error = DaemonError::Setup(format!("{role}: {error}"));
    tracing::error!(%error, "a background worker could not be built");

    error
}

/// One Tor bootstrap attempt, holding the control connection until the drain.
///
/// A missing `TOR_HOST`, an unreachable control port and a refused `ADD_ONION` all log
/// `Tor hidden service: disabled`; the capture never fails startup on Tor
/// (`src/app/app.ts:204-212`).
///
/// The task does not return after the bootstrap: `ADD_ONION` is sent without `Flags=Detach`,
/// so Tor removes the service the moment the control connection closes. The connection is
/// held until the drain begins and `QUIT`ed then, best effort and bounded.
///
/// The attempt itself is abandoned when the drain begins: the control-port read has no
/// timeout of its own, and `serve` joins this task after the drain, so a port that accepts
/// and never answers would otherwise hold the process open past SIGINT.
pub async fn spawn_tor(
    context: ServiceContext,
    shutdown: ShutdownState,
    relay_port: u16,
) -> Result<(), DaemonError> {
    let config = TorConfig::from_env(&context.config_dir, relay_port);

    let bootstrap = tokio::select! {
        bootstrap = ensure_hidden_service(&config) => bootstrap,
        _ = shutdown.wait_for_drain() => {
            tracing::debug!("Tor bootstrap abandoned; the drain began");
            tracing::info!("Tor hidden service: disabled");
            return Ok(());
        }
    };

    match bootstrap.outcome() {
        HiddenServiceOutcome::Enabled { service_id, port } => {
            tracing::info!("Tor hidden service: {service_id}:{port}");
        }
        HiddenServiceOutcome::Disabled => {
            tracing::info!("Tor hidden service: disabled");
        }
    }

    shutdown.wait_for_drain().await;
    bootstrap.shutdown().await;

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn spawn_workers_registers_the_membership_list_reconciler() {
        let context = nostream_services::testing::context(nostream_services::testing::settings());
        let supervisor = build_workers(&context, ShutdownState::new()).expect("the workers build");
        let names = supervisor.worker_names();

        assert!(
            names.contains(&"membership-list"),
            "the membership-list reconciler is registered: {names:?}"
        );
        assert!(
            names.contains(&"maintenance"),
            "the maintenance worker is registered: {names:?}"
        );
        assert_eq!(names.len(), 2, "no DVM worker is configured: {names:?}");
    }
}
