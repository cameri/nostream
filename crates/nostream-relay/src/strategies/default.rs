//! The `default` event strategy. Mirrors `src/handlers/event-strategies/default-event-strategy.ts`.
//!
//! `EventRepository::create`, then `["OK",<id>,true,""]` when a row was inserted or
//! `["OK",<id>,true,"duplicate:"]` when it was not, then a broadcast **only** on insert.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use nostream_core::Event;

use crate::error::RelayError;
use crate::handlers::HandlerContext;
use crate::strategies::{EventStrategy, broadcast_event, event_record};

/// The default arm: kinds with no dedicated strategy.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultStrategy;

impl EventStrategy for DefaultStrategy {
    fn execute<'a>(
        &'a self,
        event: &'a Arc<Event>,
        context: &'a HandlerContext,
    ) -> Pin<Box<dyn Future<Output = Result<(), RelayError>> + Send + 'a>> {
        Box::pin(async move {
            let record = event_record(event, context);

            let count = context.stores.events.create(&record).await?;

            let message = if count > 0 { "" } else { "duplicate:" };

            context.send_ok(event.id, true, message, None);

            if count > 0 {
                broadcast_event(event, context);
            }

            Ok(())
        })
    }
}
