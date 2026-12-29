//! Per-author async locks shared across one relay's sockets (ADR 0039, D65).
//!
//! A handler takes its author's lock before the request-to-vanish check and holds it through
//! strategy execution, so a publish and a kind-62 request from one author never interleave.
//! The registry keeps an entry only while a handler holds or waits on it: every acquire and
//! every held guard owns a claim, and the last claim removes the entry under the map lock.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use nostream_core::Pubkey;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// One author's mutex and the handlers currently waiting for it.
struct Entry {
    mutex: Arc<AsyncMutex<()>>,
    waiters: AtomicUsize,
}

/// The per-author lock registry a relay hands to every socket's handler context.
#[derive(Clone, Default)]
pub(crate) struct AuthorLocks {
    entries: Arc<Mutex<HashMap<Pubkey, Arc<Entry>>>>,
    #[cfg(any(test, feature = "testing"))]
    waiter_changes: Arc<tokio::sync::Notify>,
}

/// A handler's claim on one author entry, whether it is waiting for or holding the mutex.
struct Claim<'a> {
    locks: &'a AuthorLocks,
    pubkey: Pubkey,
    entry: Arc<Entry>,
    waiting: bool,
}

impl Claim<'_> {
    fn mark_waiting(&mut self) {
        self.entry.waiters.fetch_add(1, Ordering::SeqCst);
        self.waiting = true;
        #[cfg(any(test, feature = "testing"))]
        self.locks.waiter_changes.notify_waiters();
    }

    fn acquired(&mut self) {
        if self.waiting {
            self.waiting = false;
            self.entry.waiters.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if self.waiting {
            self.entry.waiters.fetch_sub(1, Ordering::SeqCst);
        }

        let mut entries = self
            .locks
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let registered = entries
            .get(&self.pubkey)
            .is_some_and(|entry| Arc::ptr_eq(entry, &self.entry));

        // The map holds one reference and this claim holds the other. Removing only while
        // holding the map lock keeps a new acquirer from getting a fresh mutex while this
        // entry still has a holder or waiter.
        if registered && Arc::strong_count(&self.entry) == 2 {
            entries.remove(&self.pubkey);
        }
    }
}

/// Exclusive access to one author's critical section; dropping it releases the lock.
pub(crate) struct AuthorLockGuard<'a> {
    held: Option<OwnedMutexGuard<()>>,
    claim: Claim<'a>,
}

impl Drop for AuthorLockGuard<'_> {
    fn drop(&mut self) {
        // Touch the claim before releasing the mutex; its own Drop removes the entry.
        let _ = &self.claim;
        // Release the mutex before the claim decides whether the entry has no users left.
        self.held.take();
    }
}

impl AuthorLocks {
    /// An empty registry.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Waits for `pubkey`'s lock and returns the guard holding it.
    ///
    /// The map lock picks or creates the entry; the claim stays alive while the mutex is
    /// awaited, so cancellation removes the entry once no holder or waiter remains.
    pub(crate) async fn acquire(&self, pubkey: Pubkey) -> AuthorLockGuard<'_> {
        let entry = {
            let mut entries = self
                .entries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            Arc::clone(entries.entry(pubkey).or_insert_with(|| {
                Arc::new(Entry {
                    mutex: Arc::new(AsyncMutex::new(())),
                    waiters: AtomicUsize::new(0),
                })
            }))
        };

        let mut claim = Claim {
            locks: self,
            pubkey,
            entry,
            waiting: false,
        };
        claim.mark_waiting();

        let held = Arc::clone(&claim.entry.mutex).lock_owned().await;
        claim.acquired();

        AuthorLockGuard {
            held: Some(held),
            claim,
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl AuthorLocks {
    /// How many authors currently have a held or waited-on entry.
    pub(crate) fn entry_count(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// How many handlers are waiting on `pubkey`'s lock.
    pub(crate) fn waiters(&self, pubkey: &Pubkey) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(pubkey)
            .map_or(0, |entry| entry.waiters.load(Ordering::SeqCst))
    }

    /// Resolves once at least one handler is waiting on `pubkey`'s lock.
    pub(crate) async fn wait_for_waiter(&self, pubkey: &Pubkey) {
        loop {
            // Register before reading the waiters: `notify_waiters` wakes only registered
            // waiters, so a waiter appearing between the read and the await would be lost.
            let notified = self.waiter_changes.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if self.waiters(pubkey) > 0 {
                return;
            }

            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::time::Duration;

    use tokio::sync::{Barrier, oneshot};

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(1);

    fn key(byte: u8) -> Pubkey {
        Pubkey::from_byte_array([byte; 32])
    }

    #[tokio::test]
    async fn same_author_serializes_until_the_guard_drops() {
        let locks = AuthorLocks::new();
        let pubkey = key(1);
        let guard = locks.acquire(pubkey).await;

        let (acquired_tx, mut acquired_rx) = oneshot::channel();
        let waiter = {
            let locks = locks.clone();
            tokio::spawn(async move {
                let _guard = locks.acquire(pubkey).await;
                let _ = acquired_tx.send(());
            })
        };

        tokio::time::timeout(TIMEOUT, locks.wait_for_waiter(&pubkey))
            .await
            .expect("the second acquire waits on the held entry");
        assert_eq!(locks.waiters(&pubkey), 1);
        assert_eq!(
            acquired_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty),
            "the waiter does not acquire before the guard drops"
        );

        drop(guard);
        tokio::time::timeout(TIMEOUT, &mut acquired_rx)
            .await
            .expect("the waiter acquires after the guard drops")
            .expect("acquire signal");
        waiter.await.unwrap();
        assert_eq!(locks.entry_count(), 0);
    }

    #[tokio::test]
    async fn different_authors_do_not_contend() {
        let locks = AuthorLocks::new();
        let first = key(1);
        let second = key(2);
        let first_guard = locks.acquire(first).await;

        let second_guard = tokio::time::timeout(TIMEOUT, locks.acquire(second))
            .await
            .expect("a different author's lock is free");

        assert_eq!(locks.entry_count(), 2);
        assert_eq!(locks.waiters(&first), 0);
        assert_eq!(locks.waiters(&second), 0);

        drop(second_guard);
        assert_eq!(locks.entry_count(), 1);
        drop(first_guard);
        assert_eq!(locks.entry_count(), 0);
    }

    #[tokio::test]
    async fn entry_is_removed_when_the_last_guard_drops() {
        let locks = AuthorLocks::new();
        let pubkey = key(3);

        let guard = locks.acquire(pubkey).await;
        assert_eq!(locks.entry_count(), 1);
        drop(guard);
        assert_eq!(locks.entry_count(), 0);

        let again = locks.acquire(pubkey).await;
        assert_eq!(locks.entry_count(), 1);
        drop(again);
        assert_eq!(locks.entry_count(), 0);
    }

    #[tokio::test]
    async fn a_waiter_keeps_the_entry_until_it_acquires_or_drops() {
        let locks = AuthorLocks::new();
        let pubkey = key(4);
        let holder = locks.acquire(pubkey).await;
        assert_eq!(
            locks.waiters(&pubkey),
            0,
            "an acquired guard is no longer a waiter"
        );

        let (acquired_tx, mut acquired_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let waiter = {
            let locks = locks.clone();
            tokio::spawn(async move {
                let _guard = locks.acquire(pubkey).await;
                let _ = acquired_tx.send(());
                let _ = release_rx.await;
            })
        };

        tokio::time::timeout(TIMEOUT, locks.wait_for_waiter(&pubkey))
            .await
            .expect("the waiter reaches the held entry");
        assert_eq!(locks.entry_count(), 1);

        drop(holder);
        assert_eq!(
            locks.entry_count(),
            1,
            "the waiting claim keeps the entry after the holder drops"
        );

        tokio::time::timeout(TIMEOUT, &mut acquired_rx)
            .await
            .expect("the waiter acquires after the holder drops")
            .expect("acquire signal");
        assert_eq!(locks.entry_count(), 1);
        assert_eq!(locks.waiters(&pubkey), 0);

        release_tx.send(()).unwrap();
        waiter.await.unwrap();
        assert_eq!(locks.entry_count(), 0);
    }

    #[tokio::test]
    async fn cancelling_a_waiter_or_holder_leaves_no_entry() {
        let locks = AuthorLocks::new();
        let pubkey = key(5);
        let holder = locks.acquire(pubkey).await;

        let waiter = {
            let locks = locks.clone();
            tokio::spawn(async move {
                let _guard = locks.acquire(pubkey).await;
            })
        };

        tokio::time::timeout(TIMEOUT, locks.wait_for_waiter(&pubkey))
            .await
            .expect("the waiter reaches the held entry");
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert_eq!(locks.waiters(&pubkey), 0);
        assert_eq!(locks.entry_count(), 1);

        drop(holder);
        assert_eq!(locks.entry_count(), 0);

        let (acquired_tx, acquired_rx) = oneshot::channel();
        let holder = {
            let locks = locks.clone();
            tokio::spawn(async move {
                let _guard = locks.acquire(pubkey).await;
                let _ = acquired_tx.send(());
                std::future::pending::<()>().await;
            })
        };

        tokio::time::timeout(TIMEOUT, acquired_rx)
            .await
            .expect("the holder acquired")
            .expect("acquire signal");
        assert_eq!(locks.entry_count(), 1);

        holder.abort();
        assert!(holder.await.unwrap_err().is_cancelled());
        assert_eq!(locks.entry_count(), 0);

        let reacquired = tokio::time::timeout(TIMEOUT, locks.acquire(pubkey))
            .await
            .expect("a cancelled holder leaves the key usable");
        drop(reacquired);
        assert_eq!(locks.entry_count(), 0);
    }

    #[tokio::test]
    async fn concurrent_acquires_share_one_mutex_and_serialize() {
        const TASKS: usize = 8;

        let locks = AuthorLocks::new();
        let pubkey = key(6);
        let barrier = Arc::new(Barrier::new(TASKS));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));

        let mut tasks = Vec::new();
        for _ in 0..TASKS {
            let locks = locks.clone();
            let barrier = Arc::clone(&barrier);
            let active = Arc::clone(&active);
            let max_active = Arc::clone(&max_active);

            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                let _guard = locks.acquire(pubkey).await;

                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                tokio::task::yield_now().await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }

        for task in tasks {
            task.await.unwrap();
        }

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(locks.waiters(&pubkey), 0);
        assert_eq!(locks.entry_count(), 0);
    }
}
