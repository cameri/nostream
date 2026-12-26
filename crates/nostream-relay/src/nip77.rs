//! NIP-77 activation and configured bounds (`src/utils/nip77.ts`).
//!
//! NIP-77 is answered only when `nip77.enabled` is true and the configured event store is
//! PostgreSQL, mirroring the capture. Every bound falls back to the shipped default when the
//! setting is absent.

use nostream_config::settings::{ClientSubscriptionLimits, Settings};
use nostream_core::EventStoreBackend;

/// `DEFAULT_MAX_EVENTS_PER_SESSION` (`src/utils/nip77.ts:5`).
pub const DEFAULT_MAX_EVENTS_PER_SESSION: u64 = 100_000;
/// `DEFAULT_MAX_SESSIONS_PER_CONNECTION` (`src/utils/nip77.ts:6`).
pub const DEFAULT_MAX_SESSIONS_PER_CONNECTION: u64 = 3;
/// `DEFAULT_SESSION_IDLE_TIMEOUT_MS` (`src/utils/nip77.ts:7`).
pub const DEFAULT_SESSION_IDLE_TIMEOUT_MS: u64 = 60_000;
/// `NEGENTROPY_FRAME_SIZE_LIMIT` (`src/utils/nip77.ts:11`): 60 kB, strfry's default.
pub const NEGENTROPY_FRAME_SIZE_LIMIT: usize = 60_000;
/// Reconciliation reads allowed across the whole relay at once (#1689). The capture bounds
/// reads per socket only; leaving at least one of the Postgres reader pool's default three
/// connections for REQ and COUNT is what this process-wide budget adds.
pub const DEFAULT_MAX_CONCURRENT_RECONCILIATION_READS: u64 = 2;
/// How long one opening reconciliation read, including queueing for the budget, may run
/// before it is cancelled and answered with `NEG-ERR` (#1689).
pub const DEFAULT_RECONCILIATION_READ_DURATION_MS: u64 = 30_000;

/// The NIP-77 bounds one connection reads (`getNip77Limits`) plus the relay's shared read
/// budget settings (#1689).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nip77Limits {
    pub max_events_per_session: u64,
    pub max_sessions_per_connection: u64,
    pub session_idle_timeout_ms: u64,
    pub max_concurrent_reads: u64,
    pub max_read_duration_ms: u64,
}

/// The configured event store backend; an absent section is PostgreSQL.
pub fn configured_backend(settings: &Settings) -> EventStoreBackend {
    settings
        .event_store
        .as_ref()
        .map_or(EventStoreBackend::Postgres, |store| store.backend)
}

/// Whether this relay answers NIP-77: enabled and serving from PostgreSQL.
pub fn is_nip77_active(settings: &Settings) -> bool {
    settings.nip77.as_ref().is_some_and(|nip77| nip77.enabled)
        && configured_backend(settings) == EventStoreBackend::Postgres
}

/// `getNip77Limits`: configured values with the capture's defaults.
pub fn get_nip77_limits(settings: &Settings) -> Nip77Limits {
    let some = settings.nip77.as_ref();

    Nip77Limits {
        max_events_per_session: some
            .and_then(|nip77| nip77.max_events_per_session)
            .unwrap_or(DEFAULT_MAX_EVENTS_PER_SESSION),
        max_sessions_per_connection: some
            .and_then(|nip77| nip77.max_sessions_per_connection)
            .unwrap_or(DEFAULT_MAX_SESSIONS_PER_CONNECTION),
        session_idle_timeout_ms: some
            .and_then(|nip77| nip77.session_idle_timeout_ms)
            .unwrap_or(DEFAULT_SESSION_IDLE_TIMEOUT_MS),
        max_concurrent_reads: some
            .and_then(|nip77| nip77.max_concurrent_reads)
            .unwrap_or(DEFAULT_MAX_CONCURRENT_RECONCILIATION_READS),
        max_read_duration_ms: some
            .and_then(|nip77| nip77.max_read_duration_ms)
            .unwrap_or(DEFAULT_RECONCILIATION_READ_DURATION_MS),
    }
}

/// The client subscription limits a NIP-77 request is checked against.
///
/// Peer-specific subscription limits do not exist in this settings model yet; the capture's
/// `peer-limits` surface is tracked with the peer request limiter (#1501), so both peers and
/// ordinary clients use `limits.client.subscription` for now.
pub fn subscription_limits(settings: &Settings) -> Option<&ClientSubscriptionLimits> {
    settings
        .limits
        .as_ref()
        .and_then(|limits| limits.client.as_ref())
        .and_then(|client| client.subscription.as_ref())
}
