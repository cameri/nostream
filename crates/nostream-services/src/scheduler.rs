//! The worker model. Mirrors the capture's cluster primary and its per-worker loops
//! (`src/app/app.ts:140-315`, `src/index.ts:11-27`).
//!
//! One [`Supervisor`] runs every registered worker as its own tokio task, restarts a worker
//! that returns an error or panics after [`DEFAULT_RESTART_DELAY`] (unless a drain has begun),
//! leaves a worker that returns `Ok` finished, and on drain waits at most its deadline before
//! aborting what is left. A worker's error never fails the process. A spec may carry an
//! optional cleanup waiter ([`WorkerSpec::with_cleanup_waiter`]); after the worker tasks have
//! ended or been aborted the drain awaits every registered waiter concurrently up to
//! [`SUPERVISOR_CLEANUP_BUDGET`], so tracked drop cleanup that completes in time is finished
//! before the supervisor returns while a wedged cleanup cannot hold shutdown open or starve
//! another worker's cleanup.

use std::collections::HashMap;
use std::pin::Pin;
use std::time::Duration;

use futures_util::future::join_all;
use nostream_core::lifecycle::{ShutdownState, resolve_drain_timeout};
use tokio::task::{Id, JoinSet};

use crate::error::ServicesError;

/// The delay before a failed worker is restarted (`src/app/app.ts:250-267`).
pub const DEFAULT_RESTART_DELAY: Duration = Duration::from_millis(10_000);

/// How much longer than `WS_DRAIN_TIMEOUT_MS` the supervisor waits (`R5`).
pub const SUPERVISOR_DRAIN_MARGIN: Duration = Duration::from_millis(5_000);

/// How long the drain waits concurrently for tracked drop cleanup after the worker tasks have
/// ended or been aborted. Cleanup that completes in time is awaited; a wedged cleanup (for
/// example a stalled status write) cannot hold the supervisor past this budget or starve
/// another worker's cleanup.
pub const SUPERVISOR_CLEANUP_BUDGET: Duration = Duration::from_secs(5);

/// One worker run's future.
pub type WorkerFuture = Pin<Box<dyn Future<Output = Result<(), ServicesError>> + Send>>;

/// Builds a worker's body. Called again on every restart.
pub type WorkerFactory = Box<dyn Fn(ShutdownState) -> WorkerFuture + Send + Sync>;

/// Waits for one worker's tracked drop cleanup to become idle.
pub type CleanupFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Reports a worker's tracked drop cleanup; the returned future resolves once it is idle.
pub type CleanupWaiter = Box<dyn Fn() -> CleanupFuture + Send + Sync>;

/// One registered worker.
pub struct WorkerSpec {
    /// The name a restart and a drain log line carries.
    pub name: &'static str,
    pub run: WorkerFactory,
    /// Optional waiter for the worker's tracked drop cleanup; `None` when it has none.
    pub cleanup: Option<CleanupWaiter>,
}

impl WorkerSpec {
    /// A worker from its name and body.
    pub fn new(name: &'static str, run: WorkerFactory) -> Self {
        Self {
            name,
            run,
            cleanup: None,
        }
    }

    /// Attaches a waiter the drain awaits concurrently (within its cleanup budget) once the
    /// worker tasks have finished or been aborted.
    pub fn with_cleanup_waiter(mut self, cleanup: CleanupWaiter) -> Self {
        self.cleanup = Some(cleanup);
        self
    }
}

/// The process's worker supervisor.
pub struct Supervisor {
    shutdown: ShutdownState,
    restart_delay: Duration,
    drain_deadline: Duration,
    cleanup_budget: Duration,
    specs: Vec<WorkerSpec>,
}

enum TaskEvent {
    /// A worker's body ended.
    Exited {
        index: usize,
        result: Result<(), ServicesError>,
    },
    /// A failed worker's restart delay elapsed.
    Restart { index: usize },
}

impl Supervisor {
    /// A supervisor over `shutdown` with the capture's delays.
    ///
    /// The drain deadline is [`supervisor_drain_deadline`]'s default; the composition root
    /// applies `WS_DRAIN_TIMEOUT_MS` at the same place the relay's own deadline is resolved
    /// (ADR 0004), so a test or embed cannot inherit the operator's value by accident.
    pub fn new(shutdown: ShutdownState) -> Self {
        Self {
            shutdown,
            restart_delay: DEFAULT_RESTART_DELAY,
            drain_deadline: supervisor_drain_deadline(None),
            cleanup_budget: SUPERVISOR_CLEANUP_BUDGET,
            specs: Vec::new(),
        }
    }

    /// Overrides the restart delay (tests inject a short one).
    pub fn with_restart_delay(mut self, restart_delay: Duration) -> Self {
        self.restart_delay = restart_delay;
        self
    }

    /// Overrides the drain deadline (tests inject a short one).
    pub fn with_drain_deadline(mut self, drain_deadline: Duration) -> Self {
        self.drain_deadline = drain_deadline;
        self
    }

    /// Overrides the cleanup budget (tests inject a short one).
    pub fn with_cleanup_budget(mut self, cleanup_budget: Duration) -> Self {
        self.cleanup_budget = cleanup_budget;
        self
    }

    /// Adds one worker. Called before [`Supervisor::run`].
    pub fn register(&mut self, spec: WorkerSpec) {
        self.specs.push(spec);
    }

    /// How many workers are registered.
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    /// The registered workers' names, in registration order.
    pub fn worker_names(&self) -> Vec<&'static str> {
        self.specs.iter().map(|spec| spec.name).collect()
    }

    /// Whether no worker is registered.
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    /// Runs every worker until the drain, and returns `Ok(())` once they are done.
    pub async fn run(self) -> Result<(), ServicesError> {
        let mut tasks: JoinSet<TaskEvent> = JoinSet::new();
        let mut attempts = vec![0u32; self.specs.len()];
        // A panic surfaces as `Err(JoinError)` with no `TaskEvent`, so the task id is the only
        // way back to the worker it belonged to.
        let mut worker_ids: HashMap<Id, usize> = HashMap::new();

        for index in 0..self.specs.len() {
            spawn_worker(
                &self.specs,
                index,
                &self.shutdown,
                &mut tasks,
                &mut worker_ids,
            );
        }

        loop {
            tokio::select! {
                _ = self.shutdown.wait_for_drain() => break,
                joined = tasks.join_next_with_id() => {
                    let Some(joined) = joined else { break };

                    match joined {
                        Ok((id, TaskEvent::Exited { index, result })) => {
                            worker_ids.remove(&id);

                            if let Err(error) = result {
                                self.schedule_restart(index, &error.to_string(), false, &mut attempts, &mut tasks);
                            }
                        }
                        Ok((_, TaskEvent::Restart { index })) => {
                            if !self.shutdown.is_draining() {
                                spawn_worker(&self.specs, index, &self.shutdown, &mut tasks, &mut worker_ids);
                            }
                        }
                        Err(error) => {
                            let Some(index) = worker_ids.remove(&error.id()) else {
                                tracing::warn!(error = %error, "a supervisor task ended abnormally");
                                continue;
                            };

                            if self.shutdown.is_draining() {
                                continue;
                            }

                            self.schedule_restart(index, &error.to_string(), true, &mut attempts, &mut tasks);
                        }
                    }
                }
            }
        }

        let deadline = tokio::time::sleep(self.drain_deadline);
        tokio::pin!(deadline);

        while !tasks.is_empty() {
            tokio::select! {
                _ = tasks.join_next() => {}
                _ = &mut deadline => {
                    tracing::warn!(
                        remaining = tasks.len(),
                        "terminating workers after the drain deadline"
                    );
                    tasks.abort_all();
                    // Dropping an aborted worker future runs its drop cleanup, so join the
                    // cancelled tasks before waiting on the cleanup waiters below.
                    while tasks.join_next().await.is_some() {}
                    break;
                }
            }
        }

        let cleanup_deadline = tokio::time::Instant::now() + self.cleanup_budget;
        let cleanups = self.specs.iter().filter_map(|spec| {
            spec.cleanup.as_ref().map(|cleanup| {
                let name = spec.name;
                let cleanup = cleanup();
                async move {
                    if tokio::time::timeout_at(cleanup_deadline, cleanup)
                        .await
                        .is_err()
                    {
                        tracing::warn!(
                            worker = name,
                            "cleanup did not finish within the cleanup budget"
                        );
                    }
                }
            })
        });
        join_all(cleanups).await;

        Ok(())
    }

    /// Counts one failure and queues the restart. A drain suppresses it: the process is
    /// leaving, and a restarted worker would only have to be aborted again.
    fn schedule_restart(
        &self,
        index: usize,
        error: &str,
        panicked: bool,
        attempts: &mut [u32],
        tasks: &mut JoinSet<TaskEvent>,
    ) {
        if self.shutdown.is_draining() {
            return;
        }

        attempts[index] += 1;
        let attempt = attempts[index];
        let worker = self.specs[index].name;

        if panicked {
            tracing::warn!(
                worker,
                attempt,
                error,
                "worker panicked; restarting after the restart delay"
            );
        } else {
            tracing::warn!(
                worker,
                attempt,
                error,
                "worker failed; restarting after the restart delay"
            );
        }

        let delay = self.restart_delay;
        tasks.spawn(async move {
            tokio::time::sleep(delay).await;
            TaskEvent::Restart { index }
        });
    }
}

fn spawn_worker(
    specs: &[WorkerSpec],
    index: usize,
    shutdown: &ShutdownState,
    tasks: &mut JoinSet<TaskEvent>,
    worker_ids: &mut HashMap<Id, usize>,
) {
    let future = (specs[index].run)(shutdown.clone());

    let handle = tasks.spawn(async move {
        let result = future.await;
        TaskEvent::Exited { index, result }
    });

    worker_ids.insert(handle.id(), index);
}

/// The runtime's thread count (`R4`): `WORKER_COUNT` when it parses to a positive integer,
/// else `workers.count` when it is non-zero, else the CPU count.
///
/// A non-numeric or zero `WORKER_COUNT` falls through. The capture's `Number("abc")` is
/// `NaN`, which forks zero client workers; ADR 0010 records why the port refuses that.
pub fn resolve_worker_count(worker_count: Option<&str>, settings_count: u32) -> usize {
    if let Some(raw) = worker_count
        && let Ok(parsed) = raw.trim().parse::<u64>()
        && parsed > 0
    {
        return usize::try_from(parsed).unwrap_or(usize::MAX);
    }

    if settings_count > 0 {
        return usize::try_from(settings_count).unwrap_or(usize::MAX);
    }

    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
}

/// The supervisor's drain deadline: `WS_DRAIN_TIMEOUT_MS` (default 30 000) plus five
/// seconds (`R5`, `V4`).
pub fn supervisor_drain_deadline(drain_timeout: Option<&str>) -> Duration {
    Duration::from_millis(resolve_drain_timeout(drain_timeout)) + SUPERVISOR_DRAIN_MARGIN
}

/// [`supervisor_drain_deadline`] over the process environment.
pub fn supervisor_drain_deadline_from_env() -> Duration {
    supervisor_drain_deadline(std::env::var("WS_DRAIN_TIMEOUT_MS").ok().as_deref())
}
