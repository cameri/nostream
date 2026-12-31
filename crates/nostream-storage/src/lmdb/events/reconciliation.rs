//! Reconciliation reads resume from a cursor between batches in oldest-first order.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures_core::Stream;
use heed::{Env, RoTxn};
use nostream_core::{EventId, Filter};
use tokio::task::JoinHandle;

use super::{
    AccessPath, Matcher, Plan, admits, candidate, created_at_ranges, key_candidate, key_evaluated,
    plain_ranges, plan,
};
use crate::error::StorageError;
use crate::lmdb::{Databases, Gates, STREAM_BATCH_ITEMS, STREAM_BATCH_KEYS, encoding};
use crate::repositories::ReconciliationItem;

/// One reconciliation batch still running on the blocking pool, with the cursor it returns.
type PendingBatch = JoinHandle<Result<(Vec<ReconciliationItem>, Position), StorageError>>;

/// Where a reconciliation batch resumes: the range it is on, and the last key it evaluated.
pub(super) struct Position {
    pub(super) index: usize,
    pub(super) after: Option<Vec<u8>>,
}

impl Position {
    pub(super) fn new() -> Self {
        Self {
            index: 0,
            after: None,
        }
    }
}

/// Yields the live `(created_at, event_id)` pairs a reconciliation compares, oldest first, in
/// batches of at most [`STREAM_BATCH_ITEMS`] items or [`STREAM_BATCH_KEYS`] evaluated keys —
/// whichever comes first — with one read transaction per poll. An `ids` filter naming exact ids
/// is one batch of the request's own list, sorted in the poll that reads it; a prefix criterion
/// is a byte range and takes the bounded scan.
pub(crate) struct ReconciliationStream {
    env: Env,
    databases: Databases,
    filter: Filter,
    gates: Gates,
    now: i64,
    /// The filter's resolved search terms, kept so no batch re-resolves or re-refuses.
    terms: Option<Vec<String>>,
    range_count: usize,
    position: Position,
    pending: Option<PendingBatch>,
    buffer: std::vec::IntoIter<ReconciliationItem>,
    finished: bool,
}

impl ReconciliationStream {
    /// Builds the stream for one filter, or refuses it as every other read does: a `search`
    /// under a language the index cannot reproduce is refused by this call rather than yielded
    /// as a stream item, and a criterion family that is present but empty selects nothing (the
    /// capture's `1 = 0`).
    pub(crate) fn new(
        env: Env,
        databases: Databases,
        filter: &Filter,
        gates: Gates,
        now: i64,
    ) -> Result<Self, StorageError> {
        let admitted = admits(filter)?;
        // Resolved once, before the stream exists, so the refusal is this call's error and
        // every batch reuses the list rather than re-resolving it.
        let terms = Matcher::new(filter, &gates, now, true, None)?
            .terms()
            .map(<[String]>::to_vec);
        let range_count = if admitted {
            stream_plan(filter, &databases).ranges.len()
        } else {
            0
        };
        Ok(Self {
            env,
            databases,
            filter: filter.clone(),
            gates,
            now,
            terms,
            range_count,
            position: Position::new(),
            pending: None,
            buffer: Vec::new().into_iter(),
            finished: !admitted,
        })
    }
}

impl Stream for ReconciliationStream {
    type Item = Result<ReconciliationItem, StorageError>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(item) = this.buffer.next() {
                return Poll::Ready(Some(Ok(item)));
            }
            if let Some(handle) = this.pending.as_mut() {
                match Pin::new(handle).poll(context) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(joined) => {
                        this.pending = None;
                        match joined {
                            Ok(Ok((items, position))) => {
                                this.position = position;
                                this.buffer = items.into_iter();
                            }
                            Ok(Err(error)) => {
                                this.finished = true;
                                return Poll::Ready(Some(Err(error)));
                            }
                            Err(_) => {
                                this.finished = true;
                                return Poll::Ready(Some(Err(StorageError::LmdbTaskCancelled)));
                            }
                        }
                    }
                }
                continue;
            }
            if this.finished {
                return Poll::Ready(None);
            }
            let env = this.env.clone();
            let databases = this.databases;
            let filter = this.filter.clone();
            let gates = this.gates;
            let now = this.now;
            let terms = this.terms.clone();
            let mut position = std::mem::replace(&mut this.position, Position::new());
            let exhausted = position.index >= this.range_count;
            if exhausted {
                this.finished = true;
                return Poll::Ready(None);
            }
            this.pending = Some(tokio::task::spawn_blocking(move || {
                let transaction = env.read_txn()?;
                let items = scan_batch(
                    &transaction,
                    &databases,
                    &filter,
                    &gates,
                    now,
                    terms,
                    &mut position,
                )?;
                Ok((items, position))
            }));
        }
    }
}

/// The plan a reconciliation scans with.
///
/// The stream promises the pairs oldest first. An `ids` filter whose criteria are all exact is
/// answered from the filter's own ranges — one point per id, so the work is the request's id
/// list and not the store — and the batch sorts the pairs before it emits them, because an
/// `events` key runs in id order. A criterion is exact only when its range is a point: a prefix
/// is a byte range over the id field, and `""` is the whole store, so it is not the request's
/// list and takes the bounded scan instead. A filter the faster index narrows to one range that
/// runs in `created_at` order (`{authors: [a], kinds: [k]}` or one exact tag value) is scanned
/// there; anything else scans the created-at index, whose order *is* the promise.
///
/// shortcut: an author without kinds, a `#g` prefix and an id prefix narrow to no such range,
/// so their stream scans `events_by_created_at` and the criteria are left to the matcher — a
/// poll walks what the store holds rather than what the request names; upgrade when statistics
/// can choose the cheaper index, which is the benchmark job's (ADR 0011).
pub(super) fn stream_plan<'a>(filter: &'a Filter, databases: &Databases) -> Plan<'a> {
    let chosen = plan(filter, databases);
    let exact_ids =
        chosen.path == AccessPath::Ids && chosen.ranges.iter().all(|range| range.low == range.high);
    if exact_ids || (chosen.ordered && chosen.ranges.len() == 1) {
        return chosen;
    }
    Plan {
        database: databases.events_by_created_at,
        path: AccessPath::CreatedAt,
        ranges: plain_ranges(created_at_ranges(filter)),
        ordered: true,
        tag: None,
    }
}

/// One batch of a reconciliation scan: at most [`STREAM_BATCH_ITEMS`] items or
/// [`STREAM_BATCH_KEYS`] evaluated keys, whichever comes first, resuming after the last key the
/// previous batch read.
///
/// The key cap is what keeps one poll short however few of the keys it walks match: every
/// transaction a stream opens is closed by the poll that opened it, so no read pins a page while
/// the writer works.
#[allow(clippy::too_many_arguments)]
pub(super) fn scan_batch(
    txn: &RoTxn<'_>,
    databases: &Databases,
    filter: &Filter,
    gates: &Gates,
    now: i64,
    terms: Option<Vec<String>>,
    position: &mut Position,
) -> Result<Vec<ReconciliationItem>, StorageError> {
    let plan = stream_plan(filter, databases);
    let matcher = Matcher::with_terms(
        filter,
        gates,
        now,
        true,
        plan.tag.map(|(name, _)| name),
        terms,
    );
    if plan.path == AccessPath::Ids {
        return scan_ids(txn, databases, &matcher, &plan, position);
    }
    let mut items = Vec::new();
    let mut evaluated = 0;
    while position.index < plan.ranges.len() {
        let range = &plan.ranges[position.index];
        let bounds = encoding::resume_bounds(position.after.as_deref(), &range.low, &range.high);
        let mut reached_cap = false;
        for entry in plan.database.range(txn, &bounds)? {
            if items.len() >= STREAM_BATCH_ITEMS || evaluated >= STREAM_BATCH_KEYS {
                reached_cap = true;
                break;
            }
            let (key, _) = entry?;
            key_evaluated();
            // The cursor moves only onto a key this batch evaluated, because the next batch
            // resumes exclusively after it.
            position.after = Some(key.to_vec());
            evaluated += 1;
            let Some((created_at, event_id)) = key_candidate(plan.path, key)? else {
                return Err(encoding::invalid(
                    "events",
                    "a key without a timestamp and an event id".to_owned(),
                ));
            };
            if let Some(verdict) = matcher.matches(txn, databases, &event_id)? {
                items.push(ReconciliationItem {
                    created_at,
                    event_id,
                    expires_at: verdict.header.expires_at,
                });
            }
        }
        if reached_cap {
            break;
        }
        position.index += 1;
        position.after = None;
    }
    Ok(items)
}

/// The pairs an exact `ids` filter names, oldest first, with `position` moved past the id list.
///
/// The ranges are the request's own list, one point per id and already deduplicated, so the
/// work is the request rather than the store, and the list is read whole because an `events`
/// key runs in id order: the pairs are sorted before they are emitted instead of being sought
/// in time order. [`stream_plan`] keeps a prefix criterion away from here, because its range is
/// the id field's bytes rather than the request.
///
/// shortcut: the whole list is read in one poll and its pairs are held until the stream ends, so
/// the resident set is the request's own id list; upgrade when a request's list should be paged
/// too, which needs the pairs sorted before emission and therefore somewhere to spill them.
fn scan_ids(
    txn: &RoTxn<'_>,
    databases: &Databases,
    matcher: &Matcher<'_>,
    plan: &Plan<'_>,
    position: &mut Position,
) -> Result<Vec<ReconciliationItem>, StorageError> {
    let mut items = Vec::with_capacity(plan.ranges.len());
    for range in &plan.ranges {
        let bounds = encoding::bounds(&range.low, &range.high);
        for entry in plan.database.range(txn, &bounds)? {
            let (key, _) = entry?;
            key_evaluated();
            let Some((created_at, event_id)) = candidate(txn, databases, plan.path, key)? else {
                continue;
            };
            if let Some(verdict) = matcher.matches(txn, databases, &event_id)? {
                items.push(ReconciliationItem {
                    created_at,
                    event_id,
                    expires_at: verdict.header.expires_at,
                });
            }
        }
    }
    items.sort_by(|left, right| {
        left.created_at
            .cmp(&right.created_at)
            .then_with(|| left.event_id.cmp(&right.event_id))
    });
    position.index = plan.ranges.len();
    position.after = None;
    Ok(items)
}

/// Revalidates a NIP-77 snapshot's candidate ids against the current store (#1690).
pub(super) fn revalidate_reconciliation_items(
    txn: &RoTxn<'_>,
    databases: &Databases,
    filter: &Filter,
    gates: &Gates,
    now: i64,
    candidates: &[EventId],
) -> Result<Vec<ReconciliationItem>, StorageError> {
    let matcher = Matcher::new(filter, gates, now, true, None)?;
    let mut items = Vec::new();
    for id in candidates {
        if let Some(verdict) = matcher.matches(txn, databases, id)? {
            items.push(ReconciliationItem {
                created_at: verdict.header.created_at,
                event_id: *id,
                expires_at: verdict.header.expires_at,
            });
        }
    }

    Ok(items)
}
