//! One publish, as the hub carries it: the handler's shared event, and its body encoded on
//! first use.

use std::sync::{Arc, OnceLock};

use crate::event::Event;
use crate::messages::EncodedEventBody;

/// One publish, as the hub carries it: the handler's shared event, and its body encoded on
/// first use.
///
/// The body is lazy because most accepted events match no subscription, and an eager encode
/// would charge every one of them a serialization it does not pay today (ADR 0034, D49).
#[derive(Debug)]
pub struct PublishedEvent {
    event: Arc<Event>,
    body: OnceLock<EncodedEventBody>,
}

impl PublishedEvent {
    /// Wraps the event a producer already holds as one shared value.
    pub fn new(event: Arc<Event>) -> Self {
        Self {
            event,
            body: OnceLock::new(),
        }
    }

    /// The shared event a receiver matches subscriptions against.
    pub fn event(&self) -> &Event {
        &self.event
    }

    /// The event's body, encoded once however many connections and subscriptions read it.
    pub fn body(&self) -> &EncodedEventBody {
        self.body
            .get_or_init(|| EncodedEventBody::encode(&self.event))
    }
}
