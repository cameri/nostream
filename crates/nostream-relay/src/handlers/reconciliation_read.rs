//! Bounded, cancellable reconciliation reads shared by the NIP-77 handlers (#1689).
//!
//! A read takes one permit from the relay-wide budget, applies the row cap, and hands both
//! the repository stream and its cleanup handles to [`ReadLease`]. Dropping the lease drops
//! the stream and keeps the permit in a cleanup task until the repository's connection has
//! settled, so cancellation or timeout never releases capacity while SQLx still holds it.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use nostream_core::Filter;
use nostream_storage::repositories::{QueryStream, ReconciliationItem, ReconciliationRead};
use tokio::sync::watch;

use crate::error::RelayError;
use crate::handlers::HandlerContext;
use crate::negentropy_sessions::NegentropySession;
use crate::reconciliation_budget::ReconciliationPermit;

/// Which repository read the shared budget helper should perform.
#[derive(Clone, Copy)]
pub(crate) enum ReadPurpose<'a> {
    /// An opening `NEG-OPEN` read, capped at `max_events + 1` matches.
    Opening { max_events: u64 },
    /// A `NEG-MSG` visibility check restricted to the sealed snapshot's candidate ids. The
    /// candidates are copied only after a permit is acquired, so waiting rounds retain only the
    /// shared session, not a per-waiter candidate vector.
    Visibility {
        session: &'a Arc<Mutex<NegentropySession>>,
    },
}

/// How one budgeted reconciliation read ended.
pub(crate) enum BudgetedRead {
    /// The repository stream finished (successfully or with its own error).
    Finished(Result<Vec<ReconciliationItem>, RelayError>),
    /// A close, replacement, timeout or drain cancelled the read.
    Cancelled,
    /// The shared budget did not free a permit before the read's deadline.
    BudgetTimedOut,
    /// The permit was acquired, but the repository read itself exceeded the deadline.
    ReadTimedOut,
    /// The raw budget semaphore closed; the request is answered generically.
    BudgetUnavailable,
}

/// The budget permit and repository cleanup handles for one live read.
struct ReadLease<'a> {
    stream: QueryStream<'a, ReconciliationItem>,
    cancel: Option<Box<dyn FnOnce() + Send>>,
    settled: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    permit: Option<ReconciliationPermit>,
    /// True except for a naturally exhausted/limit-capped stream: cancel closes the
    /// connection instead of allowing it back into the pool.
    cancel_on_drop: bool,
}

impl<'a> ReadLease<'a> {
    fn new(permit: ReconciliationPermit, read: ReconciliationRead<'a>) -> Self {
        Self {
            stream: read.stream,
            cancel: Some(read.cancel),
            settled: Some(read.settled),
            permit: Some(permit),
            cancel_on_drop: true,
        }
    }
}

impl Drop for ReadLease<'_> {
    fn drop(&mut self) {
        let permit = self.permit.take();
        let cancel = self.cancel.take();
        let settled = self.settled.take();
        let keep_cancel = if self.cancel_on_drop {
            if let Some(cancel) = cancel {
                cancel();
            }
            None
        } else {
            cancel
        };

        let (Some(permit), Some(settled)) = (permit, settled) else {
            return;
        };

        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _keep_cancel = keep_cancel;
                settled.await;
                drop(permit);
            });
        }
    }
}

async fn cancelled(cancellation: &mut watch::Receiver<bool>) {
    let _ = cancellation.wait_for(|cancelled| *cancelled).await;
}

/// Acquires one permit from the relay-wide reconciliation budget and runs a read under a
/// single deadline covering both the wait and the database work (#1689).
///
/// The permit is transferred to [`ReadLease`] only once the repository read is open; every
/// path that exits early hands it to cleanup rather than releasing it while a connection may
/// still be in use.
pub(crate) async fn read_items_within_budget(
    cancellation: &mut watch::Receiver<bool>,
    context: &HandlerContext,
    filter: &Filter,
    purpose: ReadPurpose<'_>,
) -> BudgetedRead {
    if let ReadPurpose::Visibility { session } = purpose {
        let session = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if session.snapshot_is_empty() {
            return BudgetedRead::Finished(Ok(Vec::new()));
        }
    }

    let max_read_duration = context.reconciliation_budget.max_read_duration();
    let deadline = tokio::time::Instant::now() + max_read_duration;
    let permit = tokio::select! {
        biased;
        _ = cancelled(cancellation) => return BudgetedRead::Cancelled,
        permit = context.reconciliation_budget.acquire() => match permit {
            Ok(permit) => permit,
            Err(_) => return BudgetedRead::BudgetUnavailable,
        },
        _ = tokio::time::sleep_until(deadline) => return BudgetedRead::BudgetTimedOut,
    };
    if tokio::time::Instant::now() >= deadline {
        drop(permit);
        return BudgetedRead::BudgetTimedOut;
    }

    let (candidates, cap) = match purpose {
        ReadPurpose::Opening { max_events } => {
            let cap = usize::try_from(max_events)
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            (None, cap)
        }
        ReadPurpose::Visibility { session } => {
            let candidates = session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .snapshot_ids();
            let cap = candidates.len();
            (Some(candidates), cap)
        }
    };
    if cap == 0 {
        drop(permit);
        return BudgetedRead::Finished(Ok(Vec::new()));
    }

    let opened = tokio::select! {
        biased;
        _ = cancelled(cancellation) => {
            drop(permit);
            return BudgetedRead::Cancelled;
        }
        opened = tokio::time::timeout_at(deadline, async {
            match candidates.as_deref() {
                Some(candidates) => {
                    context
                        .stores
                        .events
                        .open_reconciliation_revalidation(filter, candidates)
                        .await
                }
                None => {
                    let max_items = u64::try_from(cap).unwrap_or(u64::MAX);
                    context
                        .stores
                        .events
                        .open_reconciliation_read(filter, max_items)
                        .await
                }
            }
        }) => opened,
    };
    let read = match opened {
        Ok(Ok(read)) => read,
        Ok(Err(error)) => {
            drop(permit);
            return BudgetedRead::Finished(Err(error.into()));
        }
        Err(_) => {
            drop(permit);
            return BudgetedRead::ReadTimedOut;
        }
    };
    let mut lease = ReadLease::new(permit, read);
    let mut items = Vec::new();

    loop {
        let next = tokio::select! {
            biased;
            _ = cancelled(cancellation) => return BudgetedRead::Cancelled,
            next = tokio::time::timeout_at(deadline, lease.stream.next()) => match next {
                Ok(next) => next,
                Err(_) => return BudgetedRead::ReadTimedOut,
            },
        };

        match next {
            Some(Ok(item)) => {
                items.push(item);
                if items.len() >= cap {
                    lease.cancel_on_drop = false;
                    return BudgetedRead::Finished(Ok(items));
                }
            }
            Some(Err(error)) => return BudgetedRead::Finished(Err(error.into())),
            None => {
                lease.cancel_on_drop = false;
                return BudgetedRead::Finished(Ok(items));
            }
        }
    }
}
