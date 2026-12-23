//! The `delete` event strategy. Mirrors `src/handlers/event-strategies/delete-event-strategy.ts`.
//!
//! A NIP-09 request names its targets two ways, and each is one storage call for the whole
//! request:
//!
//! - an `e` tag whose value parses as an event id — exact 32 bytes of lowercase hex, which is
//!   what `EventId`'s own parser accepts — goes to `delete_by_pubkey_and_ids`, deduplicated and
//!   capped at `MAX_EVENT_IDS_PER_REQUEST`;
//! - an `a` tag naming `<kind>:<pubkey>:<d>` goes to `delete_by_addresses`, which resolves and
//!   deletes the whole batch in one transaction (see [`EventRepository::delete_by_addresses`]).
//!
//! The second is deliberately *not* "read the row, then delete its id": a read is bounded by
//! the backend's page, so an address could sit outside it, and a read and a delete are two
//! operations, so a replacement landing between them would survive the delete the client was
//! told had happened. One operation per request is what makes the `OK` true.
//!
//! The deletions run **before** the request itself is stored, so a client that re-reads after
//! the `OK` sees them already applied. Then the common create-or-dedupe.
//!
//! The tag-reading rules live in `nostream_core::nip09`, shared with the event import.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use nostream_core::Event;
use nostream_core::nip09::{DeletionTargets, deletion_targets};

use crate::error::RelayError;
use crate::handlers::HandlerContext;
use crate::strategies::{EventStrategy, broadcast_event, event_record};

/// The `delete` arm.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeleteStrategy;

impl EventStrategy for DeleteStrategy {
    fn execute<'a>(
        &'a self,
        event: &'a Arc<Event>,
        context: &'a HandlerContext,
    ) -> Pin<Box<dyn Future<Output = Result<(), RelayError>> + Send + 'a>> {
        Box::pin(async move {
            let DeletionTargets { ids, addresses } = match deletion_targets(event) {
                Ok(targets) => targets,
                Err(refusal) => {
                    context.send_ok(event.id, false, &refusal.to_string(), None);

                    return Ok(());
                }
            };

            if !ids.is_empty() {
                context
                    .stores
                    .events
                    .delete_by_pubkey_and_ids(&event.pubkey, &ids)
                    .await?;
            }

            if !addresses.is_empty() {
                context
                    .stores
                    .events
                    .delete_by_addresses(&event.pubkey, &addresses, event.created_at)
                    .await?;
            }

            let record = event_record(event, context);
            let count = context.stores.events.create(&record).await?;

            context.send_ok(
                event.id,
                true,
                if count > 0 { "" } else { "duplicate:" },
                None,
            );

            if count > 0 {
                broadcast_event(event, context);
            }

            Ok(())
        })
    }
}
