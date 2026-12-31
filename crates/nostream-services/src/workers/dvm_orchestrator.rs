//! `dvm-orchestrator-worker.ts`: one long-lived worker process per configured
//! `dvm.workers[i]`, multiplexing jobs over one newline-delimited-JSON stdin/stdout pipe.
//!
//! A dispatch tick assigns a pending job, reads its source event and writes the request; a
//! reply correlates by id; a timeout fails the job and kills the process; an exit fails
//! every in-flight job; a shutdown requests the child kill before awaiting its
//! `worker shutting down` failure writes, so a stalled store cannot keep the child alive.
//!
//! A dispatch tick reads one bounded `DISPATCH_BATCH_SIZE` page of `Submitted`-only claimable
//! jobs through `DvmJobRepository::find_claimable_jobs` and returns to the run loop, so a
//! shared `PickedUp` backlog is never paged and replies, timeouts, exits and drain are handled
//! promptly; a job refused in one tick is not retried until the next. A kill request (timeout,
//! write timeout or shutdown) holds the child slot and dispatch behind the old child's `Exit`:
//! no replacement child is spawned, and no job is assigned or written, until that `Exit` has
//! been consumed, and shutdown waits for the child process to exit before cleanup finishes.
//! Cleanup failure writes use the guarded `DvmJobRepository::update_status_if_pending`, so a
//! committed completion is never overwritten; when that write fails the failure update is
//! retained in a per-configured-worker ledger and reconciled on the next factory run, dispatch
//! tick or cleanup pass. Each configured worker has one shared lifecycle handoff: a factory
//! invocation waits for the previous run's cleanup and child exit before spawning its child or
//! dispatching, and drop cleanup is tracked on that handoff and awaited by the supervisor drain
//! and abort within the drain deadline. Every [`dvm_specs`] factory invocation builds a fresh
//! orchestrator. A run that ends without the drain (its future is dropped, aborted or panics)
//! kills the child it started and fails its in-flight jobs with `worker shutting down`; claimed
//! jobs and pending jobs stay tracked until resolved or retained, so cleanup still reaches every
//! one of them. When stdout closes before the child exits, a kill request still reaches the
//! child (`#1102`).

use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{OwnedMutexGuard, broadcast, mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use nostream_config::Settings;
use nostream_config::settings::DvmWorker;
use nostream_core::Filter;
use nostream_core::PublishedEvent;
use nostream_core::clock::Clock;
use nostream_core::crypto::sign_event;
use nostream_core::event::{Event, EventId, Kind, Signature};
use nostream_core::lifecycle::ShutdownState;
use nostream_core::relay_key::RelayKeySource;
use nostream_storage::repositories::{
    DvmJob, DvmJobStatus, DvmJobUpdate, EventRecord, FieldUpdate,
};

use crate::context::ServiceContext;
use crate::error::ServicesError;
use crate::scheduler::{CleanupFuture, WorkerSpec};
use crate::unavailable::ServiceStores;

/// The dispatch tick (`POLL_INTERVAL_MS`, `src/app/dvm-orchestrator-worker.ts:23`).
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 2_000;

/// The default per-job timeout (`DEFAULT_JOB_TIMEOUT_MS`, `:24`).
pub const DEFAULT_JOB_TIMEOUT_MS: u64 = 60_000;

/// The dispatch batch (`DISPATCH_BATCH_SIZE`, `:25`).
pub const DISPATCH_BATCH_SIZE: u64 = 10;

/// How long one write to the child's stdin may take. A child that stays alive but stops
/// reading fills the pipe and parks the write forever; the orchestrator's loop is what reads
/// timeouts and the drain, so the write is bounded and the child is killed when it overruns
/// (its stdin now holds a partial line).
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// One configured worker, resolved from `dvm.workers[index]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DvmWorkerConfig {
    pub index: i32,
    pub command: String,
    pub args: Vec<String>,
    pub kinds: Option<Vec<Kind>>,
    pub timeout: Duration,
}

impl DvmWorkerConfig {
    /// The settings entry at `index`, with the capture's defaults.
    pub fn from_settings(index: i32, worker: &DvmWorker) -> Self {
        Self {
            index,
            command: worker.command.clone(),
            args: worker.args.clone().unwrap_or_default(),
            kinds: worker
                .kinds
                .as_ref()
                .map(|kinds| kinds.iter().copied().map(Kind).collect()),
            timeout: Duration::from_millis(worker.timeout_ms.unwrap_or(DEFAULT_JOB_TIMEOUT_MS)),
        }
    }
}

struct PendingJob {
    job: DvmJob,
    request: Event,
    timeout: AbortHandle,
}

struct WorkerHandle {
    stdin: ChildStdin,
    /// Present until a kill is requested; a handle with `kill: None` holds the slot while
    /// the old child's `Exit` has not been consumed.
    kill: Option<oneshot::Sender<()>>,
    /// Flips to `true` once `drive_worker` has awaited the child's exit.
    exit: watch::Receiver<bool>,
}

enum WorkerEvent {
    Line(String),
    Timeout {
        id: EventId,
    },
    Exit {
        code: Option<i32>,
        signal: Option<i32>,
    },
}

/// One configured worker's lifecycle state shared by every factory invocation: serializes
/// runs, tracks drop cleanup, and retains failed cleanup updates until they reconcile.
struct WorkerHandoff {
    /// Held from the start of a run until its exit/drop cleanup has finished and its child
    /// has exited; a replacement run waits on it before spawning or dispatching.
    run_gate: Arc<tokio::sync::Mutex<()>>,
    retained: Mutex<HashMap<EventId, DvmJobUpdate>>,
    /// The one synchronized source of truth for the active cleanup count and idle waiters.
    cleanup_watch: watch::Sender<usize>,
}

impl WorkerHandoff {
    fn new() -> Arc<Self> {
        let (cleanup_watch, _receiver) = watch::channel(0);
        Arc::new(Self {
            run_gate: Arc::new(tokio::sync::Mutex::new(())),
            retained: Mutex::new(HashMap::new()),
            cleanup_watch,
        })
    }

    fn retain(&self, update: DvmJobUpdate) {
        self.retained
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(update.id)
            .or_insert(update);
    }

    fn retained(&self) -> Vec<DvmJobUpdate> {
        self.retained
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }

    fn resolved(&self, id: &EventId) {
        self.retained
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
    }

    fn begin_cleanup(self: &Arc<Self>) -> CleanupRegistration {
        self.cleanup_watch.send_modify(|active| *active += 1);
        CleanupRegistration {
            handoff: Arc::clone(self),
        }
    }

    fn finish_cleanup(&self) {
        self.cleanup_watch
            .send_modify(|active| *active = active.saturating_sub(1));
    }

    async fn wait_cleanup_idle(&self) {
        let mut idle = self.cleanup_watch.subscribe();
        loop {
            if *idle.borrow_and_update() == 0 {
                return;
            }
            if idle.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Keeps the handoff's cleanup count accurate even if the cleanup task unwinds.
struct CleanupRegistration {
    handoff: Arc<WorkerHandoff>,
}

impl Drop for CleanupRegistration {
    fn drop(&mut self) {
        self.handoff.finish_cleanup();
    }
}

/// One DVM orchestrator.
pub struct DvmOrchestrator {
    settings: Arc<Settings>,
    stores: Arc<ServiceStores>,
    keys: Arc<RelayKeySource>,
    clock: Arc<dyn Clock>,
    hub: broadcast::Sender<Arc<PublishedEvent>>,
    config: DvmWorkerConfig,
    poll_interval: Duration,
    write_timeout: Duration,
    pending: Mutex<HashMap<EventId, PendingJob>>,
    /// Jobs this run claimed from the repository whose source event has not been read yet;
    /// kept here so an aborted dispatch still fails them on cleanup.
    claimed: Mutex<HashMap<EventId, DvmJob>>,
    child: tokio::sync::Mutex<Option<WorkerHandle>>,
    events: mpsc::UnboundedSender<WorkerEvent>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<WorkerEvent>>>,
    running: AtomicBool,
    closing: AtomicBool,
    handoff: Arc<WorkerHandoff>,
}

impl DvmOrchestrator {
    /// Builds the orchestrator. `spawn_worker` starts the process; `run` calls it.
    pub fn new(
        settings: Arc<Settings>,
        stores: Arc<ServiceStores>,
        keys: Arc<RelayKeySource>,
        clock: Arc<dyn Clock>,
        hub: broadcast::Sender<Arc<PublishedEvent>>,
        config: DvmWorkerConfig,
        poll_interval: Duration,
    ) -> Self {
        let (events, receiver) = mpsc::unbounded_channel();

        Self {
            settings,
            stores,
            keys,
            clock,
            hub,
            config,
            poll_interval,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            pending: Mutex::new(HashMap::new()),
            claimed: Mutex::new(HashMap::new()),
            child: tokio::sync::Mutex::new(None),
            events,
            receiver: Mutex::new(Some(receiver)),
            running: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            handoff: WorkerHandoff::new(),
        }
    }

    /// Shares one configured worker's lifecycle handoff across factory runs.
    fn with_handoff(mut self, handoff: Arc<WorkerHandoff>) -> Self {
        self.handoff = handoff;
        self
    }

    /// The process's command line, for a log line.
    pub fn command(&self) -> &str {
        &self.config.command
    }

    /// Overrides the write bound (tests inject a short one).
    pub fn with_write_timeout(mut self, write_timeout: Duration) -> Self {
        self.write_timeout = write_timeout;
        self
    }

    async fn ensure_worker(self: &Arc<Self>) {
        if self.closing.load(Ordering::SeqCst) {
            return;
        }

        let mut slot = self.child.lock().await;

        if slot.is_some() {
            return;
        }

        let mut command = tokio::process::Command::new(&self.config.command);
        command
            .args(&self.config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let mut process = match command.spawn() {
            Ok(process) => process,
            Err(error) => {
                tracing::error!(
                    command = self.config.command,
                    error = %error,
                    "unable to spawn the dvm worker process"
                );
                return;
            }
        };

        let Some(stdin) = process.stdin.take() else {
            tracing::error!("the dvm worker process has no stdin");
            return;
        };
        let Some(stdout) = process.stdout.take() else {
            tracing::error!("the dvm worker process has no stdout");
            return;
        };

        let (kill, killed) = oneshot::channel();
        let (exit, exit_rx) = watch::channel(false);
        let events = self.events.clone();
        tokio::spawn(drive_worker(process, stdout, killed, events, exit));

        *slot = Some(WorkerHandle {
            stdin,
            kill: Some(kill),
            exit: exit_rx,
        });
    }

    /// Whether the installed worker is alive and not awaiting a kill.
    async fn child_is_live(&self) -> bool {
        let slot = self.child.lock().await;
        slot.as_ref().is_some_and(|handle| handle.kill.is_some())
    }

    /// Requests the child's kill and keeps the slot occupied until its `Exit` is consumed:
    /// no replacement can install and no dispatch can claim a job in that window.
    async fn kill_worker(&self) {
        let mut slot = self.child.lock().await;

        if let Some(handle) = slot.as_mut()
            && let Some(kill) = handle.kill.take()
        {
            let _ = kill.send(());
        }
    }

    /// Writes one line to the child, bounded by [`DvmOrchestrator::write_timeout`].
    ///
    /// The orchestrator's loop is the one reader of timeouts and the drain, so a child that
    /// stops reading must not park it: a write that overruns leaves a partial line on the
    /// child's stdin, so the child is killed rather than trusted with the next one.
    async fn send_line(self: &Arc<Self>, line: &str) -> bool {
        let mut payload = line.to_owned();
        payload.push('\n');

        let written = {
            let mut slot = self.child.lock().await;

            let Some(handle) = slot.as_mut() else {
                return false;
            };
            if handle.kill.is_none() {
                return false;
            }

            let write = async {
                handle.stdin.write_all(payload.as_bytes()).await?;
                handle.stdin.flush().await
            };

            tokio::time::timeout(self.write_timeout, write).await
        };

        match written {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::error!(error = %error, "unable to send a job to the dvm worker process");
                false
            }
            Err(_) => {
                tracing::error!(
                    timeout_ms = self.write_timeout.as_millis(),
                    "the dvm worker process stopped reading; killing it"
                );
                self.kill_worker().await;
                false
            }
        }
    }

    async fn dispatch_next(self: &Arc<Self>) {
        self.retry_retained().await;
        self.ensure_worker().await;

        if !self.child_is_live().await {
            return;
        }

        let candidates = match self
            .stores
            .dvm_jobs
            .find_claimable_jobs(DISPATCH_BATCH_SIZE, self.config.kinds.as_deref())
            .await
        {
            Ok(candidates) => candidates,
            Err(error) => {
                tracing::error!(error = %error, "unable to read pending dvm jobs");
                return;
            }
        };

        let batch = usize::try_from(DISPATCH_BATCH_SIZE).unwrap_or(usize::MAX);
        let mut selected = None;
        let mut attempted: HashSet<EventId> = HashSet::new();

        for candidate in candidates.into_iter().take(batch) {
            if candidate.status != DvmJobStatus::Submitted || !attempted.insert(candidate.id) {
                continue;
            }

            match self
                .stores
                .dvm_jobs
                .assign_worker(&candidate.id, self.config.index)
                .await
            {
                Ok(true) => {
                    self.claimed
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(candidate.id, candidate.clone());
                    selected = Some(candidate);
                    break;
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::error!(error = %error, "unable to assign a dvm job");
                    return;
                }
            }
        }

        let Some(job) = selected else {
            return;
        };

        let filter = Filter {
            ids: Some(vec![job.id.to_string()]),
            ..Filter::default()
        };
        let record = match self.stores.events.find_by_filters(&[filter]).await {
            Ok(stream) => nostream_storage::repositories::collect_records(stream)
                .await
                .ok()
                .and_then(|rows| rows.into_iter().next()),
            Err(error) => {
                tracing::error!(error = %error, "unable to read a dvm job's source event");
                None
            }
        };

        let job_id = job.id;

        let Some(record) = record else {
            self.retry_retained().await;
            self.fail_job(&job_id, "source event not found", false)
                .await;
            self.claimed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&job_id);
            return;
        };

        let request = record.event;
        let timeout = self.config.timeout;
        let events = self.events.clone();
        let timer = tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            let _ = events.send(WorkerEvent::Timeout { id: job_id });
        });

        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                job_id,
                PendingJob {
                    job,
                    request: request.clone(),
                    timeout: timer.abort_handle(),
                },
            );
        self.claimed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&job_id);

        let message = serde_json::json!({
            "id": request.id.to_string(),
            "kind": request.kind.0,
            "pubkey": request.pubkey.to_string(),
            "tags": request.tags,
            "content": request.content,
        });

        if !self.send_line(&message.to_string()).await {
            timer.abort();
            self.retry_retained().await;
            self.fail_job(&job_id, "unable to send job to worker process", false)
                .await;
            self.pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&job_id);
        }
    }

    async fn handle_worker_message(&self, line: &str) {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(line) else {
            tracing::error!(line, "ignoring a malformed dvm worker message");
            return;
        };
        let Some(job_id) = message.get("id").and_then(serde_json::Value::as_str) else {
            tracing::error!(line, "ignoring a dvm worker message without an id");
            return;
        };
        let Ok(id) = job_id.parse::<EventId>() else {
            return;
        };

        let (job, request) = {
            let pending = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(pending) = pending.get(&id) else {
                // A reply for a job this process no longer tracks: dropped, not an error.
                return;
            };
            pending.timeout.abort();
            (pending.job.clone(), pending.request.clone())
        };

        let content = message
            .get("content")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| message.to_string());

        self.publish_result(&job, &request, content).await;
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id);
    }

    async fn handle_timeout(&self, id: &EventId) {
        let tracked = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(id)
            .is_some_and(|pending| {
                pending.timeout.abort();
                true
            });

        if !tracked {
            return;
        }

        self.retry_retained().await;
        self.fail_job(id, "worker timeout", true).await;
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
        self.kill_worker().await;
    }

    /// Consumes the exiting child's `Exit`: frees its slot and fails its in-flight jobs.
    async fn handle_exit(&self, code: Option<i32>, signal: Option<i32>) {
        {
            let mut slot = self.child.lock().await;
            *slot = None;
        }

        self.retry_retained().await;
        self.fail_all_in_flight(
            &format!(
                "worker exited (code={}, signal={})",
                display_option(code),
                display_option(signal)
            ),
            false,
        )
        .await;
    }

    /// Fails every in-flight job with `error`, keeping each entry tracked until its failed
    /// update completes: a drain that is dropped mid-update is retried by [`RunGuard`] and
    /// still reaches the job.
    async fn fail_all_in_flight(&self, error: &str, timed_out: bool) {
        let claimed: Vec<DvmJob> = self
            .claimed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect();
        let pending: Vec<EventId> = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(id, pending)| {
                pending.timeout.abort();
                *id
            })
            .collect();

        for job in claimed {
            self.fail_job(&job.id, error, timed_out).await;
            self.claimed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&job.id);
        }

        for id in pending {
            self.fail_job(&id, error, timed_out).await;
            self.pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&id);
        }
    }

    async fn fail_job(&self, id: &EventId, error: &str, timed_out: bool) {
        tracing::error!(job_id = %id, error, "dvm job failed");

        let update = DvmJobUpdate {
            id: *id,
            status: if timed_out {
                DvmJobStatus::TimedOut
            } else {
                DvmJobStatus::Failed
            },
            result_event_id: FieldUpdate::Absent,
            error: FieldUpdate::Set(error.to_owned()),
        };

        if let Err(error) = self.stores.dvm_jobs.update_status_if_pending(&update).await {
            tracing::error!(job_id = %id, error = %error, "unable to record a failed dvm job");
            self.handoff.retain(update);
        }
    }

    /// Retries every retained failure update once, dropping the ones the store reconciled.
    async fn retry_retained(&self) {
        for update in self.handoff.retained() {
            match self.stores.dvm_jobs.update_status_if_pending(&update).await {
                Ok(_) => self.handoff.resolved(&update.id),
                Err(error) => {
                    tracing::error!(
                        job_id = %update.id,
                        error = %error,
                        "unable to record a failed dvm job"
                    );
                }
            }
        }
    }

    async fn publish_result(&self, job: &DvmJob, request: &Event, content: String) {
        let outcome = async {
            let keys = self
                .keys
                .resolve(&self.settings.info.relay_url)
                .map_err(|error| ServicesError::Dvm(error.to_string()))?;

            let mut event = Event {
                id: EventId::from_byte_array([0; 32]),
                pubkey: keys.public_key,
                created_at: self.clock.now_secs(),
                kind: Kind(request.kind.0 + 1_000),
                content,
                tags: vec![
                    vec!["e".to_owned(), request.id.to_string()],
                    vec!["p".to_owned(), request.pubkey.to_string()],
                ],
                sig: Signature::from_byte_array([0; 64]),
            };
            sign_event(&keys.secret_key, &mut event)
                .map_err(|error| ServicesError::Dvm(error.to_string()))?;

            self.stores
                .events
                .create(&EventRecord::from_event(&event))
                .await?;
            let _ = self
                .hub
                .send(Arc::new(PublishedEvent::new(Arc::new(event.clone()))));

            let update = DvmJobUpdate {
                id: job.id,
                status: DvmJobStatus::Completed,
                result_event_id: FieldUpdate::Set(event.id),
                error: FieldUpdate::Absent,
            };
            self.stores.dvm_jobs.update_status(&update).await?;

            Ok::<(), ServicesError>(())
        }
        .await;

        if let Err(error) = outcome {
            tracing::error!(job_id = %job.id, error = %error, "unable to publish a dvm result");
            self.retry_retained().await;
            self.fail_job(
                &job.id,
                &format!("unable to publish result: {error}"),
                false,
            )
            .await;
        }
    }

    /// Waits for the installed child's `drive_worker` to report that the process exited.
    async fn wait_child_exit(&self) {
        let exited = {
            let slot = self.child.lock().await;
            slot.as_ref().map(|handle| handle.exit.clone())
        };
        let Some(mut exited) = exited else {
            return;
        };
        let _ = exited.wait_for(|exited| *exited).await;
    }

    /// Kills the child, fails every in-flight job and waits for the child to exit. The kill is
    /// requested before any awaited status write, so a stalled store cannot keep the child
    /// alive; retained failures and in-flight updates still complete when the store answers.
    /// The run loop calls this on drain and [`RunGuard`] calls it on drop cleanup.
    pub async fn shutdown_worker(&self) {
        self.closing.store(true, Ordering::SeqCst);
        self.kill_worker().await;
        self.retry_retained().await;
        self.fail_all_in_flight("worker shutting down", false).await;
        self.wait_child_exit().await;
    }

    /// The orchestrator's loop: a dispatch tick, replies, timeouts and exits.
    pub async fn run(self: Arc<Self>, shutdown: ShutdownState) -> Result<(), ServicesError> {
        // A replacement run waits for the previous run's cleanup and child exit.
        let run_gate = self.handoff.run_gate.clone().lock_owned().await;
        let Some(mut receiver) = self
            .receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        else {
            return Ok(());
        };

        let mut guard = RunGuard {
            orchestrator: Arc::clone(&self),
            handle: tokio::runtime::Handle::current(),
            run_gate: Some(run_gate),
            disarmed: false,
        };

        self.retry_retained().await;
        self.ensure_worker().await;

        let mut ticker = tokio::time::interval_at(
            tokio::time::Instant::now() + self.poll_interval,
            self.poll_interval,
        );
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                _ = shutdown.wait_for_drain() => {
                    self.shutdown_worker().await;
                    guard.disarmed = true;
                    return Ok(());
                }
                _ = ticker.tick() => {
                    if !self.running.swap(true, Ordering::SeqCst) {
                        self.dispatch_next().await;
                        self.running.store(false, Ordering::SeqCst);
                    }
                }
                event = receiver.recv() => {
                    match event {
                        Some(WorkerEvent::Line(line)) => self.handle_worker_message(&line).await,
                        Some(WorkerEvent::Timeout { id }) => self.handle_timeout(&id).await,
                        Some(WorkerEvent::Exit { code, signal }) => self.handle_exit(code, signal).await,
                        None => return Ok(()),
                    }
                }
            }
        }
    }
}

/// Cleanup for a run whose future ends without `shutdown_worker`: dropping the guard spawns
/// the tracked drain on the runtime that owns the run, so an aborted, dropped or panicking run
/// still kills its child and fails its in-flight jobs with `worker shutting down`. The spawned
/// task holds the worker handoff's run gate until cleanup and child exit finish, and is counted
/// on the handoff's cleanup waiter the supervisor drain awaits.
struct RunGuard {
    orchestrator: Arc<DvmOrchestrator>,
    handle: tokio::runtime::Handle,
    run_gate: Option<OwnedMutexGuard<()>>,
    disarmed: bool,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }

        let orchestrator = Arc::clone(&self.orchestrator);
        let run_gate = self.run_gate.take();
        let registration = self.orchestrator.handoff.begin_cleanup();
        self.handle.spawn(async move {
            orchestrator.shutdown_worker().await;
            drop(run_gate);
            drop(registration);
        });
    }
}

/// The child's driver: read stdout lines into the channel, kill on request, then report the
/// exit. Holding `Child` here is what lets both a kill and a wait happen in one place.
async fn drive_worker(
    mut process: Child,
    stdout: tokio::process::ChildStdout,
    mut killed: oneshot::Receiver<()>,
    events: mpsc::UnboundedSender<WorkerEvent>,
    exit: watch::Sender<bool>,
) {
    let mut lines = BufReader::new(stdout).lines();
    let mut kill_requested = false;

    loop {
        tokio::select! {
            line = lines.next_line() => {
                match line {
                    Ok(Some(line)) => {
                        if !line.trim().is_empty() {
                            let _ = events.send(WorkerEvent::Line(line));
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
            _ = &mut killed => {
                kill_requested = true;
                let _ = process.kill().await;
                break;
            }
        }
    }

    // Once stdout has closed the child may still be running — it finished its output and
    // hung, or its output went elsewhere — so the kill request stays live while it is awaited
    // (#1102). A receiver that already fired is not polled again.
    let status = if kill_requested {
        process.wait().await
    } else {
        tokio::select! {
            status = process.wait() => status,
            _ = &mut killed => {
                let _ = process.kill().await;
                process.wait().await
            }
        }
    };

    let (code, signal) = match status {
        Ok(status) => exit_parts(status),
        Err(_) => (None, None),
    };

    let _ = events.send(WorkerEvent::Exit { code, signal });
    exit.send_replace(true);
}

#[cfg(unix)]
fn exit_parts(status: std::process::ExitStatus) -> (Option<i32>, Option<i32>) {
    use std::os::unix::process::ExitStatusExt;

    (status.code(), status.signal())
}

#[cfg(not(unix))]
fn exit_parts(status: std::process::ExitStatus) -> (Option<i32>, Option<i32>) {
    (status.code(), None)
}

fn display_option(value: Option<i32>) -> String {
    value.map_or_else(|| "null".to_owned(), |value| value.to_string())
}

/// One [`WorkerSpec`] per configured `dvm.workers[i]`.
///
/// Each configured worker has one handoff shared by every factory invocation: each invocation
/// builds a fresh [`DvmOrchestrator`] (its own event channel and state) but waits on the
/// handoff until the previous run has ended, its drop/exit cleanup has completed and its child
/// process has exited, so only one child is alive at a time and a restarted run starts a new
/// child and dispatches again. Dispatch reads one bounded `Submitted`-only claimable page per
/// tick and never scans the `PickedUp` backlog; cleanup failure writes are guarded against
/// terminal rows, and a failed cleanup update is retained in the shared ledger and reconciled
/// on the next factory run, dispatch tick or cleanup pass. A kill holds the worker's slot and
/// dispatch until the old child's `Exit` is consumed, shutdown kills the child before awaiting
/// failure writes and waits for the child to exit, and drop cleanup is tracked on the handoff
/// so the supervisor drain/abort awaits it within the drain deadline; a child whose stdout
/// closes is still reachable by the kill request (`#1102`).
pub fn dvm_specs(context: &ServiceContext) -> Result<Vec<WorkerSpec>, ServicesError> {
    let Some(workers) = context
        .settings
        .dvm
        .as_ref()
        .and_then(|dvm| dvm.workers.as_ref())
    else {
        return Ok(Vec::new());
    };

    let mut installed = Vec::with_capacity(workers.len());

    for (index, worker) in workers.iter().enumerate() {
        let index = i32::try_from(index).unwrap_or(i32::MAX);
        let config = DvmWorkerConfig::from_settings(index, worker);
        let context = context.clone();
        let handoff = WorkerHandoff::new();
        let factory_handoff = Arc::clone(&handoff);
        let waiter_handoff = Arc::clone(&handoff);

        installed.push(
            WorkerSpec::new(
                "dvm-orchestrator",
                Box::new(move |shutdown| {
                    let orchestrator = Arc::new(
                        DvmOrchestrator::new(
                            Arc::clone(&context.settings),
                            Arc::clone(&context.stores),
                            Arc::clone(&context.keys),
                            Arc::clone(&context.clock),
                            context.hub.clone(),
                            config.clone(),
                            Duration::from_millis(DEFAULT_POLL_INTERVAL_MS),
                        )
                        .with_handoff(Arc::clone(&factory_handoff)),
                    );
                    Box::pin(orchestrator.run(shutdown))
                }),
            )
            .with_cleanup_waiter(Box::new(move || -> CleanupFuture {
                let handoff = Arc::clone(&waiter_handoff);
                Box::pin(async move {
                    handoff.wait_cleanup_idle().await;
                })
            })),
        );
    }

    Ok(installed)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::collections::HashSet;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use nostream_core::event::{Event, EventId, Kind, Pubkey};
    use nostream_core::lifecycle::ShutdownState;
    use nostream_core::relay_key::RelayKeySource;
    use nostream_storage::StorageError;
    use nostream_storage::repositories::{
        DvmJob, DvmJobRepository, DvmJobStatus, DvmJobUpdate, EventRepository, FieldUpdate,
        StorageFuture,
    };
    use tokio::sync::{Notify, Semaphore, broadcast};

    use super::{
        DISPATCH_BATCH_SIZE, DvmOrchestrator, DvmWorkerConfig, WorkerHandle, WorkerHandoff,
    };
    use crate::testing::{
        self, InMemoryDeliveryLogRepository, InMemoryDvmJobRepository, InMemoryEventRepository,
        InMemoryInvoiceRepository, InMemoryNip05Repository, InMemoryOutboxRepository,
        InMemoryReportRepository, InMemoryUserRepository,
    };
    use crate::unavailable::ServiceStores;

    const SECRET: [u8; 32] = [1; 32];

    fn job_for(event: &Event) -> DvmJob {
        let now = chrono::Utc::now();

        DvmJob {
            id: event.id,
            requester_pubkey: event.pubkey,
            kind: event.kind,
            worker_index: None,
            status: DvmJobStatus::Submitted,
            result_event_id: None,
            error: None,
            picked_up_at: None,
            completed_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn orchestrator_over(
        events: Arc<dyn EventRepository>,
        dvm_jobs: Arc<dyn DvmJobRepository>,
        script: &str,
    ) -> Arc<DvmOrchestrator> {
        orchestrator_over_with_timeout(events, dvm_jobs, script, None)
    }

    fn orchestrator_over_with_timeout(
        events: Arc<dyn EventRepository>,
        dvm_jobs: Arc<dyn DvmJobRepository>,
        script: &str,
        write_timeout: Option<Duration>,
    ) -> Arc<DvmOrchestrator> {
        let stores = Arc::new(ServiceStores {
            events,
            users: InMemoryUserRepository::new(),
            invoices: InMemoryInvoiceRepository::new(),
            nip05: InMemoryNip05Repository::new(),
            dvm_jobs,
            notification_outbox: InMemoryOutboxRepository::new(),
            notification_delivery_log: InMemoryDeliveryLogRepository::new(),
            reports: InMemoryReportRepository::new(),
        });
        let (hub, _receiver) = broadcast::channel(16);
        let config = DvmWorkerConfig {
            index: 0,
            command: "sh".to_owned(),
            args: vec!["-c".to_owned(), script.to_owned()],
            kinds: None,
            timeout: Duration::from_millis(5_000),
        };
        let mut orchestrator = DvmOrchestrator::new(
            Arc::new(testing::settings()),
            stores,
            Arc::new(RelayKeySource::from_values(Some("01".repeat(32)), None)),
            testing::clock(1_700_000_000_000),
            hub,
            config,
            Duration::from_millis(25),
        );
        if let Some(write_timeout) = write_timeout {
            orchestrator = orchestrator.with_write_timeout(write_timeout);
        }

        Arc::new(orchestrator)
    }

    fn build_test_orchestrator(
        seeded_events: Vec<Event>,
        seeded_jobs: Vec<DvmJob>,
        script: &str,
    ) -> (Arc<DvmOrchestrator>, Arc<InMemoryDvmJobRepository>) {
        let events = InMemoryEventRepository::with_events(seeded_events);
        let jobs = InMemoryDvmJobRepository::new();
        jobs.set_jobs(seeded_jobs);
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            script,
        );

        (orchestrator, jobs)
    }

    /// A DVM job store whose next status write pauses after signalling `entered_update`, so a
    /// test can abort a drain while its failure update is still awaited; `pause_after_next_update`
    /// pauses after the inner write commits instead, exposing the post-commit window.
    struct PausingJobs {
        inner: Arc<InMemoryDvmJobRepository>,
        pause_update: Mutex<Option<Arc<Semaphore>>>,
        entered_update: Notify,
        pause_after_update: Mutex<Option<Arc<Semaphore>>>,
        entered_after_update: Notify,
    }

    impl PausingJobs {
        fn new(inner: Arc<InMemoryDvmJobRepository>) -> Arc<Self> {
            Arc::new(Self {
                inner,
                pause_update: Mutex::new(None),
                entered_update: Notify::new(),
                pause_after_update: Mutex::new(None),
                entered_after_update: Notify::new(),
            })
        }

        fn pause_next_update(&self) {
            *self
                .pause_update
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some(Arc::new(Semaphore::new(0)));
        }

        fn pause_after_next_update(&self) {
            *self
                .pause_after_update
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some(Arc::new(Semaphore::new(0)));
        }

        async fn pause_before_update(&self) {
            let pause = self
                .pause_update
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(gate) = pause {
                self.entered_update.notify_one();
                let _ = gate.acquire().await;
            }
        }
    }

    impl DvmJobRepository for PausingJobs {
        fn create<'a>(
            &'a self,
            id: &'a EventId,
            requester: &'a Pubkey,
            kind: Kind,
        ) -> StorageFuture<'a, DvmJob> {
            self.inner.create(id, requester, kind)
        }

        fn find_by_id<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<DvmJob>> {
            self.inner.find_by_id(id)
        }

        fn assign_worker<'a>(
            &'a self,
            id: &'a EventId,
            worker_index: i32,
        ) -> StorageFuture<'a, bool> {
            self.inner.assign_worker(id, worker_index)
        }

        fn update_status<'a>(
            &'a self,
            update: &'a DvmJobUpdate,
        ) -> StorageFuture<'a, Option<DvmJob>> {
            Box::pin(async move {
                self.pause_before_update().await;
                let result = self.inner.update_status(update).await;
                let pause = self
                    .pause_after_update
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(gate) = pause {
                    self.entered_after_update.notify_one();
                    let _ = gate.acquire().await;
                }
                result
            })
        }

        fn update_status_if_pending<'a>(
            &'a self,
            update: &'a DvmJobUpdate,
        ) -> StorageFuture<'a, Option<DvmJob>> {
            Box::pin(async move {
                self.pause_before_update().await;
                self.inner.update_status_if_pending(update).await
            })
        }

        fn find_pending_jobs<'a>(
            &'a self,
            limit: u64,
            kinds: Option<&'a [Kind]>,
        ) -> StorageFuture<'a, Vec<DvmJob>> {
            self.inner.find_pending_jobs(limit, kinds)
        }

        fn find_claimable_jobs<'a>(
            &'a self,
            limit: u64,
            kinds: Option<&'a [Kind]>,
        ) -> StorageFuture<'a, Vec<DvmJob>> {
            self.inner.find_claimable_jobs(limit, kinds)
        }
    }

    /// A DVM job store that records every `assign_worker` attempt and can refuse one id,
    /// standing in for another worker claiming a `Submitted` row.
    struct CountingJobs {
        inner: Arc<InMemoryDvmJobRepository>,
        assign_calls: Mutex<Vec<EventId>>,
        refused: Mutex<HashSet<EventId>>,
        fail_next_cleanup: Mutex<bool>,
        claimable_override: Mutex<Option<Vec<DvmJob>>>,
    }

    impl CountingJobs {
        fn new(inner: Arc<InMemoryDvmJobRepository>) -> Arc<Self> {
            Arc::new(Self {
                inner,
                assign_calls: Mutex::new(Vec::new()),
                refused: Mutex::new(HashSet::new()),
                fail_next_cleanup: Mutex::new(false),
                claimable_override: Mutex::new(None),
            })
        }

        fn refuse(&self, id: EventId) {
            self.refused
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(id);
        }

        fn assign_calls(&self) -> Vec<EventId> {
            self.assign_calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }

        fn fail_next_cleanup_write(&self) {
            *self
                .fail_next_cleanup
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        }

        fn return_claimable(&self, candidates: Vec<DvmJob>) {
            *self
                .claimable_override
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(candidates);
        }
    }

    impl DvmJobRepository for CountingJobs {
        fn create<'a>(
            &'a self,
            id: &'a EventId,
            requester: &'a Pubkey,
            kind: Kind,
        ) -> StorageFuture<'a, DvmJob> {
            self.inner.create(id, requester, kind)
        }

        fn find_by_id<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<DvmJob>> {
            self.inner.find_by_id(id)
        }

        fn assign_worker<'a>(
            &'a self,
            id: &'a EventId,
            worker_index: i32,
        ) -> StorageFuture<'a, bool> {
            Box::pin(async move {
                self.assign_calls
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(*id);
                if self
                    .refused
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .contains(id)
                {
                    return Ok(false);
                }
                self.inner.assign_worker(id, worker_index).await
            })
        }

        fn update_status<'a>(
            &'a self,
            update: &'a DvmJobUpdate,
        ) -> StorageFuture<'a, Option<DvmJob>> {
            self.inner.update_status(update)
        }

        fn update_status_if_pending<'a>(
            &'a self,
            update: &'a DvmJobUpdate,
        ) -> StorageFuture<'a, Option<DvmJob>> {
            Box::pin(async move {
                let fail = {
                    let mut fail = self
                        .fail_next_cleanup
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    std::mem::replace(&mut *fail, false)
                };
                if fail {
                    return Err(StorageError::InvalidArgument {
                        message: "test: cleanup write failed",
                    });
                }
                self.inner.update_status_if_pending(update).await
            })
        }

        fn find_pending_jobs<'a>(
            &'a self,
            limit: u64,
            kinds: Option<&'a [Kind]>,
        ) -> StorageFuture<'a, Vec<DvmJob>> {
            self.inner.find_pending_jobs(limit, kinds)
        }

        fn find_claimable_jobs<'a>(
            &'a self,
            limit: u64,
            kinds: Option<&'a [Kind]>,
        ) -> StorageFuture<'a, Vec<DvmJob>> {
            Box::pin(async move {
                let override_candidates = self
                    .claimable_override
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                if let Some(candidates) = override_candidates {
                    return Ok(candidates);
                }
                self.inner.find_claimable_jobs(limit, kinds).await
            })
        }
    }

    fn job_status(jobs: &InMemoryDvmJobRepository, id: EventId) -> DvmJobStatus {
        jobs.jobs()
            .into_iter()
            .find(|job| job.id == id)
            .expect("the job is stored")
            .status
    }

    async fn await_true(what: &str, mut condition: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what}"));
    }

    async fn await_recorded(record: &std::path::Path, id: EventId) {
        let target = id.to_string();

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(content) = std::fs::read_to_string(record)
                    && content.lines().any(|line| {
                        serde_json::from_str::<serde_json::Value>(line).is_ok_and(|value| {
                            value.get("id").and_then(serde_json::Value::as_str)
                                == Some(target.as_str())
                        })
                    })
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the replacement child received the job");
    }

    #[tokio::test]
    async fn an_old_childs_exit_after_the_next_dispatch_tick_does_not_clear_the_new_job() {
        let directory = tempfile::tempdir().expect("a temporary directory");
        let record = directory.path().join("requests.jsonl");
        let script = format!(
            "while IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; printf '%s\\n' \"$line\"; done",
            record.display()
        );
        let first = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "first");
        let second = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "second");
        let job_one = job_for(&first);
        let job_two = job_for(&second);
        let (orchestrator, jobs) = build_test_orchestrator(
            vec![first, second],
            vec![job_one.clone(), job_two.clone()],
            &script,
        );

        orchestrator.dispatch_next().await;
        assert_eq!(jobs.assigned(), vec![(job_one.id, 0)]);
        assert!(orchestrator.child_is_live().await, "job 1's child is alive");

        orchestrator.kill_worker().await;
        assert!(!orchestrator.child_is_live().await, "the kill is pending");

        // The next dispatch tick runs before the old child's Exit is consumed.
        orchestrator.dispatch_next().await;

        assert_eq!(
            job_status(&jobs, job_two.id),
            DvmJobStatus::Submitted,
            "job 2 stays submitted while the old child's Exit is pending"
        );
        assert_eq!(
            jobs.assigned(),
            vec![(job_one.id, 0)],
            "no replacement claimed job 2 while the old child's Exit is pending"
        );

        // Deliver the old child's Exit after that dispatch tick.
        orchestrator.handle_exit(Some(0), None).await;

        let updates = jobs.updates();
        assert_eq!(updates.len(), 1, "only job 1 is failed by the old exit");
        assert_eq!(updates[0].id, job_one.id);
        assert_eq!(updates[0].status, DvmJobStatus::Failed);
        assert_eq!(
            updates[0].error,
            FieldUpdate::Set("worker exited (code=0, signal=null)".to_owned())
        );
        assert_eq!(
            job_status(&jobs, job_two.id),
            DvmJobStatus::Submitted,
            "job 2 is untouched by the old child's exit"
        );

        // The next tick may now install a replacement and dispatch job 2 to it.
        orchestrator.dispatch_next().await;

        assert!(
            orchestrator.child_is_live().await,
            "a replacement child is installed after the old Exit"
        );
        assert_eq!(
            jobs.assigned(),
            vec![(job_one.id, 0), (job_two.id, 0)],
            "job 2 is assigned to the replacement"
        );
        assert_eq!(job_status(&jobs, job_two.id), DvmJobStatus::PickedUp);
        assert!(
            orchestrator
                .pending
                .lock()
                .expect("pending")
                .contains_key(&job_two.id),
            "job 2 is in flight on the replacement"
        );
        await_recorded(&record, job_two.id).await;
        assert!(
            jobs.updates().iter().all(|update| update.id != job_two.id),
            "the old child's exit never records a failure for the new job"
        );
    }

    #[tokio::test]
    async fn send_line_does_not_write_to_a_kill_pending_child() {
        let mut process = tokio::process::Command::new("sh")
            .args(["-c", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the child spawns");
        let stdin = process.stdin.take().expect("the child stdin");
        let (orchestrator, _jobs) = build_test_orchestrator(Vec::new(), Vec::new(), "cat");
        let (_exit, exit) = tokio::sync::watch::channel(false);
        *orchestrator.child.lock().await = Some(WorkerHandle {
            stdin,
            kill: None,
            exit,
        });

        assert!(
            !orchestrator.send_line("request").await,
            "a child awaiting its kill is not written to"
        );
        let _ = process.kill().await;
    }

    #[tokio::test]
    async fn an_aborted_run_fails_a_job_claimed_before_the_source_event_read() {
        let event = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let job = job_for(&event);
        let events = InMemoryEventRepository::with_events(vec![event]);
        let _gate = events.gate_reads();
        let jobs = InMemoryDvmJobRepository::new();
        jobs.set_jobs(vec![job.clone()]);
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "sleep 60",
        );
        let run = tokio::spawn(Arc::clone(&orchestrator).run(ShutdownState::new()));

        await_true(
            "the dispatch claims the job before the gated source read",
            || {
                orchestrator
                    .claimed
                    .lock()
                    .expect("claimed")
                    .contains_key(&job.id)
            },
        )
        .await;
        assert_eq!(job_status(&jobs, job.id), DvmJobStatus::PickedUp);

        run.abort();
        let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
        await_true("the claimed job becomes terminal Failed", || {
            job_status(&jobs, job.id) == DvmJobStatus::Failed
        })
        .await;
        let failure = jobs
            .updates()
            .into_iter()
            .find(|update| update.id == job.id)
            .expect("the failed update");
        assert_eq!(
            failure.error,
            FieldUpdate::Set("worker shutting down".to_owned())
        );
    }

    #[tokio::test]
    async fn an_aborted_post_commit_publication_keeps_the_job_completed() {
        let event = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let job = job_for(&event);
        let events = InMemoryEventRepository::with_events(vec![event]);
        let inner = InMemoryDvmJobRepository::new();
        inner.set_jobs(vec![job.clone()]);
        let jobs = PausingJobs::new(Arc::clone(&inner));
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "cat",
        );
        jobs.pause_after_next_update();
        let run = tokio::spawn(Arc::clone(&orchestrator).run(ShutdownState::new()));

        tokio::time::timeout(Duration::from_secs(5), jobs.entered_after_update.notified())
            .await
            .expect("the result publication pauses after committing its completion");
        let committed = inner
            .jobs()
            .into_iter()
            .find(|stored| stored.id == job.id)
            .expect("the job is stored");
        assert_eq!(committed.status, DvmJobStatus::Completed);
        let result_event_id = committed
            .result_event_id
            .expect("the result event id is recorded");
        assert!(
            orchestrator
                .pending
                .lock()
                .expect("pending")
                .contains_key(&job.id),
            "the job is still tracked after the completion commits"
        );

        run.abort();
        let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
        await_true("the cleanup releases the pending job", || {
            orchestrator.pending.lock().expect("pending").is_empty()
        })
        .await;

        let stored = inner
            .jobs()
            .into_iter()
            .find(|stored| stored.id == job.id)
            .expect("the job is stored");
        assert_eq!(
            stored.status,
            DvmJobStatus::Completed,
            "cleanup does not overwrite the committed completion"
        );
        assert_eq!(stored.result_event_id, Some(result_event_id));
        assert_eq!(stored.error, None);
        assert!(
            inner
                .updates()
                .iter()
                .all(|update| update.status == DvmJobStatus::Completed),
            "no failed or timed-out update is applied: {:?}",
            inner.updates()
        );
    }

    #[tokio::test]
    async fn an_aborted_result_publication_fails_the_job_on_cleanup() {
        let event = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let job = job_for(&event);
        let events = InMemoryEventRepository::with_events(vec![event]);
        let inner = InMemoryDvmJobRepository::new();
        inner.set_jobs(vec![job.clone()]);
        let jobs = PausingJobs::new(Arc::clone(&inner));
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "cat",
        );
        jobs.pause_next_update();
        let run = tokio::spawn(Arc::clone(&orchestrator).run(ShutdownState::new()));

        tokio::time::timeout(Duration::from_secs(5), jobs.entered_update.notified())
            .await
            .expect("the result publication pauses in its status update");
        assert!(
            orchestrator
                .pending
                .lock()
                .expect("pending")
                .contains_key(&job.id),
            "the job stays tracked while its result is published"
        );

        run.abort();
        let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
        await_true("the job becomes terminal Failed", || {
            job_status(&inner, job.id) == DvmJobStatus::Failed
        })
        .await;
        let failure = inner
            .updates()
            .into_iter()
            .find(|update| update.id == job.id)
            .expect("the failed update");
        assert_eq!(failure.status, DvmJobStatus::Failed);
        assert_eq!(
            failure.error,
            FieldUpdate::Set("worker shutting down".to_owned())
        );
    }

    async fn assert_paused_drain_retries(script: &str, from_exit: bool) {
        let first = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "first");
        let second = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "second");
        let job_one = job_for(&first);
        let job_two = job_for(&second);
        let events = InMemoryEventRepository::with_events(vec![first, second]);
        let inner = InMemoryDvmJobRepository::new();
        inner.set_jobs(vec![job_one.clone(), job_two.clone()]);
        let jobs = PausingJobs::new(Arc::clone(&inner));
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            script,
        );
        let shutdown = ShutdownState::new();
        if from_exit {
            jobs.pause_next_update();
        }
        let run = tokio::spawn(Arc::clone(&orchestrator).run(shutdown.clone()));

        if from_exit {
            tokio::time::timeout(Duration::from_secs(5), jobs.entered_update.notified())
                .await
                .expect("the exit drain pauses in its failure update");
        } else {
            await_true("both jobs are pending", || {
                orchestrator.pending.lock().expect("pending").len() == 2
            })
            .await;
            jobs.pause_next_update();
            shutdown.begin_draining();
            tokio::time::timeout(Duration::from_secs(5), jobs.entered_update.notified())
                .await
                .expect("the drain pauses in its failure update");
        }
        assert_eq!(
            orchestrator.pending.lock().expect("pending").len(),
            2,
            "both pending jobs stay tracked while the first failure update is paused"
        );

        run.abort();
        let _ = tokio::time::timeout(Duration::from_secs(5), run).await;
        await_true("both jobs become terminal Failed", || {
            [job_one.id, job_two.id]
                .into_iter()
                .all(|id| job_status(&inner, id) == DvmJobStatus::Failed)
        })
        .await;
        for id in [job_one.id, job_two.id] {
            let failure = inner
                .updates()
                .into_iter()
                .find(|update| update.id == id)
                .expect("the failed update");
            assert_eq!(
                failure.error,
                FieldUpdate::Set("worker shutting down".to_owned())
            );
        }
    }

    #[tokio::test]
    async fn an_aborted_drain_keeps_pending_jobs_visible_to_the_cleanup_retry() {
        assert_paused_drain_retries("sleep 60", false).await;
    }

    #[tokio::test]
    async fn an_aborted_exit_drain_keeps_pending_jobs_visible_to_the_cleanup_retry() {
        assert_paused_drain_retries("read a; read b", true).await;
    }

    #[tokio::test]
    async fn dispatch_does_not_attempt_picked_up_rows_or_retry_a_refused_job_in_the_same_tick() {
        let first = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "first");
        let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let submitted = job_for(&request);
        let mut seeded = Vec::new();
        for byte in 1..=19u8 {
            let mut job = job_for(&first);
            job.id = EventId::from_byte_array([byte; 32]);
            job.status = DvmJobStatus::PickedUp;
            job.worker_index = Some(0);
            job.picked_up_at = Some(chrono::Utc::now());
            seeded.push(job);
        }
        seeded.push(submitted.clone());
        let events = InMemoryEventRepository::with_events(vec![first, request]);
        let inner = InMemoryDvmJobRepository::new();
        inner.set_jobs(seeded);
        let jobs = CountingJobs::new(Arc::clone(&inner));
        jobs.refuse(submitted.id);
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "sleep 60",
        );

        orchestrator.dispatch_next().await;

        assert_eq!(
            jobs.assign_calls(),
            vec![submitted.id],
            "picked-up rows are skipped and the refused submitted row is tried once"
        );
        assert!(
            orchestrator.pending.lock().expect("pending").is_empty(),
            "a refused job is not left tracked"
        );
        assert_eq!(
            inner.claimable_calls(),
            vec![(DISPATCH_BATCH_SIZE, None)],
            "one bounded claimable query serves the tick"
        );
        assert!(
            inner.pending_calls().is_empty(),
            "dispatch never calls the shared pending query"
        );
        orchestrator.kill_worker().await;
    }

    #[tokio::test]
    async fn dispatch_reads_at_most_one_claimable_page_past_a_picked_up_backlog() {
        let older = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "older");
        let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let submitted = job_for(&request);
        let mut seeded = Vec::new();
        for byte in 1..=50u8 {
            let mut job = job_for(&older);
            job.id = EventId::from_byte_array([byte; 32]);
            job.status = DvmJobStatus::PickedUp;
            job.worker_index = Some(0);
            job.picked_up_at = Some(chrono::Utc::now());
            seeded.push(job);
        }
        seeded.push(submitted.clone());
        let events = InMemoryEventRepository::with_events(vec![older, request]);
        let jobs = InMemoryDvmJobRepository::new();
        jobs.set_jobs(seeded);
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "sleep 60",
        );

        orchestrator.dispatch_next().await;

        assert_eq!(
            jobs.assigned(),
            vec![(submitted.id, 0)],
            "the submitted job behind fifty picked-up rows is assigned"
        );
        assert_eq!(
            jobs.claimable_calls(),
            vec![(DISPATCH_BATCH_SIZE, None)],
            "one bounded claimable page reads the submitted job"
        );
        assert!(
            jobs.pending_calls().is_empty(),
            "dispatch never calls the shared pending query"
        );
        assert!(
            orchestrator
                .pending
                .lock()
                .expect("pending")
                .contains_key(&submitted.id),
            "the submitted job is in flight"
        );

        orchestrator.dispatch_next().await;

        assert_eq!(
            jobs.assigned(),
            vec![(submitted.id, 0)],
            "a tick with only picked-up rows assigns nothing"
        );
        assert_eq!(
            jobs.claimable_calls(),
            vec![(DISPATCH_BATCH_SIZE, None), (DISPATCH_BATCH_SIZE, None)],
            "each tick makes one bounded claimable query without growing"
        );
        assert!(
            jobs.pending_calls().is_empty(),
            "dispatch never calls the shared pending query"
        );
        orchestrator.kill_worker().await;
    }

    #[tokio::test]
    async fn dispatch_source_missing_retries_retained_failures() {
        let retained_event = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "retained");
        let mut retained_job = job_for(&retained_event);
        retained_job.status = DvmJobStatus::PickedUp;
        retained_job.worker_index = Some(0);
        retained_job.picked_up_at = Some(chrono::Utc::now());
        let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let job = job_for(&request);
        let inner = InMemoryDvmJobRepository::new();
        inner.set_jobs(vec![retained_job.clone(), job.clone()]);
        let jobs = CountingJobs::new(Arc::clone(&inner));
        jobs.fail_next_cleanup_write();
        let events = InMemoryEventRepository::with_events(Vec::new());
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "sleep 60",
        );
        orchestrator.handoff.retain(DvmJobUpdate {
            id: retained_job.id,
            status: DvmJobStatus::Failed,
            result_event_id: FieldUpdate::Absent,
            error: FieldUpdate::Set("worker timeout".to_owned()),
        });

        orchestrator.dispatch_next().await;

        assert_eq!(
            job_status(&inner, retained_job.id),
            DvmJobStatus::Failed,
            "the source-missing cleanup pass retries the retained failure after the tick-start write failed"
        );
        let retained_failure = inner
            .updates()
            .into_iter()
            .find(|update| update.id == retained_job.id)
            .expect("the retained failure is written");
        assert_eq!(
            retained_failure.error,
            FieldUpdate::Set("worker timeout".to_owned())
        );
        assert!(
            orchestrator.handoff.retained().is_empty(),
            "a reconciled retained entry leaves the ledger"
        );
        assert_eq!(job_status(&inner, job.id), DvmJobStatus::Failed);
        let job_failure = inner
            .updates()
            .into_iter()
            .find(|update| update.id == job.id)
            .expect("the source-missing failure is written");
        assert_eq!(
            job_failure.error,
            FieldUpdate::Set("source event not found".to_owned())
        );
        orchestrator.kill_worker().await;
    }

    #[tokio::test]
    async fn dispatch_send_failure_retries_retained_failures() {
        let retained_event = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "retained");
        let mut retained_job = job_for(&retained_event);
        retained_job.status = DvmJobStatus::PickedUp;
        retained_job.worker_index = Some(0);
        retained_job.picked_up_at = Some(chrono::Utc::now());
        let request =
            testing::signed_event(&SECRET, Kind(5100), Vec::new(), &"x".repeat(512 * 1024));
        let job = job_for(&request);
        let inner = InMemoryDvmJobRepository::new();
        inner.set_jobs(vec![retained_job.clone(), job.clone()]);
        let jobs = CountingJobs::new(Arc::clone(&inner));
        jobs.fail_next_cleanup_write();
        let events = InMemoryEventRepository::with_events(vec![request]);
        let orchestrator = orchestrator_over_with_timeout(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "sleep 60",
            Some(Duration::from_millis(100)),
        );
        orchestrator.handoff.retain(DvmJobUpdate {
            id: retained_job.id,
            status: DvmJobStatus::Failed,
            result_event_id: FieldUpdate::Absent,
            error: FieldUpdate::Set("worker timeout".to_owned()),
        });

        orchestrator.dispatch_next().await;

        assert_eq!(
            job_status(&inner, retained_job.id),
            DvmJobStatus::Failed,
            "the send-failure cleanup pass retries the retained failure after the tick-start write failed"
        );
        assert!(
            orchestrator.handoff.retained().is_empty(),
            "a reconciled retained entry leaves the ledger"
        );
        let job_failure = inner
            .updates()
            .into_iter()
            .find(|update| update.id == job.id)
            .expect("the send failure is written");
        assert_eq!(job_failure.status, DvmJobStatus::Failed);
        match job_failure.error {
            FieldUpdate::Set(message) => assert!(
                message.contains("unable to send job to worker process"),
                "{message}"
            ),
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dispatch_attempts_at_most_one_batch_and_once_per_submitted_id() {
        let event = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let mut candidates = Vec::new();
        for byte in 1..=11u8 {
            let mut job = job_for(&event);
            job.id = EventId::from_byte_array([byte; 32]);
            candidates.push(job);
        }
        let duplicate = candidates[0].clone();
        candidates.insert(1, duplicate);
        let inner = InMemoryDvmJobRepository::new();
        let jobs = CountingJobs::new(Arc::clone(&inner));
        for candidate in &candidates {
            jobs.refuse(candidate.id);
        }
        jobs.return_claimable(candidates);
        let events = InMemoryEventRepository::with_events(Vec::new());
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "sleep 60",
        );

        orchestrator.dispatch_next().await;

        let expected: Vec<EventId> = (1..=9u8)
            .map(|byte| EventId::from_byte_array([byte; 32]))
            .collect();
        assert_eq!(
            jobs.assign_calls(),
            expected,
            "one tick examines at most DISPATCH_BATCH_SIZE rows and tries each submitted id once"
        );
        orchestrator.kill_worker().await;
    }

    #[tokio::test]
    async fn shutdown_without_a_child_returns_promptly() {
        let events = InMemoryEventRepository::with_events(Vec::new());
        let jobs = InMemoryDvmJobRepository::new();
        let orchestrator = orchestrator_over(
            Arc::clone(&events) as Arc<dyn EventRepository>,
            Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
            "sleep 60",
        );

        tokio::time::timeout(Duration::from_secs(1), orchestrator.shutdown_worker())
            .await
            .expect("shutdown does not wait for a child that was never started");
    }

    /// Overlapping cleanups keep the waiter pending until the last registration drops.
    #[tokio::test]
    async fn cleanup_registrations_keep_the_waiter_pending_until_every_cleanup_finishes() {
        let handoff = WorkerHandoff::new();
        let first = handoff.begin_cleanup();
        let second = handoff.begin_cleanup();

        drop(first);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), handoff.wait_cleanup_idle())
                .await
                .is_err(),
            "one cleanup registration is still active"
        );

        let waiting = tokio::spawn({
            let handoff = Arc::clone(&handoff);
            async move { handoff.wait_cleanup_idle().await }
        });
        drop(second);
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("the waiter resolves once every cleanup has dropped")
            .expect("the waiter task joins");
    }

    #[tokio::test]
    async fn in_memory_claimable_page_honours_status_kind_and_limit() {
        let event = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
        let mut submitted_5100 = job_for(&event);
        submitted_5100.id = EventId::from_byte_array([1; 32]);
        let mut submitted_6000 = job_for(&event);
        submitted_6000.id = EventId::from_byte_array([2; 32]);
        submitted_6000.kind = Kind(6_000);
        let mut picked_up = job_for(&event);
        picked_up.id = EventId::from_byte_array([3; 32]);
        picked_up.status = DvmJobStatus::PickedUp;
        let jobs = InMemoryDvmJobRepository::new();
        jobs.set_jobs(vec![submitted_5100, submitted_6000, picked_up]);

        assert!(
            jobs.find_claimable_jobs(0, None).await.unwrap().is_empty(),
            "a zero limit returns no claimable row"
        );
        let limited = jobs.find_claimable_jobs(1, None).await.unwrap();
        assert_eq!(limited.len(), 1, "the limit caps the claimable page");
        assert_eq!(limited[0].status, DvmJobStatus::Submitted);
        let filtered = jobs
            .find_claimable_jobs(10, Some(&[Kind(6_000)]))
            .await
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].kind, Kind(6_000));
        let unfiltered = jobs.find_claimable_jobs(10, Some(&[])).await.unwrap();
        assert_eq!(unfiltered.len(), 2, "an empty kind filter means no filter");
        assert!(
            unfiltered
                .iter()
                .all(|job| job.status == DvmJobStatus::Submitted),
            "picked-up rows are never claimable"
        );
    }
}
