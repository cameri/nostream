//! The relay's membership-list publish helper. The publisher itself lives in
//! `nostream_storage::nip43_membership`, shared with the services and the daemon.

use std::sync::Arc;

use nostream_storage::nip43_membership::MembershipListPublisher;

use crate::handlers::HandlerContext;

/// Publishes the membership list when the settings ask for it, and does nothing otherwise.
pub async fn publish_membership_list(context: &HandlerContext) {
    MembershipListPublisher::new(
        Arc::clone(&context.settings),
        Arc::clone(&context.clock),
        Arc::clone(&context.stores.events),
        Arc::clone(&context.stores.users),
        Arc::clone(&context.keys),
        context.broadcast_sender(),
    )
    .with_cache(context.membership_cache.clone())
    .publish()
    .await;
}
