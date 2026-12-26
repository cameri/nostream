//! The `neg-msg-message-handler.ts` handler (NIP-77).

use nostream_core::messages::{NegMsgMessage, RelayMessage};
use nostream_core::nip42;

use crate::handlers::{HandlerContext, neg_err_message};
use crate::negentropy_sessions::PublishOutcome;
use crate::nip77::is_nip77_active;

/// `handleMessage` (`:22-68`): answer one round of an open negentropy session.
pub fn handle(message: NegMsgMessage, context: &HandlerContext) {
    let subscription_id = message.subscription_id;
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
        return;
    }

    let Some((session, token)) = sessions.touch(&subscription_id) else {
        context.send_neg_err(
            &subscription_id,
            "closed: unknown negentropy subscription",
            None,
        );
        return;
    };

    let filter = session
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .filter
        .clone();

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
        return;
    }

    let result = {
        let mut session = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        session.reconcile(&message.message, context.now_secs())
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
        Err(error) => {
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
