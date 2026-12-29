//! The process-wide NIP-77 reconciliation read budget (#1689).
//!
//! NIP-77's per-socket caps bound what one connection may ask for, not how many PostgreSQL
//! reconciliation reads every connection together can hold against the primary pool shared with
//! writes. One [`ReconciliationBudget`] belongs to the relay; every opening `NEG-OPEN` read and
//! every `NEG-MSG` visibility check takes a permit before touching the repository and returns it
//! when the stream ends or is cancelled. On a shared primary pool the budget is also capped at
//! one less than the pool size, reserving a connection for deletion and moderation writes. The
//! permit wait and the read both share one deadline from the request, so a saturated or stalled
//! store cannot leave reconciliation reads alive indefinitely.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Reconciliation reads allowed across the whole relay at once (#1689). The capture bounds
/// reads per socket only; leaving at least one of the Postgres reader pool's default three
/// connections for `REQ` and `COUNT` is what this process-wide budget adds.
pub const DEFAULT_MAX_CONCURRENT_READS: usize = 2;
/// How long one opening reconciliation read, including queueing for the budget, may run
/// before it is cancelled and answered with `NEG-ERR` (#1689).
pub const DEFAULT_MAX_READ_DURATION: Duration = Duration::from_secs(30);
/// The largest operator-configured read cap the relay accepts: Tokio's semaphore ceiling.
pub const MAX_CONCURRENT_READS: usize = Semaphore::MAX_PERMITS;
/// The largest operator-configured opening-read lifetime the relay accepts: 24 hours.
pub const MAX_READ_DURATION_MS: u64 = 86_400_000;

/// One held slot in the relay's reconciliation read budget. Dropping it returns the slot.
#[derive(Debug)]
pub struct ReconciliationPermit {
    _permit: OwnedSemaphorePermit,
}

/// The reconciliation read budget no longer admits reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconciliationBudgetClosed;

impl std::fmt::Display for ReconciliationBudgetClosed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the reconciliation read budget is closed")
    }
}

impl std::error::Error for ReconciliationBudgetClosed {}

/// Caps a configured reconciliation read count so a shared primary pool keeps one connection
/// available for writes. A pool of one connection admits no concurrent reconciliation reads;
/// backends with no shared primary pool (`None`) leave the configured count unchanged.
pub fn effective_max_concurrent_reads(
    configured: usize,
    primary_pool_connections: Option<u32>,
) -> usize {
    match primary_pool_connections {
        Some(connections) => {
            let headroom = usize::try_from(connections)
                .unwrap_or(usize::MAX)
                .saturating_sub(1);
            configured.min(headroom)
        }
        None => configured,
    }
}

/// The relay's shared allowance for in-flight reconciliation reads.
#[derive(Debug)]
pub struct ReconciliationBudget {
    permits: Arc<Semaphore>,
    max_concurrent: usize,
    max_read_duration: Duration,
}

impl ReconciliationBudget {
    /// A budget admitting at most `max_concurrent` reads at once, each opening read bounded by
    /// `max_read_duration` from the moment its handler starts.
    pub fn new(max_concurrent: usize, max_read_duration: Duration) -> Self {
        // Tokio panics above its semaphore ceiling and an unbounded deadline overflows
        // `Instant` arithmetic; the daemon's environment parser refuses both, and these
        // clamps keep direct embedders panic-free.
        let max_concurrent = max_concurrent.min(Semaphore::MAX_PERMITS);
        let max_read_duration = max_read_duration.min(Duration::from_millis(MAX_READ_DURATION_MS));
        Self {
            permits: Arc::new(Semaphore::new(max_concurrent)),
            max_concurrent,
            max_read_duration,
        }
    }

    /// The configured aggregate cap.
    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent
    }

    /// The configured lifetime of one opening read, queueing included.
    pub fn max_read_duration(&self) -> Duration {
        self.max_read_duration
    }

    /// Permits free for another read right now.
    pub fn available(&self) -> usize {
        self.permits.available_permits()
    }

    /// Waits for one read permit. The caller owns it until it finishes or drops the stream.
    pub async fn acquire(&self) -> Result<ReconciliationPermit, ReconciliationBudgetClosed> {
        Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map(|permit| ReconciliationPermit { _permit: permit })
            .map_err(|_| ReconciliationBudgetClosed)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[tokio::test]
    async fn permits_bound_concurrent_reads_and_return_on_drop() {
        let budget = ReconciliationBudget::new(2, Duration::from_millis(500));
        assert_eq!(budget.max_concurrent(), 2);
        assert_eq!(budget.max_read_duration(), Duration::from_millis(500));
        assert_eq!(budget.available(), 2);

        let first = budget.acquire().await.expect("first permit");
        let second = budget.acquire().await.expect("second permit");
        assert_eq!(budget.available(), 0);
        let third = tokio::time::timeout(Duration::from_millis(20), budget.acquire()).await;
        assert!(
            third.is_err(),
            "a third read must wait for a returned permit"
        );

        drop(first);
        assert_eq!(budget.available(), 1);
        drop(second);
        assert_eq!(budget.available(), 2);
    }

    #[test]
    fn a_shared_primary_pool_reserves_one_connection_for_writes() {
        assert_eq!(effective_max_concurrent_reads(2, Some(3)), 2);
        assert_eq!(effective_max_concurrent_reads(9, Some(3)), 2);
        assert_eq!(effective_max_concurrent_reads(1, Some(1)), 0);
        assert_eq!(effective_max_concurrent_reads(1, Some(0)), 0);
        assert_eq!(effective_max_concurrent_reads(5, None), 5);
    }

    #[test]
    fn constructor_clamps_past_tokio_and_lifetime_ceilings() {
        let budget = ReconciliationBudget::new(usize::MAX, Duration::from_secs(u64::MAX));
        assert_eq!(budget.max_concurrent(), Semaphore::MAX_PERMITS);
        assert_eq!(
            budget.max_read_duration(),
            Duration::from_millis(MAX_READ_DURATION_MS)
        );
    }
}
