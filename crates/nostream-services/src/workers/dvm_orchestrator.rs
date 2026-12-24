//! `dvm-orchestrator-worker.ts`: one long-lived worker process per configured
//! `dvm.workers[i]`, multiplexing jobs over one newline-delimited-JSON stdin/stdout pipe.
//!
//! A dispatch tick assigns a pending job, reads its source event and writes the request; a
//! reply correlates by id; a timeout fails the job and kills the process; an exit fails
//! every in-flight job; a shutdown fails them with `worker shutting down` before killing.
//!
//! A kill request (timeout, write timeout or shutdown) holds the child slot and dispatch
//! behind the old child's `Exit`: no replacement child is spawned, and no job is assigned or
//! written, until that `Exit` has been consumed. Dispatch pages past unclaimable `PickedUp`
//! rows in growing requests until it claims a `Submitted` job or the repository returns fewer
//! rows than requested. Every [`dvm_specs`] factory invocation builds a fresh orchestrator, so
//! a restarted run starts a new child. A run that ends without the drain (its future is
//! dropped, aborted or panics) kills the child it started and fails its in-flight jobs with
//! `worker shutting down`. When stdout closes before the child exits, a kill request still
//! reaches the child (`#1102`).

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{broadcast, mpsc, oneshot};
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
use crate::scheduler::WorkerSpec;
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
    child: tokio::sync::Mutex<Option<WorkerHandle>>,
    events: mpsc::UnboundedSender<WorkerEvent>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<WorkerEvent>>>,
    running: AtomicBool,
    closing: AtomicBool,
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
            child: tokio::sync::Mutex::new(None),
            events,
            receiver: Mutex::new(Some(receiver)),
            running: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        }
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
        let events = self.events.clone();
        tokio::spawn(drive_worker(process, stdout, killed, events));

        *slot = Some(WorkerHandle {
            stdin,
            kill: Some(kill),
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
        self.ensure_worker().await;

        if !self.child_is_live().await {
            return;
        }

        let mut selected = None;
        let mut limit = DISPATCH_BATCH_SIZE;

        loop {
            let candidates = match self
                .stores
                .dvm_jobs
                .find_pending_jobs(limit, self.config.kinds.as_deref())
                .await
            {
                Ok(candidates) => candidates,
                Err(error) => {
                    tracing::error!(error = %error, "unable to read pending dvm jobs");
                    return;
                }
            };
            let returned = candidates.len() as u64;

            for candidate in candidates {
                match self
                    .stores
                    .dvm_jobs
                    .assign_worker(&candidate.id, self.config.index)
                    .await
                {
                    Ok(true) => {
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

            if selected.is_some() || returned < limit {
                break;
            }

            let next = limit.saturating_mul(2);
            if next == limit {
                break;
            }
            limit = next;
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
            self.fail_job(&job_id, "source event not found", false)
                .await;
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

        let message = serde_json::json!({
            "id": request.id.to_string(),
            "kind": request.kind.0,
            "pubkey": request.pubkey.to_string(),
            "tags": request.tags,
            "content": request.content,
        });

        if !self.send_line(&message.to_string()).await {
            timer.abort();
            self.pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&job_id);
            self.fail_job(&job_id, "unable to send job to worker process", false)
                .await;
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

        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id);

        let Some(pending) = pending else {
            // A reply for a job this process no longer tracks: dropped, not an error.
            return;
        };

        pending.timeout.abort();

        let content = message
            .get("content")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| message.to_string());

        self.publish_result(&pending.job, &pending.request, content)
            .await;
    }

    async fn handle_timeout(&self, id: &EventId) {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);

        if pending.is_none() {
            return;
        }

        self.fail_job(id, "worker timeout", true).await;
        self.kill_worker().await;
    }

    /// Consumes the exiting child's `Exit`: frees its slot and fails its in-flight jobs.
    async fn handle_exit(&self, code: Option<i32>, signal: Option<i32>) {
        {
            let mut slot = self.child.lock().await;
            *slot = None;
        }

        let pending: Vec<PendingJob> = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(_, pending)| pending)
            .collect();

        for pending in pending {
            pending.timeout.abort();
            self.fail_job(
                &pending.job.id,
                &format!(
                    "worker exited (code={}, signal={})",
                    display_option(code),
                    display_option(signal)
                ),
                false,
            )
            .await;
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

        if let Err(error) = self.stores.dvm_jobs.update_status(&update).await {
            tracing::error!(job_id = %id, error = %error, "unable to record a failed dvm job");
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
            self.fail_job(
                &job.id,
                &format!("unable to publish result: {error}"),
                false,
            )
            .await;
        }
    }

    /// Fails every in-flight job, then kills the child. The run loop calls this on drain.
    pub async fn shutdown_worker(&self) {
        self.closing.store(true, Ordering::SeqCst);

        let pending: Vec<PendingJob> = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(_, pending)| pending)
            .collect();

        for pending in pending {
            pending.timeout.abort();
            self.fail_job(&pending.job.id, "worker shutting down", false)
                .await;
        }

        self.kill_worker().await;
    }

    /// The orchestrator's loop: a dispatch tick, replies, timeouts and exits.
    pub async fn run(self: Arc<Self>, shutdown: ShutdownState) -> Result<(), ServicesError> {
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
            disarmed: false,
        };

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
/// the drain on the runtime, so an aborted, dropped or panicking run still kills its child and
/// fails its in-flight jobs with `worker shutting down`.
struct RunGuard {
    orchestrator: Arc<DvmOrchestrator>,
    disarmed: bool,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let orchestrator = Arc::clone(&self.orchestrator);
            handle.spawn(async move {
                orchestrator.shutdown_worker().await;
            });
        }
    }
}

/// The child's driver: read stdout lines into the channel, kill on request, then report the
/// exit. Holding `Child` here is what lets both a kill and a wait happen in one place.
async fn drive_worker(
    mut process: Child,
    stdout: tokio::process::ChildStdout,
    mut killed: oneshot::Receiver<()>,
    events: mpsc::UnboundedSender<WorkerEvent>,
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
/// Each invocation of the returned factory builds a fresh [`DvmOrchestrator`] (its own event
/// channel and state), so a restarted run starts a new child and dispatches again. A kill
/// holds the worker's slot and dispatch until the old child's `Exit` is consumed; dispatch
/// pages past unclaimable `PickedUp` rows; a run ending without the drain kills its child and
/// fails its in-flight jobs with `worker shutting down`; and a child whose stdout closes is
/// still reachable by the kill request (`#1102`).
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

        installed.push(WorkerSpec::new(
            "dvm-orchestrator",
            Box::new(move |shutdown| {
                let orchestrator = Arc::new(DvmOrchestrator::new(
                    Arc::clone(&context.settings),
                    Arc::clone(&context.stores),
                    Arc::clone(&context.keys),
                    Arc::clone(&context.clock),
                    context.hub.clone(),
                    config.clone(),
                    Duration::from_millis(DEFAULT_POLL_INTERVAL_MS),
                ));
                Box::pin(orchestrator.run(shutdown))
            }),
        ));
    }

    Ok(installed)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::sync::Arc;
    use std::time::Duration;

    use nostream_core::event::{Event, EventId, Kind};
    use nostream_core::relay_key::RelayKeySource;
    use nostream_storage::repositories::{
        DvmJob, DvmJobRepository, DvmJobStatus, EventRepository, FieldUpdate,
    };
    use tokio::sync::broadcast;

    use super::{DvmOrchestrator, DvmWorkerConfig};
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

    fn build_test_orchestrator(
        seeded_events: Vec<Event>,
        seeded_jobs: Vec<DvmJob>,
        script: &str,
    ) -> (Arc<DvmOrchestrator>, Arc<InMemoryDvmJobRepository>) {
        let events = InMemoryEventRepository::with_events(seeded_events);
        let jobs = InMemoryDvmJobRepository::new();
        jobs.set_jobs(seeded_jobs);
        let stores = Arc::new(ServiceStores {
            events: Arc::clone(&events) as Arc<dyn EventRepository>,
            users: InMemoryUserRepository::new(),
            invoices: InMemoryInvoiceRepository::new(),
            nip05: InMemoryNip05Repository::new(),
            dvm_jobs: Arc::clone(&jobs) as Arc<dyn DvmJobRepository>,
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
        let orchestrator = Arc::new(DvmOrchestrator::new(
            Arc::new(testing::settings()),
            stores,
            Arc::new(RelayKeySource::from_values(Some("01".repeat(32)), None)),
            testing::clock(1_700_000_000_000),
            hub,
            config,
            Duration::from_millis(25),
        ));

        (orchestrator, jobs)
    }

    fn job_status(jobs: &InMemoryDvmJobRepository, id: EventId) -> DvmJobStatus {
        jobs.jobs()
            .into_iter()
            .find(|job| job.id == id)
            .expect("the job is stored")
            .status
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
}
