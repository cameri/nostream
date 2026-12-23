//! Event validation against the base schema. Mirrors `src/utils/validation.ts`,
//! `src/schemas/event-schema.ts` and the id/signature half of `src/utils/event.ts`
//! (`isEventIdValid`, `isEventSignatureValid`).
//!
//! [`validate_event`] is the schema check the codec runs before a frame reaches a handler. It
//! reports the schema's own message for a malformed field, which is what the NOTICE carries.

use crate::error::{CoreError, EventError, SchemaViolation};
use crate::event::{Event, Kind, Tag};

/// The geohash alphabet (`GEOHASH_BASE32`, `src/utils/geohash.ts:2`).
const GEOHASH_BASE32: &str = "0123456789bcdefghjkmnpqrstuvwxyz";

/// The largest integer JavaScript represents exactly (`Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// The exclusive upper bound of `createdAtSchema` (`Math.log10(value) < 10`), shared with the
/// decoder's `created_at` check and the filter's `since`/`until` validation, so the window is
/// written once.
pub(crate) const CREATED_AT_LIMIT: i64 = 10_000_000_000;

/// Kind 7, `EventKinds.REACTION`.
const REACTION_KIND: Kind = Kind(7);

/// Kind 17, `EventKinds.EXTERNAL_CONTENT_REACTION`.
const EXTERNAL_CONTENT_REACTION_KIND: Kind = Kind(17);

/// Kind 10002, `EventKinds.RELAY_LIST`.
const RELAY_LIST_KIND: Kind = Kind(10_002);

/// Validates an event against the base schema (`eventSchema.parse`, `src/schemas/event-schema.ts`).
///
/// The hex fields' length and alphabet are carried by `EventId`, `Pubkey` and `Signature`, so
/// what is left is `created_at`, the tag tuples, and the kind-7/17/10002/geohash refinements.
pub fn validate_event(event: &Event) -> Result<(), CoreError> {
    check_event_shape(event)
        .map_err(|violation| CoreError::InvalidEvent(EventError::Schema(violation)))
}

/// The conformance checks `validate_event` applies, reporting the schema's message.
fn check_event_shape(event: &Event) -> Result<(), SchemaViolation> {
    if event.created_at < 0 {
        return Err(SchemaViolation::CreatedAtBeforeEpoch);
    }

    if event.created_at > MAX_SAFE_INTEGER || event.created_at >= CREATED_AT_LIMIT {
        return Err(SchemaViolation::InvalidTimestamp);
    }

    for tag in &event.tags {
        check_tag(tag)?;
    }

    check_refinements(event)
}

fn check_tag(tag: &Tag) -> Result<(), SchemaViolation> {
    if tag.is_empty() {
        return Err(SchemaViolation::EmptyTag);
    }

    if tag[0].is_empty() {
        return Err(SchemaViolation::EmptyTagName);
    }

    Ok(())
}

/// The `superRefine` block of `eventSchema` (`src/schemas/event-schema.ts:42-94`), in the
/// same order: kind 7, else kind 17, else the relay-list rule, then the geohash rule for
/// every event.
fn check_refinements(event: &Event) -> Result<(), SchemaViolation> {
    if event.kind == REACTION_KIND {
        let has_target = event.tags.iter().any(|tag| {
            matches!(tag.first().map(String::as_str), Some("e" | "a"))
                && tag.get(1).is_some_and(|value| !value.is_empty())
        });

        if !has_target {
            return Err(SchemaViolation::ReactionMissingTarget);
        }
    } else if event.kind == EXTERNAL_CONTENT_REACTION_KIND {
        let has_kind_tag = event.tags.iter().any(|tag| {
            tag.first().map(String::as_str) == Some("k")
                && tag.get(1).is_some_and(|v| !v.is_empty())
        });
        let has_index_tag = event.tags.iter().any(|tag| {
            tag.first().map(String::as_str) == Some("i")
                && tag.get(1).is_some_and(|v| !v.is_empty())
        });

        if !has_kind_tag || !has_index_tag {
            return Err(SchemaViolation::ExternalContentReactionMissingTags);
        }
    } else if event.kind == RELAY_LIST_KIND {
        for tag in &event.tags {
            if tag.first().map(String::as_str) == Some("r")
                && !tag.get(1).is_some_and(|url| is_valid_url(url))
            {
                return Err(SchemaViolation::InvalidRelayUrl);
            }
        }
    }

    for tag in &event.tags {
        if tag.first().map(String::as_str) == Some("g")
            && !tag.get(1).is_some_and(|value| is_geohash(value))
        {
            return Err(SchemaViolation::InvalidGeohash);
        }
    }

    Ok(())
}

/// `GEOHASH_PATTERN`: one or more base32 characters (`src/utils/geohash.ts:6`).
fn is_geohash(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| GEOHASH_BASE32.contains(character))
}

/// `z.string().url()`, which is WHATWG `new URL(value)` behind a try/catch: an absolute URL
/// with a scheme and a non-empty host.
fn is_valid_url(value: &str) -> bool {
    match url::Url::parse(value) {
        Ok(url) => url.host_str().is_some_and(|host| !host.is_empty()),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::event::{EventId, Pubkey, Signature};

    fn event(created_at: i64, kind: Kind, tags: Vec<Vec<&str>>) -> Event {
        Event {
            id: EventId::from_byte_array([0u8; 32]),
            pubkey: Pubkey::from_byte_array([1u8; 32]),
            created_at,
            kind,
            tags: tags
                .into_iter()
                .map(|tag| tag.into_iter().map(str::to_owned).collect())
                .collect(),
            content: String::new(),
            sig: Signature::from_byte_array([2u8; 64]),
        }
    }

    #[test]
    fn validate_event_maps_each_shape_fault_to_its_typed_violation() {
        assert!(matches!(
            validate_event(&event(-1, Kind::TEXT_NOTE, Vec::new())),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::CreatedAtBeforeEpoch
            )))
        ));
        assert!(matches!(
            validate_event(&event(CREATED_AT_LIMIT, Kind::TEXT_NOTE, Vec::new())),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::InvalidTimestamp
            )))
        ));
        assert!(matches!(
            validate_event(&event(1, Kind::TEXT_NOTE, vec![Vec::new()])),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::EmptyTag
            )))
        ));
        assert!(matches!(
            validate_event(&event(1, Kind::TEXT_NOTE, vec![vec![""]])),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::EmptyTagName
            )))
        ));
        assert!(matches!(
            validate_event(&event(1, REACTION_KIND, Vec::new())),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::ReactionMissingTarget
            )))
        ));
        assert!(matches!(
            validate_event(&event(1, EXTERNAL_CONTENT_REACTION_KIND, Vec::new())),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::ExternalContentReactionMissingTags
            )))
        ));
        assert!(matches!(
            validate_event(&event(1, RELAY_LIST_KIND, vec![vec!["r", "not a url"]])),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::InvalidRelayUrl
            )))
        ));
        assert!(matches!(
            validate_event(&event(1, Kind::TEXT_NOTE, vec![vec!["g", "INVALID"]])),
            Err(CoreError::InvalidEvent(EventError::Schema(
                SchemaViolation::InvalidGeohash
            )))
        ));
    }
}
