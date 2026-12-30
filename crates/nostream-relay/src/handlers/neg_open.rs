//! The `neg-open-message-handler.ts` handler (NIP-77).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use futures_util::StreamExt;
use nostream_core::Filter;
use nostream_core::filter::count_filter_values;
use nostream_core::messages::{NegMsgMessage, NegOpenMessage, RelayMessage};
use nostream_core::nip42;
use nostream_storage::repositories::{QueryStream, ReconciliationItem, ReconciliationRead};

use crate::error::RelayError;
use crate::handlers::{HandlerContext, HandlerFuture, neg_err_message};
use crate::negentropy_sessions::{
    NegentropyReservation, NegentropySession, NegentropySessionToken, NegentropySessions,
    PublishOutcome,
};
use crate::nip77::{
    NEGENTROPY_FRAME_SIZE_LIMIT, Nip77Limits, get_nip77_limits, is_nip77_active,
    subscription_limits,
};
use crate::reconciliation_budget::ReconciliationPermit;

/// The handler's ordering-sensitive prefix (`handleMessage`, `:30-130`): validate, claim the
/// id, and keep the reservation while the event read runs.
pub fn begin(message: NegOpenMessage, context: &Arc<HandlerContext>) -> Option<HandlerFuture> {
    let NegOpenMessage {
        subscription_id,
        filter,
        initial_message,
    } = message;
    let sessions = context.connection.negentropy_sessions();

    if !is_nip77_active(&context.settings) {
        reject(
            &sessions,
            context,
            &subscription_id,
            "blocked: NIP-77 is disabled by relay configuration",
        );
        return None;
    }

    if let Some(reason) = rejection(&subscription_id, &filter, &initial_message, context) {
        reject(&sessions, context, &subscription_id, &reason);
        return None;
    }

    let limits = get_nip77_limits(&context.settings);
    let Some(reservation) =
        sessions.reserve_with_cancellation(&subscription_id, limits.max_sessions_per_connection)
    else {
        reject(
            &sessions,
            context,
            &subscription_id,
            &format!(
                "blocked: too many negentropy sessions or reads in progress on this connection (max {})",
                limits.max_sessions_per_connection
            ),
        );
        return None;
    };
    let token = reservation.token();
    let context = Arc::clone(context);

    Some(Box::pin(async move {
        process(
            subscription_id,
            filter,
            initial_message,
            token,
            limits,
            sessions,
            context,
            reservation,
        )
        .await;
    }))
}

#[allow(clippy::too_many_arguments)]
async fn process(
    subscription_id: String,
    filter: Filter,
    initial_message: Vec<u8>,
    token: NegentropySessionToken,
    limits: Nip77Limits,
    sessions: Arc<NegentropySessions>,
    context: Arc<HandlerContext>,
    mut reservation: NegentropyReservation,
) {
    let items = match read_items_within_budget(
        &mut reservation,
        &context,
        &filter,
        limits.max_events_per_session,
    )
    .await
    {
        BudgetedRead::Finished(Ok(items)) => {
            sessions.end_read(token);
            items
        }
        BudgetedRead::Finished(Err(error)) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-OPEN failed to read reconciliation items"
            );
            sessions.end_read(token);
            sessions.fail_if_current(
                &subscription_id,
                token,
                &context.sink,
                &neg_err_message(
                    &subscription_id,
                    "error: unable to process negentropy request",
                    None,
                ),
            );
            return;
        }
        BudgetedRead::Cancelled => {
            // A close, replacement, timeout or drain no longer owns this id; the newer owner
            // or close path replies (or deliberately stays silent), so this worker sends
            // nothing.
            sessions.end_read(token);
            return;
        }
        BudgetedRead::BudgetTimedOut => {
            sessions.end_read(token);
            sessions.fail_if_current(
                &subscription_id,
                token,
                &context.sink,
                &neg_err_message(
                    &subscription_id,
                    "blocked: too many reconciliation reads in progress",
                    None,
                ),
            );
            return;
        }
        BudgetedRead::ReadTimedOut => {
            tracing::debug!(
                subscription_id = %subscription_id,
                max_read_duration = ?context.reconciliation_budget.max_read_duration(),
                "NEG-OPEN reconciliation read timed out"
            );
            sessions.end_read(token);
            sessions.fail_if_current(
                &subscription_id,
                token,
                &context.sink,
                &neg_err_message(
                    &subscription_id,
                    "error: reconciliation read timed out",
                    None,
                ),
            );
            return;
        }
        BudgetedRead::BudgetUnavailable => {
            sessions.end_read(token);
            sessions.fail_if_current(
                &subscription_id,
                token,
                &context.sink,
                &neg_err_message(
                    &subscription_id,
                    "error: unable to process negentropy request",
                    None,
                ),
            );
            return;
        }
    };

    // Recheck live restricted-read authority after the read: NIP-42 auth can expire while the
    // worker is waiting on PostgreSQL, and the first reconciliation reply must not expose
    // protected event ids once it has.
    if !nip42::is_reconciliation_authorized(
        &context.restricted_read_kinds(),
        &filter,
        &context.authenticated_pubkeys(),
    ) {
        sessions.fail_if_current(
            &subscription_id,
            token,
            &context.sink,
            &neg_err_message(
                &subscription_id,
                "auth-required: authentication is required to sync these event kinds",
                None,
            ),
        );
        return;
    }

    // A replacement NEG-OPEN or NEG-CLOSE may have claimed the id during the read. Then the
    // newer owner is silent here: an error would tell the client to drop the newer session.
    if !sessions.is_current(&subscription_id, token) {
        return;
    }

    if u64::try_from(items.len()).unwrap_or(u64::MAX) > limits.max_events_per_session {
        sessions.fail_if_current(
            &subscription_id,
            token,
            &context.sink,
            &neg_err_message(
                &subscription_id,
                "blocked: this query is too big",
                Some(limits.max_events_per_session),
            ),
        );
        return;
    }

    let now = context.now_secs();
    let live_items: Vec<ReconciliationItem> = items
        .into_iter()
        .filter(|item| item.expires_at.is_none_or(|expires_at| expires_at > now))
        .collect();
    let auth_filter = filter.clone();
    let frame_size_limit = u64::try_from(NEGENTROPY_FRAME_SIZE_LIMIT).unwrap_or(u64::MAX);
    let mut session = match NegentropySession::new(filter, live_items, frame_size_limit) {
        Ok(session) => session,
        Err(error) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-OPEN could not build reconciliation snapshot"
            );
            sessions.fail_if_current(
                &subscription_id,
                token,
                &context.sink,
                &neg_err_message(
                    &subscription_id,
                    "error: unable to process negentropy request",
                    None,
                ),
            );
            return;
        }
    };

    match session.reconcile(&initial_message, now) {
        Ok(output) => {
            // Ownership, live authorization and reply publication all share the
            // session-state lock, so neither a replacement nor an expired AUTH can
            // interleave between the decision and the queued frame.
            let outcome = sessions.activate_and_publish(
                &subscription_id,
                token,
                session,
                limits.session_idle_timeout_ms,
                &context.sink,
                &RelayMessage::NegMsg(NegMsgMessage {
                    subscription_id: subscription_id.clone(),
                    message: output,
                }),
                || {
                    nip42::is_reconciliation_authorized(
                        &context.restricted_read_kinds(),
                        &auth_filter,
                        &context.authenticated_pubkeys(),
                    )
                },
            );
            if outcome == PublishOutcome::Unauthorized {
                sessions.fail_if_current(
                    &subscription_id,
                    token,
                    &context.sink,
                    &neg_err_message(
                        &subscription_id,
                        "auth-required: authentication is required to sync these event kinds",
                        None,
                    ),
                );
            }
        }
        Err(error) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-OPEN sent a malformed negentropy message"
            );
            sessions.fail_if_current(
                &subscription_id,
                token,
                &context.sink,
                &neg_err_message(
                    &subscription_id,
                    "invalid: malformed negentropy message",
                    None,
                ),
            );
        }
    }
}

/// How one budgeted opening read ended.
enum BudgetedRead {
    /// The repository stream finished (successfully or with its own error).
    Finished(Result<Vec<ReconciliationItem>, RelayError>),
    /// A close, replacement, timeout or drain cancelled the pending reservation.
    Cancelled,
    /// The shared budget did not free a permit before the opening read's deadline.
    BudgetTimedOut,
    /// The permit was acquired, but the repository read itself exceeded the deadline.
    ReadTimedOut,
    /// The raw budget semaphore closed; the request is answered generically.
    BudgetUnavailable,
}

/// The budget permit and repository cleanup handles for one live opening read.
///
/// Dropping the lease drops the stream and hands the permit to a cleanup task that awaits
/// the backend's `settled` future, so a timed-out, cancelled, early-capped or aborted socket
/// read never returns its reader-pool slot while SQLx still holds the connection (#1689).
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

/// Acquires one permit from the relay-wide reconciliation budget and runs the opening read
/// under a single deadline covering both the wait and the database work (#1689).
///
/// The permit is transferred to [`ReadLease`] only once the repository read is open; every
/// path that exits early hands it to cleanup rather than releasing it while a connection may
/// still be in use.
async fn read_items_within_budget(
    reservation: &mut NegentropyReservation,
    context: &HandlerContext,
    filter: &Filter,
    max_events: u64,
) -> BudgetedRead {
    let max_read_duration = context.reconciliation_budget.max_read_duration();
    let deadline = tokio::time::Instant::now() + max_read_duration;
    let permit = tokio::select! {
        biased;
        _ = reservation.cancelled() => return BudgetedRead::Cancelled,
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

    let cap = usize::try_from(max_events)
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    let max_items = u64::try_from(cap).unwrap_or(u64::MAX);
    let opened = tokio::select! {
        biased;
        _ = reservation.cancelled() => {
            drop(permit);
            return BudgetedRead::Cancelled;
        }
        opened = tokio::time::timeout_at(
            deadline,
            context
                .stores
                .events
                .open_reconciliation_read(filter, max_items),
        ) => opened,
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
            _ = reservation.cancelled() => return BudgetedRead::Cancelled,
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

fn rejection(
    subscription_id: &str,
    filter: &Filter,
    initial_message: &[u8],
    context: &HandlerContext,
) -> Option<String> {
    let limits = subscription_limits(&context.settings);
    let max_filter_values = limits
        .and_then(|limits| limits.max_filter_values)
        .unwrap_or(0);

    if max_filter_values > 0 && count_filter_values(filter) as u64 > max_filter_values {
        return Some(format!(
            "blocked: too many filter values (max {max_filter_values})"
        ));
    }

    if let Some(max_id_length) = limits.and_then(|limits| limits.max_subscription_id_length)
        && subscription_id.encode_utf16().count() as u64 > max_id_length
    {
        return Some(format!(
            "invalid: subscription id too long (max {max_id_length})"
        ));
    }

    if !initial_message
        .first()
        .is_some_and(|byte| (0x60..=0x6f).contains(byte))
    {
        return Some("invalid: malformed negentropy message".to_owned());
    }

    // NIP-42: reconciliation reveals the id of every event the filter matches, so a filter
    // that could match a restricted kind must be scoped to the client's own pubkeys.
    if !nip42::is_reconciliation_authorized(
        &context.restricted_read_kinds(),
        filter,
        &context.authenticated_pubkeys(),
    ) {
        return Some(
            "auth-required: authentication is required to sync these event kinds".to_owned(),
        );
    }

    None
}

fn reject(
    sessions: &NegentropySessions,
    context: &HandlerContext,
    subscription_id: &str,
    reason: &str,
) {
    // NIP-77: after a NEG-ERR the subscription is closed, so a rejected NEG-OPEN also ends
    // any session the client already had under that id.
    sessions.close_and_publish(
        subscription_id,
        &context.sink,
        &neg_err_message(subscription_id, reason, None),
    );
}
