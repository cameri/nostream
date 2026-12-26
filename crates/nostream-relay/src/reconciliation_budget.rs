//! The process-wide NIP-77 reconciliation read budget (#1689).
//!
//! NIP-77's per-socket caps bound what one connection may ask for, not how many PostgreSQL
//! reconciliation reads every connection together can hold against the reader pool shared with
//! `REQ` and `COUNT`. One [`ReconciliationBudget`] belongs to the relay; every opening
//! `NEG-OPEN` read takes a permit before touching the repository and returns it when the
//! stream ends or is cancelled. The permit wait and the read both share one deadline from the
//! opening request, so a saturated or stalled reader cannot leave opening reads alive
//! indefinitely.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore};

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
        Self {
            permits: Arc::new(Semaphore::new(max_concurrent)),
            max_concurrent,
            max_read_duration,
        }
    }

    /// A budget from the validated `nip77` settings values.
    pub fn from_limits(max_concurrent: u64, max_read_duration_ms: u64) -> Self {
        Self::new(
            usize::try_from(max_concurrent).unwrap_or(usize::MAX),
            Duration::from_millis(max_read_duration_ms),
        )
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
    pub async fn acquire(&self) -> Result<OwnedSemaphorePermit, AcquireError> {
        Arc::clone(&self.permits).acquire_owned().await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[tokio::test]
    async fn permits_bound_concurrent_reads_and_return_on_drop() {
        let budget = ReconciliationBudget::from_limits(2, 500);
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
}
