//! The `neg-close-message-handler.ts` handler (NIP-77).

use nostream_core::messages::NegCloseMessage;

use crate::handlers::HandlerContext;

/// `handleMessage`: NIP-77 defines no reply to NEG-CLOSE, and closing an unknown id is a
/// harmless no-op.
pub fn handle(message: NegCloseMessage, context: &HandlerContext) {
    context
        .connection
        .negentropy_sessions()
        .close(&message.subscription_id);
}
