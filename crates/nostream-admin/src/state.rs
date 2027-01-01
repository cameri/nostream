//! The state every admin handler is handed: where the settings live, the shared secret, the
//! repository bundle, the HTTP and NIP-05 seams, the clock, the resources root, and the
//! process-local tables that replace the capture's Redis (ADR 0010's assignment, decision D2).
//!
//! Settings are **read per request** (D8): the capture's `loadMergedSettings()` re-reads the
//! files on every call, and a per-request read makes the console's own view correct after a
//! `PATCH` with no shared mutable cache.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nostream_config::{
    Issue, Settings, SettingsPaths, fit, load_defaults, load_user_settings, merge,
};
use nostream_core::Clock;
use nostream_core::nip05::Nip05Fetch;
use nostream_core::random::{RandomSource, SystemRandom};
use nostream_relay::limits::{Limiter, RateLimitConfig, RateLimiter, strategy_from_settings};
use nostream_services::{HttpClient, ServiceStores};
use nostream_storage::error::EscapedStr;
use nostream_storage::repositories::EventPurgeCounts;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AdminError, EscapedAdminError, InternalFailure};

/// The heartbeat TTL every monitored row is judged against (`ADMIN_OPS_HEARTBEAT_TTL_SECONDS`,
/// `src/utils/admin-ops-store.ts:9`).
pub const HEARTBEAT_TTL_SECONDS: u64 = 120;

/// How often the daemon republishes the `maintenance` heartbeat
/// (`ADMIN_OPS_HEARTBEAT_INTERVAL_MS`).
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(45_000);

/// The stored admin audit entries (`MAX_ADMIN_AUDIT_ENTRIES`).
pub const MAX_AUDIT_ENTRIES: usize = 2_000;

/// How many entries the file gains between compactions: the append that brings it to 4,000
/// compacts it to the newest `MAX_AUDIT_ENTRIES`, so with one writer, while compactions succeed,
/// the file never holds more than 4,000 entries.
pub const AUDIT_COMPACT_EVERY: usize = 2_000;

/// How many staging file names one compaction tries before it fails.
pub const AUDIT_STAGING_ATTEMPTS: u64 = 5;

/// How many logins may hold a scrypt verification at once. The work runs on the blocking
/// pool, so a burst queues here rather than taking every runtime worker.
pub const MAX_CONCURRENT_LOGIN_VERIFICATIONS: usize = 4;

/// How long a login may wait for a verification permit before it is refused (D24). The bound
/// caps the wait, not an attempt: it sits below one release-profile verification (3.31–3.46 s)
/// and above one dev (1.77 s) verification, about two test-profile (1.5 s) ones, so a burst
/// that frees a permit inside the bound still signs in and a deeper queue is answered rather
/// than left to wait.
pub const LOGIN_VERIFICATION_WAIT: Duration = Duration::from_secs(3);

/// The outbox event type a settings write enqueues (`OperatorNotificationEventType.SETTINGS_CHANGED`).
pub const SETTINGS_CHANGED: &str = "settings.changed";

/// One worker heartbeat (`AdminOpsWorkerHeartbeat`, `src/@types/admin-ops.ts:1-8`).
///
/// `Deserialize` is the status document's reader: it validates a published heartbeat rather
/// than trusting it, and no serialized field changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHeartbeat {
    pub r#type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_finished_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub updated_at: String,
}

impl WorkerHeartbeat {
    /// The capture's row key: `type:index`, or the bare type when there is no index.
    pub fn key(&self) -> String {
        heartbeat_key(&self.r#type, self.index.as_deref())
    }
}

/// `heartbeatKey` (`src/utils/admin-ops-config.ts:74-75`).
pub fn heartbeat_key(worker_type: &str, index: Option<&str>) -> String {
    match index {
        Some(index) if !index.is_empty() => format!("{worker_type}:{index}"),
        _ => worker_type.to_owned(),
    }
}

/// One probe run kept in the history ring (D3: nothing records one in this slice, and the
/// ring exists so #865's run lands in the shape the console reads).
#[derive(Debug, Clone)]
struct ProbeRun {
    at_ms: u64,
    snapshot: Value,
}

/// The probe snapshot and its bounded history (`RelayProbeHistoryStore`).
#[derive(Debug, Default)]
struct ProbeState {
    latest: Option<Value>,
    runs: VecDeque<ProbeRun>,
}

/// The last retention purge a process ran (D3): stamped by the clock, and the counts the store
/// answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceRun {
    pub ran_at: String,
    pub deleted: u64,
    pub expired: u64,
    pub retained: u64,
}

/// What one `AdminState` keeps in process, replacing the capture's Redis keys (D2).
#[derive(Debug)]
pub struct AdminRuntime {
    heartbeats: Mutex<HashMap<String, WorkerHeartbeat>>,
    /// The last purge this process ran, beside the heartbeats and the probe ring (D3).
    maintenance: Mutex<Option<MaintenanceRun>>,
    probe: Mutex<ProbeState>,
    /// `None` until an append counts the file.
    audit: Mutex<Option<AuditFile>>,
    /// The login verification permits (D15).
    login_verifications: Arc<tokio::sync::Semaphore>,
    /// The shared limiter (`nostream_relay::limits`), chosen by
    /// `limits.rateLimiter.strategy` and rebuilt when that setting changes (D14).
    limiter: Mutex<LimiterSlot>,
    /// The last operator fit rendering [`AdminState::settings`] logged (V22). A
    /// last-rendering cell, not a set: `settings()` runs per request (D8), so this is what
    /// keeps one non-fitting document from warning on every admin request.
    fit_log: Mutex<Option<String>>,
    /// The write lock [`AdminState::write`] holds across a settings-mutating route's read →
    /// change → validate → write → audit sequence. The capture's Express handler runs that
    /// sequence synchronously, so two requests cannot interleave; axum runs them
    /// concurrently, so this is what keeps a concurrent save from overwriting another.
    settings_write: tokio::sync::Mutex<()>,
}

impl Default for AdminRuntime {
    fn default() -> Self {
        Self {
            heartbeats: Mutex::new(HashMap::new()),
            maintenance: Mutex::new(None),
            probe: Mutex::new(ProbeState::default()),
            audit: Mutex::new(None),
            login_verifications: Arc::new(tokio::sync::Semaphore::new(
                MAX_CONCURRENT_LOGIN_VERIFICATIONS,
            )),
            limiter: Mutex::new(LimiterSlot::default()),
            fit_log: Mutex::new(None),
            settings_write: tokio::sync::Mutex::new(()),
        }
    }
}

/// The audit file's entries and length as this process last left it.
#[derive(Debug, Clone, Copy)]
struct AuditFile {
    entries: usize,
    len: u64,
}

/// The shared limiter and the strategy it was built for, so a settings change swaps it.
#[derive(Debug, Default)]
struct LimiterSlot {
    limiter: Option<Arc<dyn Limiter>>,
}

impl std::fmt::Debug for AdminState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AdminState")
            .field("paths", &self.paths)
            .field("resources_root", &self.resources_root)
            .field("secret", &self.secret.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

/// The login password verifier: `verify_admin_password_hash` in production, a double in the
/// login pool's tests (D26).
pub type LoginVerifier = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// What the composition root hands [`AdminState::new`].
pub struct AdminStateConfig {
    /// Where the settings files live (`SettingsPaths`).
    pub paths: SettingsPaths,
    /// The directory holding `admin/dashboard.html` and `admin/assets` — `resources`.
    pub resources_root: PathBuf,
    /// `SECRET` as a value. `None` means the environment had none, which makes login and
    /// session minting answer `500` rather than guess.
    pub secret: Option<Vec<u8>>,
    /// The repository bundle the relay and services already share (D7).
    pub stores: Arc<ServiceStores>,
    /// The outbound HTTP seam (`deliver_to_target`).
    pub http: Arc<dyn HttpClient>,
    /// The NIP-05 fetch seam (`nostream_core::nip05::verify`).
    pub fetch: Arc<dyn Nip05Fetch>,
    /// A limiter to run instead of the one `limits.rateLimiter.strategy` builds, which is how
    /// a store whose `hit` fails is exercised. Production passes `None`.
    pub limiter: Option<Arc<dyn Limiter>>,
    /// A password verifier to run instead of scrypt, which is how the wait bound is exercised.
    /// Production passes `None`, which verifies with `verify_admin_password_hash`.
    pub login_verifier: Option<LoginVerifier>,
    /// The one clock; `TestClock` in the admin's tests.
    pub clock: Arc<dyn Clock>,
    /// The Grafana link settings the page template carries (Value 44), resolved from the
    /// environment by the composition root.
    pub grafana: GrafanaSettings,
    /// The metrics stream's interval (Value 27), resolved from
    /// `ADMIN_METRICS_SSE_INTERVAL_MS` by the composition root.
    pub metrics_interval: Duration,
    /// The health snapshot's worker identity (`WORKER_TYPE` / `WORKER_INDEX`).
    pub worker_type: String,
    /// The health snapshot's worker index, when the process has one.
    pub worker_index: Option<String>,
    /// `WORKER_COUNT`, when the operator set it (Value 40).
    pub worker_count_override: Option<u32>,
    /// `ADMIN_PASSWORD` when the environment set a non-empty one (Value 10).
    pub password_override: Option<String>,
    /// The scrape endpoint, when the composition root enabled it. `None` leaves
    /// `<prefix>/metrics` unregistered, so it answers the router's `404` (ADR 0021,
    /// decision 2).
    pub metrics: Option<Arc<PrometheusMetrics>>,
}

/// What one pooled password verification answered (D26).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginVerification {
    /// The password matched the stored hash.
    Verified,
    /// The password did not match: a wrong password, a malformed hash, a panicked verification,
    /// or a closed pool. The login answers `401`.
    Failed,
    /// No permit arrived within [`LOGIN_VERIFICATION_WAIT`]. The login answers `503`.
    Unavailable,
}

/// The scrape endpoint's composition: the bearer token it accepts and the counters it renders.
///
/// Built by the daemon's edge from `METRICS_ENABLED` and `METRICS_TOKEN` (ADR 0021, decision
/// 2); a case constructs it directly. `token: None` is the enabled endpoint with no token
/// configured, which answers `401` to everything.
pub struct PrometheusMetrics {
    pub token: Option<Vec<u8>>,
    pub counters: Arc<nostream_relay::metrics::RelayMetrics>,
    pub connections: Arc<nostream_relay::connection_cap::ConnectionCap>,
}

/// The token is the bearer credential and prints redacted, as `AdminState`'s secret does; the
/// two counters print as their type name, because their own `Debug` dumps every gauge and a
/// log line needs the handle, not its contents.
impl std::fmt::Debug for PrometheusMetrics {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrometheusMetrics")
            .field("token", &self.token.as_ref().map(|_| "***"))
            .field("counters", &"RelayMetrics")
            .field("connections", &"ConnectionCap")
            .finish()
    }
}

/// The Grafana links the dashboard template substitutes (`src/utils/admin-grafana.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrafanaSettings {
    pub base_url: String,
    pub dashboard_uid: String,
    /// Whether `GRAFANA_URL` was set. Without it the dashboard shows no Grafana panels instead
    /// of framing the fallback URL, which has no Grafana behind it in the default deployment.
    pub configured: bool,
}

impl Default for GrafanaSettings {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:7777".to_owned(),
            dashboard_uid: "nostream-overview".to_owned(),
            configured: false,
        }
    }
}

/// The admin surface's state.
pub struct AdminState {
    paths: SettingsPaths,
    resources_root: PathBuf,
    secret: Option<Vec<u8>>,
    stores: Arc<ServiceStores>,
    http: Arc<dyn HttpClient>,
    fetch: Arc<dyn Nip05Fetch>,
    login_verifier: LoginVerifier,
    clock: Arc<dyn Clock>,
    random: Arc<dyn RandomSource>,
    runtime: AdminRuntime,
    started_ms: u64,
    grafana: GrafanaSettings,
    metrics_interval: Duration,
    worker_type: String,
    worker_index: Option<String>,
    worker_count_override: Option<u32>,
    password_override: Option<String>,
    metrics: Option<Arc<PrometheusMetrics>>,
}

impl AdminState {
    /// Builds the state and starts the clock-derived uptime.
    pub fn new(config: AdminStateConfig) -> Self {
        Self::with_random(config, Arc::new(SystemRandom))
    }

    /// Builds the state with an explicit randomness source.
    pub fn with_random(config: AdminStateConfig, random: Arc<dyn RandomSource>) -> Self {
        let started_ms = config.clock.now_ms();
        let runtime = AdminRuntime {
            limiter: Mutex::new(LimiterSlot {
                limiter: config.limiter,
            }),
            ..AdminRuntime::default()
        };
        let login_verifier: LoginVerifier = match config.login_verifier {
            Some(verifier) => verifier,
            None => Arc::new(crate::utils::password::verify_admin_password_hash),
        };
        Self {
            paths: config.paths,
            resources_root: config.resources_root,
            secret: config.secret,
            stores: config.stores,
            http: config.http,
            fetch: config.fetch,
            login_verifier,
            clock: config.clock,
            random,
            runtime,
            started_ms,
            grafana: config.grafana,
            metrics_interval: config.metrics_interval,
            worker_type: config.worker_type,
            worker_index: config.worker_index,
            worker_count_override: config.worker_count_override,
            password_override: config.password_override,
            metrics: config.metrics,
        }
    }

    /// The scrape endpoint, when the composition root enabled it.
    pub fn prometheus_metrics(&self) -> Option<&Arc<PrometheusMetrics>> {
        self.metrics.as_ref()
    }

    /// The resolved settings paths.
    pub fn paths(&self) -> &SettingsPaths {
        &self.paths
    }

    /// The resources root (`resources`).
    pub fn resources_root(&self) -> &Path {
        &self.resources_root
    }

    /// The dashboard template.
    pub fn dashboard_path(&self) -> PathBuf {
        self.resources_root.join("admin").join("dashboard.html")
    }

    /// The assets directory.
    pub fn assets_dir(&self) -> PathBuf {
        self.resources_root.join("admin").join("assets")
    }

    /// The session secret, if the environment carried one.
    pub fn secret(&self) -> Option<&[u8]> {
        self.secret.as_deref()
    }

    /// The repository bundle.
    pub fn stores(&self) -> &Arc<ServiceStores> {
        &self.stores
    }

    /// The outbound HTTP seam.
    pub fn http(&self) -> &Arc<dyn HttpClient> {
        &self.http
    }

    /// The NIP-05 fetch seam.
    pub fn fetch(&self) -> &dyn Nip05Fetch {
        self.fetch.as_ref()
    }

    /// The process clock.
    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// The randomness source.
    pub fn random(&self) -> &Arc<dyn RandomSource> {
        &self.random
    }

    /// The Grafana link settings.
    pub fn grafana(&self) -> &GrafanaSettings {
        &self.grafana
    }

    /// The metrics stream's interval.
    pub fn metrics_interval(&self) -> Duration {
        self.metrics_interval
    }

    /// The health snapshot's worker identity.
    pub fn worker_identity(&self) -> (&str, Option<&str>) {
        (&self.worker_type, self.worker_index.as_deref())
    }

    /// `ADMIN_PASSWORD`, when the environment set a non-empty one.
    pub fn password_override(&self) -> Option<&str> {
        self.password_override.as_deref()
    }

    /// `WORKER_COUNT`, when the operator set it.
    pub fn worker_count_override(&self) -> Option<u32> {
        self.worker_count_override
    }

    /// The process-local tables.
    pub fn runtime(&self) -> &AdminRuntime {
        &self.runtime
    }

    /// Runs one settings write whole. It takes the settings write lock, so two saves cannot
    /// lose one another's change, runs `work` (a route's read → change → validate → write →
    /// audit steps) on the blocking pool, so a slow disk stalls this request and not the
    /// runtime thread every other request shares (#1214), and enqueues the
    /// `settings.changed` payload `work` returns for a change it saved.
    ///
    /// All of that happens in a task of its own, not in the caller's future. A request's
    /// future is dropped when its client goes away and a started blocking closure is not, so
    /// a lock held by the request would be released under a save that is still running, and
    /// the row that save owes would never be enqueued.
    pub async fn write<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&AdminState) -> (Option<serde_json::Value>, T) + Send + 'static,
    ) -> Result<T, AdminError> {
        let state = Arc::clone(self);
        tokio::spawn(async move {
            let _guard = state.runtime.settings_write.lock().await;
            let files = Arc::clone(&state);
            let (payload, out) = tokio::task::spawn_blocking(move || work(&files))
                .await
                .map_err(|source| {
                    AdminError::Internal(InternalFailure::BlockingTaskJoin { source })
                })?;
            if let Some(payload) = payload {
                state.enqueue_settings_changed(payload).await;
            }
            Ok::<T, AdminError>(out)
        })
        .await
        .map_err(|source| AdminError::Internal(InternalFailure::WriteTaskJoin { source }))?
    }

    /// The admin audit file: `<config>/admin-audit.jsonl` (D9).
    pub fn audit_log_path(&self) -> PathBuf {
        self.paths.config_base_dir.join("admin-audit.jsonl")
    }

    /// Whole seconds since the state was built (`process.uptime()` in the capture).
    pub fn uptime_seconds(&self) -> u64 {
        self.clock.now_ms().saturating_sub(self.started_ms) / 1000
    }

    /// The defaults document.
    pub fn defaults_document(&self) -> Result<serde_yaml::Value, AdminError> {
        Ok(load_defaults(&self.paths.default_settings_file)?)
    }

    /// The user's overrides (empty when there are none).
    pub fn user_document(&self) -> Result<serde_yaml::Value, AdminError> {
        Ok(load_user_settings(&self.paths.config_base_dir)?
            .unwrap_or(serde_yaml::Value::Mapping(Default::default())))
    }

    /// The merged, validated settings, read per request (D8).
    ///
    /// This read blocks the caller's thread, and it is left that way on purpose: every
    /// handler reads the settings, from two small files the page cache holds, and the write
    /// routes that do far more file work run it in [`write`](Self::write) (#1214).
    ///
    /// When the operator's document does not fit the typed schema the shipped defaults serve
    /// instead, and the operator's own finding is logged once per rendering: the line says
    /// which document is at fault, and that the defaults are what the surface is reading
    /// (#1473, V21/V22).
    pub fn settings(&self) -> Result<Settings, AdminError> {
        let defaults = self.defaults_document()?;
        let user = self.user_document()?;
        let merged = merge(&defaults, &user);
        let fitted = fit(&merged, &defaults);
        // The walk's findings only: a document that does not fit logs its typed finding once
        // per rendering through `log_fit_issue` below, not again as a walk finding. The crate
        // may not call `validate_document` itself (D51), so the composition's copy of the
        // typed finding is dropped here.
        let mut issues = validate_merged(&merged, &defaults);
        if let Err(typed) = &fitted {
            issues.retain(|issue| issue != typed);
        }
        log_issues(&issues);
        match fitted {
            Ok(settings) => Ok(settings),
            Err(issue) => {
                log_fit_issue(&self.runtime, &issue);
                // The defaults' finding is rendered verbatim here; the log writers escape
                // `AdminError` once through `EscapedAdminError` (ADR 0022 D4).
                fit(&defaults, &defaults).map_err(|issue| {
                    AdminError::Internal(InternalFailure::SettingsDoNotFit { issue })
                })
            }
        }
    }

    /// The merged settings document and the defaults it was merged from.
    pub fn merged_document(&self) -> Result<(serde_yaml::Value, serde_yaml::Value), AdminError> {
        let defaults = self.defaults_document()?;
        let user = self.user_document()?;
        Ok((merge(&defaults, &user), defaults))
    }

    /// The path prefix the surface is mounted at, from `info.relay_url` (D10).
    pub fn path_prefix(&self) -> String {
        match self.settings() {
            Ok(settings) => {
                crate::utils::http::path_prefix_from_relay_url(&settings.info.relay_url)
            }
            Err(error) => {
                tracing::warn!(
                    error = %EscapedAdminError(&error),
                    "the admin surface fell back to an empty path prefix"
                );
                String::new()
            }
        }
    }

    /// Publishes one worker heartbeat, stamped by the clock.
    pub fn publish_heartbeat(&self, worker_type: &str, index: Option<&str>) {
        let now = iso8601(self.clock.now_ms());
        let heartbeat = WorkerHeartbeat {
            r#type: worker_type.to_owned(),
            index: index.map(str::to_owned),
            last_run_started_at: None,
            last_run_finished_at: None,
            last_error: None,
            updated_at: now,
        };
        self.runtime
            .heartbeats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(heartbeat.key(), heartbeat);
    }

    /// The published heartbeats.
    pub fn heartbeats(&self) -> Vec<WorkerHeartbeat> {
        self.runtime
            .heartbeats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Records the retention purge this process just ran, stamping it with the clock and
    /// replacing the previous record — never summing it into one — and answers the record it
    /// stored, so the caller reads back exactly what a later read will.
    ///
    /// The counts arrive as the store's own value rather than three positional numbers: a
    /// transposed `deleted`/`expired` pair is a call the compiler can refuse, one it cannot.
    pub fn record_maintenance_run(&self, counts: EventPurgeCounts) -> MaintenanceRun {
        let run = MaintenanceRun {
            ran_at: iso8601(self.clock.now_ms()),
            deleted: counts.deleted,
            expired: counts.expired,
            retained: counts.retained,
        };
        *self
            .runtime
            .maintenance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(run.clone());
        run
    }

    /// The last purge this process ran; `None` until one records it, which is how "never ran"
    /// stays distinct from "ran and purged nothing".
    pub fn latest_maintenance_run(&self) -> Option<MaintenanceRun> {
        self.runtime
            .maintenance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The latest probe snapshot, if a run recorded one.
    pub fn latest_probe_snapshot(&self) -> Option<Value> {
        self.runtime
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .latest
            .clone()
    }

    /// The probe history, newest first, bounded by the settings' retention.
    pub fn probe_history(&self, limit: usize, retention: ProbeRetention) -> Vec<Value> {
        let now = self.clock.now_ms();
        let mut state = self
            .runtime
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.trim(retention, now);
        state
            .runs
            .iter()
            .rev()
            .take(limit)
            .map(|run| run.snapshot.clone())
            .collect()
    }

    /// Records one probe run as the latest snapshot and appends it to the ring.
    pub fn record_probe_run(&self, snapshot: Value, retention: ProbeRetention) {
        let now = self.clock.now_ms();
        let mut state = self
            .runtime
            .probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.latest = Some(snapshot.clone());
        state.runs.push_back(ProbeRun {
            at_ms: now,
            snapshot,
        });
        state.trim(retention, now);
    }

    /// Counts one hit against a rate-limit key and reports whether it is **limited**.
    ///
    /// The store is the tree's one limiter (`nostream_relay::limits`), and
    /// `limits.rateLimiter.strategy` selects it exactly as `rateLimiterFactory` does — EWMA by
    /// default, the sliding window when the settings say so (D14). The two strategies refuse
    /// differently: EWMA writes the new rate before the verdict, so a refused hit still
    /// advances it; the sliding window records only allowed hits. A limiter that cannot give a
    /// verdict refuses the request, as the wire's connection level does (ADR 0027, D21).
    pub fn hit_rate_limit(&self, settings: &Settings, key: &str, config: &RateLimitConfig) -> bool {
        let wanted = strategy_from_settings(settings);
        let mut slot = self
            .runtime
            .limiter
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.limiter.as_ref().map(|limiter| limiter.strategy()) != Some(wanted) {
            *slot = LimiterSlot {
                limiter: Some(Arc::new(RateLimiter::from_settings(
                    settings,
                    Arc::clone(&self.clock),
                ))),
            };
        }
        let Some(limiter) = slot.limiter.as_ref() else {
            return refuse_unavailable("the admin limiter slot is empty");
        };
        match limiter.hit(key, 1, config) {
            Ok(limited) => limited,
            Err(error) => refuse_unavailable(error),
        }
    }

    /// Appends one admin audit entry: one `write`, and a compaction at 4,000 entries (D9, D16).
    /// An `Err` means the entry was not written; a failed compaction is logged and retried.
    ///
    /// The read-parse-rewrite the first cut did on every call was O(file) per request, and an
    /// unauthenticated `POST /logout` reaches it.
    pub fn append_audit(
        &self,
        action: &str,
        remote_address: Option<&str>,
        detail: Option<Value>,
    ) -> Result<Value, AdminError> {
        let mut known = self
            .runtime
            .audit
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let entry = serde_json::json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "at": iso8601(self.clock.now_ms()),
            "action": action,
        });
        let mut entry = entry;
        if let Value::Object(object) = &mut entry {
            if let Some(address) = remote_address {
                object.insert(
                    "remoteAddress".to_owned(),
                    Value::String(address.to_owned()),
                );
            }
            if let Some(detail) = detail {
                object.insert("detail".to_owned(), detail);
            }
        }

        let path = self.audit_log_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| AdminError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let mut file = open_private(std::fs::OpenOptions::new().create(true).append(true), &path)
            .map_err(|source| AdminError::Io {
            path: path.clone(),
            source,
        })?;
        let metadata = file.metadata().map_err(|source| AdminError::Io {
            path: path.clone(),
            source,
        })?;
        #[cfg(unix)]
        owner_only(&file, &metadata).map_err(|source| AdminError::Io {
            path: path.clone(),
            source,
        })?;
        // Only a regular file is counted and compacted: reading a pipe would block on its writers.
        let found = metadata
            .is_file()
            .then(|| count_audit(&path, *known, metadata.len()))
            .flatten();
        let mut line = format!("{entry}\n");
        if needs_leading_newline(found, metadata.is_file()) {
            line.insert(0, '\n');
        }
        std::io::Write::write_all(&mut file, line.as_bytes()).map_err(|source| AdminError::Io {
            path: path.clone(),
            source,
        })?;
        drop(file);

        *known = found.map(|(before, _)| {
            settle_audit(
                &path,
                AuditFile {
                    entries: before.entries + 1,
                    len: before.len + line.len() as u64,
                },
            )
        });
        Ok(entry)
    }

    /// The clock's current instant, at the millisecond resolution `Clock` exposes.
    pub fn now_utc(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
            i64::try_from(self.clock.now_ms()).unwrap_or(i64::MAX),
        )
        .unwrap_or(chrono::DateTime::UNIX_EPOCH)
    }

    /// Writes the user settings document, copying the previous file into the backups
    /// directory first (R8).
    pub fn save_user_settings(&self, document: &serde_yaml::Value) -> Result<(), AdminError> {
        nostream_config::store::save_with_backup(&self.paths, document, self.now_utc())?;
        Ok(())
    }

    /// Appends one line to `<config>/settings-audit.jsonl` (Value 38).
    pub fn append_settings_audit(&self, entry: serde_json::Value) -> Result<(), AdminError> {
        nostream_config::store::append_audit(&self.paths, &entry)?;
        Ok(())
    }

    /// Enqueues the `settings.changed` outbox row. A failure is logged, never fatal (R8).
    pub async fn enqueue_settings_changed(&self, payload: serde_json::Value) {
        match self
            .stores
            .notification_outbox
            .enqueue(SETTINGS_CHANGED, &payload)
            .await
        {
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(error = %error, "the settings.changed outbox row was not enqueued")
            }
        }
    }

    /// Enqueues any operator-notification row. A failure is logged, never fatal.
    pub async fn enqueue_notification(&self, event_type: &str, payload: serde_json::Value) {
        match self
            .stores
            .notification_outbox
            .enqueue(event_type, &payload)
            .await
        {
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(error = %error, event_type, "an outbox row was not enqueued")
            }
        }
    }

    /// The newest audit entries, newest first, clamped to `[1, 500]`.
    pub fn audit_entries(&self, limit: u64) -> Result<Vec<Value>, AdminError> {
        let clamped = limit.clamp(1, 500) as usize;
        let mut lines = read_audit_lines(&self.audit_log_path())?;
        if lines.len() > MAX_AUDIT_ENTRIES {
            lines.drain(..lines.len() - MAX_AUDIT_ENTRIES);
        }
        Ok(lines.into_iter().rev().take(clamped).collect())
    }

    /// Verifies one password against its stored form on the blocking pool, capped by
    /// [`MAX_CONCURRENT_LOGIN_VERIFICATIONS`] so a burst of logins queues instead of stalling
    /// the runtime that also serves the wire (D15). A login that cannot get a permit within
    /// [`LOGIN_VERIFICATION_WAIT`] answers [`LoginVerification::Unavailable`] rather than
    /// queueing without bound (D24).
    pub async fn verify_admin_password(
        &self,
        password: String,
        stored: String,
    ) -> LoginVerification {
        let _permit = match tokio::time::timeout(
            LOGIN_VERIFICATION_WAIT,
            self.runtime.login_verifications.clone().acquire_owned(),
        )
        .await
        {
            Ok(Ok(permit)) => permit,
            Ok(Err(_closed)) => return LoginVerification::Failed,
            Err(_elapsed) => return LoginVerification::Unavailable,
        };
        let verifier = Arc::clone(&self.login_verifier);
        if tokio::task::spawn_blocking(move || verifier(&password, &stored))
            .await
            .unwrap_or(false)
        {
            LoginVerification::Verified
        } else {
            LoginVerification::Failed
        }
    }
}

/// The probe history's retention (`getNip66HistoryRetention`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeRetention {
    /// `nip66.historyRetentionRuns`; `None` keeps the default of 24.
    pub runs: Option<u64>,
    /// `nip66.historyRetentionHours`; `0` disables age trimming.
    pub hours: Option<u64>,
}

impl ProbeRetention {
    /// The default history size when the setting is absent (`DEFAULT_NIP66_HISTORY_RUNS`).
    pub const DEFAULT_RUNS: usize = 24;
    /// The cap a single history read may ask for (`MAX_PROBE_HISTORY_API_LIMIT`).
    pub const MAX_API_LIMIT: usize = 500;

    /// The effective run cap.
    pub fn run_cap(self) -> usize {
        match self.runs {
            Some(runs) if runs > 0 => usize::try_from(runs).unwrap_or(usize::MAX),
            _ => Self::DEFAULT_RUNS,
        }
    }
}

impl ProbeState {
    fn trim(&mut self, retention: ProbeRetention, now_ms: u64) {
        let cap = retention.run_cap();
        while self.runs.len() > cap {
            self.runs.pop_front();
        }
        if let Some(hours) = retention.hours
            && hours > 0
        {
            let cutoff = now_ms.saturating_sub(hours.saturating_mul(3_600_000));
            while let Some(front) = self.runs.front() {
                if front.at_ms < cutoff {
                    self.runs.pop_front();
                } else {
                    break;
                }
            }
        }
    }
}

/// Fail closed: a limiter that cannot give a verdict refuses the request, and the one site
/// both the absent and the failing limiter reach says why (ADR 0027, D21).
fn refuse_unavailable(error: impl std::fmt::Display) -> bool {
    tracing::warn!(%error, "admin rate limiter unavailable");
    true
}

fn read_audit_lines(path: &Path) -> Result<Vec<Value>, AdminError> {
    read_audit_file(path).map(|raw| parse_audit_lines(&raw))
}

/// Whether the entry needs a `\n` of its own before it: the file ends partway through a line, or
/// its count failed for a regular file, so the tail is unknown and must not be joined. Where the
/// tail was already complete, the blank line is dropped by the reader.
fn needs_leading_newline(found: Option<(AuditFile, bool)>, is_file: bool) -> bool {
    match found {
        Some((_, cut_short)) => cut_short,
        None => is_file,
    }
}

fn read_audit_file(path: &Path) -> Result<Vec<u8>, AdminError> {
    match std::fs::read(path) {
        Ok(raw) => Ok(raw),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(AdminError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Byte lines, so a line cut mid-character is skipped rather than failing the whole read.
fn audit_lines(raw: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    raw.split(|byte| *byte == b'\n')
        .filter(|line| !line.trim_ascii().is_empty())
}

fn parse_audit_lines(raw: &[u8]) -> Vec<Value> {
    audit_lines(raw)
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .collect()
}

/// This process's count while the file is the length it left, else a fresh count; the flag says
/// the file ends partway through a line.
fn count_audit(path: &Path, known: Option<AuditFile>, len: u64) -> Option<(AuditFile, bool)> {
    if let Some(file) = known.filter(|file| file.len == len) {
        return Some((file, false));
    }
    match read_audit_file(path) {
        Ok(raw) => {
            let entries = audit_lines(&raw)
                .filter(|line| serde_json::from_slice::<Value>(line).is_ok())
                .count();
            let len = raw.len() as u64;
            Some((
                AuditFile { entries, len },
                raw.last().is_some_and(|byte| *byte != b'\n'),
            ))
        }
        Err(error) => {
            tracing::warn!(
                error = %EscapedAdminError(&error),
                "the admin audit log was not counted; the next append counts it"
            );
            None
        }
    }
}

/// The entry is already written, so a failed compaction is logged, not returned, and the count it
/// leaves makes the next append retry.
fn settle_audit(path: &Path, appended: AuditFile) -> AuditFile {
    if appended.entries < MAX_AUDIT_ENTRIES + AUDIT_COMPACT_EVERY {
        return appended;
    }
    match compact_audit(path) {
        Ok(compacted) => compacted,
        Err(error) => {
            tracing::warn!(
                error = %EscapedAdminError(&error),
                "the admin audit log was not compacted; the next append retries"
            );
            appended
        }
    }
}

/// The staging file is opened before the log is read, so a directory that refuses it costs no read.
fn compact_audit(path: &Path) -> Result<AuditFile, AdminError> {
    let (staging, file) = open_staging(path)?;
    let raw = match read_audit_file(path) {
        Ok(raw) => raw,
        Err(error) => {
            discard(&staging);
            return Err(error);
        }
    };
    // One past the cap says whether anything is cut.
    let mut newest: Vec<Value> = audit_lines(&raw)
        .rev()
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .take(MAX_AUDIT_ENTRIES + 1)
        .collect();
    if newest.len() <= MAX_AUDIT_ENTRIES {
        discard(&staging);
        return Ok(AuditFile {
            entries: newest.len(),
            len: raw.len() as u64,
        });
    }
    newest.truncate(MAX_AUDIT_ENTRIES);
    let body: String = newest
        .iter()
        .rev()
        .map(|line| format!("{line}\n"))
        .collect();
    if let Err(source) = write_staging(file, &body) {
        discard(&staging);
        return Err(AdminError::Io {
            path: staging,
            source,
        });
    }
    if let Err(source) = std::fs::rename(&staging, path) {
        discard(&staging);
        return Err(AdminError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    // The name earlier builds shared; a copy left there would stay readable at its old mode.
    discard(&path.with_extension("jsonl.compact"));
    Ok(AuditFile {
        entries: newest.len(),
        len: body.len() as u64,
    })
}

/// A name already on disk may be another process's staging file, so it is skipped, never removed.
fn open_staging(path: &Path) -> Result<(PathBuf, std::fs::File), AdminError> {
    let mut taken: Vec<String> = Vec::new();
    for _ in 0..AUDIT_STAGING_ATTEMPTS {
        let name = staging_name();
        let staging = path.with_file_name(&name);
        match open_private(
            std::fs::OpenOptions::new().write(true).create_new(true),
            &staging,
        ) {
            Ok(file) => return Ok((staging, file)),
            Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => taken.push(name),
            Err(source) => {
                return Err(AdminError::Io {
                    path: staging,
                    source,
                });
            }
        }
    }
    Err(AdminError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "no free staging file name after {AUDIT_STAGING_ATTEMPTS} tries: {}",
                taken.join(", ")
            ),
        ),
    })
}

fn write_staging(mut file: std::fs::File, body: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    owner_only(&file, &file.metadata()?)?;
    std::io::Write::write_all(&mut file, body.as_bytes())
}

fn discard(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// `.admin-audit.<pid>.<n>.tmp`, as `nostream_config::store` names the settings file's.
fn staging_name() -> String {
    static STAGED: AtomicU64 = AtomicU64::new(0);
    format!(
        ".admin-audit.{}.{}.tmp",
        std::process::id(),
        STAGED.fetch_add(1, Ordering::Relaxed)
    )
}

/// Opens with `options`, asking for mode `0600` (less the umask) for a file the open creates, so it
/// never has group or other bits; [`owner_only`] then sets the final bits.
fn open_private(options: &mut std::fs::OpenOptions, path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Sets a regular audit file's permission bits to `0600` before anything is written to it, whatever
/// the umask or an earlier build left; another target (a `/dev/null` link) is left alone.
#[cfg(unix)]
fn owner_only(file: &std::fs::File, metadata: &std::fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if metadata.is_file() && metadata.permissions().mode() & 0o777 != 0o600 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// `new Date().toISOString()` for a millisecond clock reading.
pub fn iso8601(now_ms: u64) -> String {
    let seconds = i64::try_from(now_ms / 1000).unwrap_or(i64::MAX);
    let millis = now_ms % 1000;
    chrono::DateTime::<chrono::Utc>::from_timestamp(
        seconds,
        u32::try_from(millis * 1_000_000).unwrap_or(0),
    )
    .map(format_utc)
    .unwrap_or_default()
}

/// Stored timestamps can predate the epoch, unlike the unsigned millisecond clock.
pub(crate) fn format_utc(at: chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Logs a merged document's validation issues: an operator who saved a document the validator
/// disagrees with still gets the page, and the log says why.
pub fn log_validation(merged: &serde_yaml::Value, defaults: &serde_yaml::Value) {
    log_issues(&validate_merged(merged, defaults));
}

fn validate_merged(merged: &serde_yaml::Value, defaults: &serde_yaml::Value) -> Vec<Issue> {
    nostream_config::validate_document_and_fit(merged, defaults)
}

fn log_issues(issues: &[Issue]) {
    for issue in issues {
        // The rendered finding is escaped once, here: an operator key carrying a newline must
        // not forge a second line in the log (`Issue::Display` stays verbatim, ADR 0022 D4).
        let rendered = issue.to_string();
        tracing::warn!(
            issue = %EscapedStr(&rendered),
            "the settings document does not validate"
        );
    }
}

/// Logs the operator's fit finding when its rendering differs from the last one logged.
///
/// `settings()` runs per request (D8), so an unconditional warning would repeat one broken
/// document on every admin request. The cell holds the last rendering, not a set: a document
/// that returns to an earlier rendering after another intervened logs again, and two documents
/// rendering alike log once while adjacent (V22). The compare and the store take the same lock
/// acquisition, so two concurrent calls with one rendering log once.
fn log_fit_issue(runtime: &AdminRuntime, issue: &Issue) {
    let rendered = issue.to_string();
    {
        let mut last = runtime
            .fit_log
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if last.as_deref() == Some(rendered.as_str()) {
            return;
        }
        *last = Some(rendered.clone());
    }
    tracing::warn!(
        issue = %EscapedStr(&rendered),
        "the settings document does not fit the typed schema; serving the shipped defaults"
    );
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use nostream_core::clock::TestClock;
    use nostream_services::ReqwestClient;

    #[test]
    fn now_utc_is_clock_derived_and_deterministic_out_of_range() {
        let client = Arc::new(ReqwestClient::new().expect("an HTTP client"));
        let http: Arc<dyn HttpClient> = client.clone();
        let fetch: Arc<dyn Nip05Fetch> = client;
        let config = |clock: Arc<dyn Clock>| AdminStateConfig {
            paths: SettingsPaths::from_config_dir(Path::new("."), Path::new(".")),
            resources_root: PathBuf::from("."),
            secret: None,
            stores: Arc::new(nostream_services::unavailable::stores()),
            http: Arc::clone(&http),
            fetch: Arc::clone(&fetch),
            limiter: None,
            login_verifier: None,
            clock,
            grafana: GrafanaSettings::default(),
            metrics_interval: Duration::from_secs(1),
            worker_type: "worker".to_owned(),
            worker_index: None,
            worker_count_override: None,
            password_override: None,
            metrics: None,
        };

        let state = AdminState::new(config(Arc::new(TestClock::new(1_700_000_000_123))));
        assert_eq!(
            state.now_utc(),
            chrono::DateTime::from_timestamp_millis(1_700_000_000_123).expect("a date")
        );

        let out_of_range = AdminState::new(config(Arc::new(TestClock::new(u64::MAX))));
        assert_eq!(out_of_range.now_utc(), chrono::DateTime::UNIX_EPOCH);
    }

    #[test]
    fn iso8601_preserves_milliseconds_and_leaves_an_out_of_range_time_blank() {
        assert_eq!(iso8601(1_007), "1970-01-01T00:00:01.007Z");
        assert_eq!(iso8601(u64::MAX), "");
    }

    #[test]
    fn a_failed_count_still_separates_a_regular_file() {
        let complete = (AuditFile { entries: 1, len: 8 }, false);
        let cut = (AuditFile { entries: 1, len: 7 }, true);
        assert!(!needs_leading_newline(Some(complete), true));
        assert!(needs_leading_newline(Some(cut), true));
        assert!(
            needs_leading_newline(None, true),
            "an uncounted regular file may end mid-line, so the entry gets its own"
        );
        assert!(
            !needs_leading_newline(None, false),
            "a pipe keeps its framing"
        );
    }

    // `umask` is process-wide, so the case re-runs in a child under it; only the child asserts.
    #[cfg(unix)]
    fn is_child_under_umask(case: &str, umask: &str) -> bool {
        const CHILD: &str = "NOSTREAM_ADMIN_STATE_UMASK_CHILD";
        if std::env::var_os(CHILD).is_some() {
            assert!(
                std::env::var_os("LLVM_PROFILE_FILE").is_none(),
                "the umask child inherited LLVM_PROFILE_FILE; its .profraw would be unreadable to tarpaulin"
            );
            return true;
        }
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(r#"umask "$2"; exec "$0" --exact "$1""#)
            .arg(std::env::current_exe().expect("the test binary"))
            .arg(case)
            .arg(umask)
            .env(CHILD, "1")
            // tarpaulin hands every test binary LLVM_PROFILE_FILE; under this umask LLVM
            // writes the .profraw without the owner read bit, which its merger cannot open.
            .env_remove("LLVM_PROFILE_FILE")
            .output()
            .expect("the child test run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "the child case failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        false
    }

    #[cfg(unix)]
    fn mode(metadata: &std::fs::Metadata) -> String {
        use std::os::unix::fs::PermissionsExt;
        format!("{:o}", metadata.permissions().mode() & 0o777)
    }

    #[cfg(unix)]
    #[test]
    fn a_file_the_audit_writers_create_starts_owner_only() {
        if !is_child_under_umask(
            "state::tests::a_file_the_audit_writers_create_starts_owner_only",
            "022",
        ) {
            return;
        }
        let temp = tempfile::tempdir().unwrap();

        let file = open_private(
            std::fs::OpenOptions::new().write(true).create_new(true),
            &temp.path().join("admin-audit.jsonl"),
        )
        .unwrap();

        assert_eq!(
            mode(&file.metadata().unwrap()),
            "600",
            "the file is private before owner_only runs"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_staging_file_is_0600_under_an_owner_stripping_umask() {
        if !is_child_under_umask(
            "state::tests::a_staging_file_is_0600_under_an_owner_stripping_umask",
            "0400",
        ) {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();

        let (staging, file) = open_staging(&temp.path().join("admin-audit.jsonl")).unwrap();
        write_staging(file, "{\"action\":\"admin.test\"}\n").unwrap();

        assert_eq!(
            mode(&std::fs::metadata(&staging).unwrap()),
            "600",
            "the owner can read the staging file the rename makes the log"
        );
        assert!(
            std::fs::read_to_string(&staging)
                .unwrap()
                .contains("admin.test")
        );
    }

    /// The bearer credential must not reach a log through `Debug`: the derived impl printed it
    /// as decimal bytes.
    #[test]
    fn debug_redacts_the_metrics_token() {
        let token = b"probe-token".to_vec();
        let leaked = format!("{token:?}");
        let metrics = PrometheusMetrics {
            token: Some(token),
            counters: Arc::new(nostream_relay::metrics::RelayMetrics::default()),
            connections: Arc::new(nostream_relay::connection_cap::ConnectionCap::new(
                usize::MAX,
            )),
        };

        let printed = format!("{metrics:?}");

        assert!(printed.contains(r#"token: Some("***")"#), "{printed}");
        assert!(!printed.contains(&leaked), "{printed}");
    }
}
