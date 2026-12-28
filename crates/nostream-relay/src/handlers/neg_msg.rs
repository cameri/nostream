//! The `neg-msg-message-handler.ts` handler (NIP-77).

use std::collections::HashSet;
use std::sync::Arc;

use nostream_core::EventId;
use nostream_core::Filter;
use nostream_core::messages::{NegMsgMessage, RelayMessage};
use nostream_core::nip42;

use crate::error::RelayError;
use crate::handlers::reconciliation_read::{BudgetedRead, ReadPurpose, read_items_within_budget};
use crate::handlers::{HandlerContext, HandlerFuture, neg_err_message};
use crate::negentropy_sessions::{NegentropyRound, PublishOutcome, RoundAdmission};
use crate::nip77::is_nip77_active;

/// The handler's ordering-sensitive prefix: take the session, restart its idle timer, and
/// check current authorization on the connection loop before spawning the visibility refresh
/// and reconciliation continuation.
pub fn begin(message: NegMsgMessage, context: &Arc<HandlerContext>) -> Option<HandlerFuture> {
    let subscription_id = message.subscription_id.clone();
    let sessions = context.connection.negentropy_sessions();

    if !is_nip77_active(&context.settings) {
        // Turned off while a session was open: end it instead of leaving it half-served.
        sessions.close_and_publish(
            &subscription_id,
            &context.sink,
            &neg_err_message(
                &subscription_id,
                "blocked: NIP-77 is disabled by relay configuration",
                None,
            ),
        );
        return None;
    }

    let round = match sessions.begin_round(&subscription_id) {
        RoundAdmission::Ready(round) => round,
        RoundAdmission::Missing => {
            context.send_neg_err(
                &subscription_id,
                "closed: unknown negentropy subscription",
                None,
            );
            return None;
        }
        RoundAdmission::Busy(token) => {
            sessions.fail_if_current(
                &subscription_id,
                token,
                &context.sink,
                &neg_err_message(
                    &subscription_id,
                    "blocked: a reconciliation round is already in progress",
                    None,
                ),
            );
            return None;
        }
    };
    let token = round.token();
    let (filter, candidates) = {
        let session = round.session();
        let session = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (session.filter.clone(), session.snapshot_ids())
    };

    // Access can lapse while a session is open (e.g. NIP-42 auth expiring), so check it on
    // every message.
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
        return None;
    }

    let context = Arc::clone(context);

    Some(Box::pin(async move {
        process(message, round, filter, candidates, context).await;
    }))
}

enum RoundFailure {
    Visibility(RelayError),
    Reconcile(RelayError),
}

async fn process(
    message: NegMsgMessage,
    mut round: NegentropyRound,
    filter: Filter,
    candidates: Vec<EventId>,
    context: Arc<HandlerContext>,
) {
    let subscription_id = message.subscription_id.clone();
    let sessions = context.connection.negentropy_sessions();
    let token = round.token();
    let session = round.session();

    // Revalidate the session's snapshot against the store's current visibility before every
    // round, so events soft-deleted or hidden by NIP-56 moderation after NEG-OPEN cannot be
    // disclosed by a later NEG-MSG (#1690). The check is restricted to the sealed snapshot's
    // candidates, so newly arrived events cannot displace an older snapshot id.
    let live_items = match read_items_within_budget(
        round.cancellation(),
        &context,
        &filter,
        ReadPurpose::Visibility {
            candidates: &candidates,
        },
    )
    .await
    {
        BudgetedRead::Finished(Ok(items)) => items,
        BudgetedRead::Finished(Err(error)) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-MSG could not refresh reconciliation snapshot"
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
        BudgetedRead::Cancelled => {
            // A close, replacement, timeout or drain already removed this session; the close
            // path or its timer replies, so this stale round stays silent.
            return;
        }
        BudgetedRead::BudgetTimedOut => {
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
                "NEG-MSG snapshot refresh timed out"
            );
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

    if !sessions.is_current(&subscription_id, token) {
        return;
    }

    let live_ids: HashSet<EventId> = live_items.into_iter().map(|item| item.event_id).collect();
    let result = {
        let mut session = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match session.retain_current_visibility(&live_ids) {
            Ok(()) => session
                .reconcile(&message.message, context.now_secs())
                .map_err(RoundFailure::Reconcile),
            Err(error) => Err(RoundFailure::Visibility(error)),
        }
    };

    match result {
        Ok(output) => {
            // The session-state lock makes this publication atomic with replacement, close,
            // idle-timeout and live-auth transitions; a stale or unauthorized round is
            // dropped rather than sent.
            let outcome = sessions.publish_if_current(
                &subscription_id,
                token,
                &context.sink,
                &RelayMessage::NegMsg(NegMsgMessage {
                    subscription_id: subscription_id.clone(),
                    message: output,
                }),
                || {
                    nip42::is_reconciliation_authorized(
                        &context.restricted_read_kinds(),
                        &filter,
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
        Err(RoundFailure::Visibility(error)) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-MSG could not rebuild reconciliation snapshot"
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
        }
        Err(RoundFailure::Reconcile(error)) => {
            // NIP-77: after a NEG-ERR the subscription is closed.
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-MSG sent a malformed negentropy message"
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
