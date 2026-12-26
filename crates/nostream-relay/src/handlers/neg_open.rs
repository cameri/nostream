//! The `neg-open-message-handler.ts` handler (NIP-77).

use std::sync::Arc;

use futures_util::StreamExt;
use nostream_core::Filter;
use nostream_core::filter::count_filter_values;
use nostream_core::messages::{NegErrMessage, NegMsgMessage, NegOpenMessage, RelayMessage};
use nostream_core::negentropy::{Negentropy, storage_from_items};
use nostream_core::nip42;
use nostream_storage::StorageError;
use nostream_storage::repositories::ReconciliationItem;

use crate::handlers::{HandlerContext, HandlerFuture};
use crate::negentropy_sessions::{NegentropySession, NegentropySessionToken, NegentropySessions};
use crate::nip77::{
    NEGENTROPY_FRAME_SIZE_LIMIT, Nip77Limits, get_nip77_limits, is_nip77_active,
    subscription_limits,
};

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
    let Some(token) = sessions.reserve(&subscription_id, limits.max_sessions_per_connection) else {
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
) {
    let items = match read_items(&context, &filter, limits.max_events_per_session).await {
        Ok(items) => {
            sessions.end_read(token);
            items
        }
        Err(error) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-OPEN failed to read reconciliation items"
            );
            let current = sessions.is_current(&subscription_id, token);
            if current {
                sessions.release(&subscription_id, token);
            }
            sessions.end_read(token);

            if current {
                send_error(
                    &context,
                    &subscription_id,
                    "error: unable to process negentropy request",
                    None,
                );
            }
            return;
        }
    };

    // A replacement NEG-OPEN or NEG-CLOSE may have claimed the id during the read. Then the
    // newer owner is silent here: an error would tell the client to drop the newer session.
    if !sessions.is_current(&subscription_id, token) {
        return;
    }

    if u64::try_from(items.len()).unwrap_or(u64::MAX) > limits.max_events_per_session {
        sessions.release(&subscription_id, token);
        send_error(
            &context,
            &subscription_id,
            "blocked: this query is too big",
            Some(limits.max_events_per_session),
        );
        return;
    }

    let storage = match storage_from_items(
        items
            .into_iter()
            .map(|item| (item.created_at, item.event_id)),
    ) {
        Ok(storage) => storage,
        Err(error) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-OPEN could not build reconciliation storage"
            );
            sessions.release(&subscription_id, token);
            send_error(
                &context,
                &subscription_id,
                "error: unable to process negentropy request",
                None,
            );
            return;
        }
    };

    let frame_size_limit = u64::try_from(NEGENTROPY_FRAME_SIZE_LIMIT).unwrap_or(u64::MAX);
    let mut negentropy = match Negentropy::owned(storage, frame_size_limit) {
        Ok(negentropy) => negentropy,
        Err(error) => {
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-OPEN could not start negentropy"
            );
            sessions.release(&subscription_id, token);
            send_error(
                &context,
                &subscription_id,
                "error: unable to process negentropy request",
                None,
            );
            return;
        }
    };

    match negentropy.reconcile(&initial_message) {
        Ok(output) => {
            let session = NegentropySession { negentropy, filter };
            if sessions.activate(
                &subscription_id,
                token,
                session,
                limits.session_idle_timeout_ms,
            ) {
                context.sink.send(&RelayMessage::NegMsg(NegMsgMessage {
                    subscription_id,
                    message: output,
                }));
            }
        }
        Err(error) => {
            sessions.release(&subscription_id, token);
            tracing::debug!(
                error = %error,
                subscription_id = %subscription_id,
                "NEG-OPEN sent a malformed negentropy message"
            );
            send_error(
                &context,
                &subscription_id,
                "invalid: malformed negentropy message",
                None,
            );
        }
    }
}

async fn read_items(
    context: &HandlerContext,
    filter: &Filter,
    max_events: u64,
) -> Result<Vec<ReconciliationItem>, StorageError> {
    let mut stream = context
        .stores
        .events
        .find_reconciliation_items(filter)
        .await?;
    let cap = usize::try_from(max_events)
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    let mut items = Vec::new();

    while let Some(item) = stream.next().await {
        items.push(item?);
        if items.len() >= cap {
            break;
        }
    }

    Ok(items)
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
    sessions.close(subscription_id);
    send_error(context, subscription_id, reason, None);
}

fn send_error(
    context: &HandlerContext,
    subscription_id: &str,
    reason: &str,
    max_records: Option<u64>,
) {
    context.sink.send(&RelayMessage::NegErr(NegErrMessage {
        subscription_id: subscription_id.to_owned(),
        message: reason.to_owned(),
        max_records,
    }));
}
