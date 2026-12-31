//! The `event-message-handler.ts` handler.
//!
//! The pipeline is the capture's, in the capture's order
//! (`src/handlers/event-message-handler.ts:66-167`), and every reason string is verbatim:
//! validity → expiry → event rate limit → acceptance gate → authentication → protected
//! events → request-to-vanish → admission → NIP-05 → adaptive-PoW sample → strategy dispatch.

use std::sync::Arc;

use nostream_config::settings::{ContentLimits, ContentLimitsOrVec, EventLimits, Settings};
use nostream_core::adaptive_pow::{self, AdaptivePowConfig, WotPowThreshold};
use nostream_core::constants::ALL_RELAYS;
use nostream_core::nip05;
use nostream_core::{Event, Kind, crypto, expiration, pow, time};

use crate::error::RelayError;
use crate::handlers::HandlerContext;
use crate::limits::kind_selector_matches;
use crate::strategies::{EventStrategy, Strategy};

/// `EventKinds.REACTION`.
const REACTION_KIND: Kind = Kind(7);

/// `EventKinds.SET_METADATA`.
const SET_METADATA_KIND: Kind = Kind(0);

/// `EventKinds.REPOST` and `EventKinds.GENERIC_REPOST`.
const REPOST_KINDS: [Kind; 2] = [Kind(6), Kind(16)];

/// `EventKinds.AUTH`.
const AUTH_KIND: Kind = Kind(22_242);

/// `EventKinds.NIP43_JOIN_REQUEST`, `NIP43_INVITE_REQUEST`, `NIP43_LEAVE_REQUEST`.
const NIP43_REQUEST_KINDS: [Kind; 3] = [Kind(28_934), Kind(28_935), Kind(28_936)];

/// The capture's answer when the event could not be processed for a reason that is not a
/// decision about the publisher (`event-message-handler.ts:360-374` lets such an error
/// escape; the adapter sends no frame, and this is the frame the port sends instead).
const UNAVAILABLE: &str = "error: unable to process event";

/// What an admission gate answered.
enum Gate {
    /// The gate decided, and the client is told its reason.
    Refused(&'static str),
    /// The gate could not read its store: not a policy decision, so not a policy string.
    Unavailable,
}

/// Answers a gate's outcome with the frame its answer calls for.
fn answer_gate(context: &HandlerContext, event_id: nostream_core::EventId, gate: Gate) {
    match gate {
        Gate::Refused(reason) => context.send_ok(event_id, false, reason, None),
        Gate::Unavailable => context.send_ok(event_id, false, UNAVAILABLE, None),
    }
}

/// The handler's entry point (`handleMessage`).
pub async fn handle(event: Event, context: &HandlerContext) {
    // Before any validation: the family counts what clients sent, not what the relay kept.
    context.metrics.event_received(event.kind.0);

    if let Some(reason) = is_event_valid(&event, context.relay_url()) {
        context.send_ok(event.id, false, &reason, None);
        return;
    }

    let now = context.now_secs();

    if expiration::is_expired_event(&event, now) {
        context.send_ok(event.id, false, "event is expired", None);
        return;
    }

    // The capture resolves the relay key at the top of `isRateLimited`; without one the
    // throw surfaces as this frame (measured; ADR 0004).
    let relay_public_key = match context.keys.resolve(context.relay_url()) {
        Ok(keys) => keys.public_key,
        Err(error) => {
            tracing::debug!(error = %error, "no relay signing key; refusing the event");
            context.send_ok(event.id, false, UNAVAILABLE, None);
            return;
        }
    };

    match context.limits.event_backoff(
        &event,
        &context.connection.remote_address,
        Some(&relay_public_key),
    ) {
        Ok(Some(backoff)) => {
            context.send_ok(
                event.id,
                false,
                "rate-limited: slow down",
                Some(backoff.to_string()),
            );
            return;
        }
        Ok(None) => {}
        Err(error) => {
            // Fail closed: an unavailable limiter must not leave the gate open.
            tracing::warn!(error = %error, "rate limiter unavailable; refusing the event");
            context.send_ok(event.id, false, "error: rate limiter unavailable", None);
            return;
        }
    }

    if let Some(reason) = can_accept_event(&event, context, now, &relay_public_key) {
        context.send_ok(event.id, false, &reason, None);
        return;
    }

    if let Some(reason) = is_authentication_required(&event, context, &relay_public_key) {
        context.send_ok(event.id, false, &reason, None);
        return;
    }

    if let Some(reason) = is_protected_event_blocked(&event, context) {
        context.send_ok(event.id, false, &reason, None);
        return;
    }

    // ADR 0039, D65: hold the author's lock from the vanish check through strategy execution,
    // so a publish and a kind-62 request from one author never interleave.
    let _author_lock = context.author_locks.acquire(event.pubkey).await;

    if let Some(gate) = is_blocked_by_request_to_vanish(&event, context, &relay_public_key).await {
        answer_gate(context, event.id, gate);
        return;
    }

    if let Some(gate) = is_user_admitted(&event, context, &relay_public_key).await {
        answer_gate(context, event.id, gate);
        return;
    }

    if let Some(gate) = check_nip05_verification(&event, context, &relay_public_key).await {
        answer_gate(context, event.id, gate);
        return;
    }

    if let Some(pow_settings) = context
        .settings
        .limits
        .as_ref()
        .and_then(|limits| limits.event.as_ref())
        .and_then(|event| event.pow.as_ref())
        .filter(|pow| pow.enabled)
    {
        let mut state = context
            .pow
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        state.record_event(pow_settings.period_ms, context.now_ms());
    }

    // The capture's `error: event not supported` branch is the factory returning nothing;
    // the registry always selects an arm, so it has no occurrence here. The event is wrapped
    // once, after every gate has passed: the record clones it once and the live fan-out
    // shares this `Arc` rather than copying the payload (ADR 0034, D48).
    let event = Arc::new(event);

    if let Err(error) = Strategy.execute(&event, context).await {
        match &error {
            RelayError::NotImplemented { module } => {
                tracing::debug!(module, "strategy is not implemented");
            }
            other => tracing::error!(error = %other, "event strategy failed"),
        }

        context.send_ok(event.id, false, UNAVAILABLE, None);
    }
}

/// `isEventValid` (`:333-358`).
fn is_event_valid(event: &Event, relay_url: &str) -> Option<String> {
    match crypto::compute_event_id(event) {
        Ok(id) if id == event.id => {}
        _ => return Some("invalid: event id does not match".to_owned()),
    }

    if crypto::verify_event_signature(event).is_err() {
        return Some("invalid: event signature verification failed".to_owned());
    }

    if event.kind == Kind::REQUEST_TO_VANISH && !event.is_request_to_vanish(Some(relay_url)) {
        return Some("invalid: request to vanish relay tag invalid".to_owned());
    }

    if matches!(
        event.kind,
        Kind::SEAL | Kind::DIRECT_MESSAGE | Kind::FILE_MESSAGE | Kind::MARMOT_WELCOME_RUMOR
    ) {
        return Some(format!(
            "blocked: kind {} events must not be published directly; wrap them in a kind 1059 gift wrap",
            event.kind
        ));
    }

    if event.kind == AUTH_KIND {
        return Some("invalid: auth events must be sent using the AUTH message type".to_owned());
    }

    None
}

/// `canAcceptEvent` (`:175-283`).
fn can_accept_event(
    event: &Event,
    context: &HandlerContext,
    now: i64,
    relay_public_key: &nostream_core::Pubkey,
) -> Option<String> {
    if event.pubkey == *relay_public_key {
        return None;
    }

    let settings: &Settings = context.settings.as_ref();
    let limits = settings
        .limits
        .as_ref()
        .and_then(|limits| limits.event.as_ref());

    if let Some(limits) = limits {
        for content in content_limits(limits.content.as_ref()) {
            if let Some(reason) = check_content_limit(event, content) {
                return Some(reason);
            }
        }

        if let Some(created_at) = &limits.created_at
            && let Err(error) = time::check_created_at(
                event.created_at,
                now,
                created_at.max_positive_delta,
                created_at.max_negative_delta,
            )
        {
            // The error's text already carries the capture's `rejected: ` prefix.
            return Some(error.to_string());
        }

        let rate = limits.pow.as_ref().map_or(0.0, |pow| {
            context
                .pow
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .current_events_per_second(pow.period_ms)
        });
        // The graph's lookup is asynchronous and this gate is synchronous, so no WoT distance
        // reaches the policy yet (`wot.rs`, ADR 0004): the reduction is granted to nobody.
        let required = required_difficulty(Some(limits), rate, None);
        let observed = pow::leading_zero_bits(event.id.as_bytes());

        if observed < required {
            return Some(format!("pow: difficulty {observed}<{required}"));
        }

        if let Some(minimum) = limits
            .pubkey
            .as_ref()
            .map(|pubkey| pubkey.min_leading_zero_bits)
            .filter(|minimum| *minimum > 0)
        {
            let observed = pow::leading_zero_bits(event.pubkey.as_bytes());

            if observed < minimum {
                return Some(format!("pow: pubkey difficulty {observed}<{minimum}"));
            }
        }

        if let Some(pubkey_limits) = &limits.pubkey {
            let pubkey = event.pubkey.to_string();

            if pubkey_limits.whitelist.as_ref().is_some_and(|whitelist| {
                !whitelist.is_empty() && !whitelist.iter().any(|entry| entry.0 == pubkey)
            }) {
                return Some("blocked: pubkey not allowed".to_owned());
            }

            if pubkey_limits
                .blacklist
                .as_ref()
                .is_some_and(|blacklist| blacklist.iter().any(|entry| entry.0 == pubkey))
            {
                return Some("blocked: pubkey not allowed".to_owned());
            }
        }

        if let Some(kind_limits) = &limits.kind {
            if kind_limits.whitelist.as_ref().is_some_and(|whitelist| {
                !whitelist.is_empty()
                    && !whitelist
                        .iter()
                        .any(|selector| kind_selector_matches(*selector, event.kind))
            }) {
                return Some(format!("blocked: event kind {} not allowed", event.kind));
            }

            if kind_limits.blacklist.as_ref().is_some_and(|blacklist| {
                blacklist
                    .iter()
                    .any(|selector| kind_selector_matches(*selector, event.kind))
            }) {
                return Some(format!("blocked: event kind {} not allowed", event.kind));
            }
        }
    }

    None
}

/// `ContentLimits | ContentLimits[]`: one rule or a list of them.
fn content_limits(limits: Option<&ContentLimitsOrVec>) -> Vec<&ContentLimits> {
    match limits {
        Some(ContentLimitsOrVec::One(limit)) => vec![limit],
        Some(ContentLimitsOrVec::Many(limits)) => limits.iter().collect(),
        None => Vec::new(),
    }
}

fn check_content_limit(event: &Event, limit: &ContentLimits) -> Option<String> {
    let max_length = limit.max_length.filter(|max_length| *max_length > 0)?;

    // `String.prototype.length` counts UTF-16 code units.
    let length = event.content.encode_utf16().count() as u64;

    if length <= max_length {
        return None;
    }

    let applies = limit.kinds.as_ref().is_none_or(|kinds| {
        kinds
            .iter()
            .any(|selector| kind_selector_matches(*selector, event.kind))
    });

    applies.then(|| format!("rejected: content is longer than {max_length} bytes"))
}

/// The required proof-of-work difficulty: the floor enforced at `events_per_second`, reduced by
/// the WoT policy for a publisher's `distance`.
///
/// The adaptive arm scales `floor_bits` up to `ceiling_bits` with the measured rate
/// (`getCurrentDifficulty`) and then applies the closest eligible threshold (`applyWotPowPolicy`);
/// otherwise the static event-id floor answers. `0` means no requirement.
///
/// The NIP-11 document answers this with a zero rate and no distance, which is the lowest
/// difficulty any client may be accepted at. The capture's
/// `ceil(floor_bits × difficulty_factor)` discount is therefore not advertised while no
/// distance reaches the handler: the graph's lookup resolves asynchronously and the event gate
/// is synchronous, so nothing supplies one yet.
pub fn required_difficulty(
    event: Option<&EventLimits>,
    events_per_second: f64,
    distance: Option<u32>,
) -> u32 {
    let Some(event) = event else {
        return 0;
    };
    let Some(adaptive) = event.pow.as_ref().filter(|pow| pow.enabled) else {
        return event
            .event_id
            .as_ref()
            .and_then(|event_id| event_id.min_leading_zero_bits)
            .unwrap_or(0);
    };

    let config = AdaptivePowConfig {
        enabled: adaptive.enabled,
        floor_bits: adaptive.floor_bits,
        ceiling_bits: adaptive.ceiling_bits,
        target_events_per_second: adaptive.target_events_per_second,
        period_ms: adaptive.period_ms,
    };

    let computed =
        adaptive_pow::compute_difficulty(&config, events_per_second).unwrap_or(adaptive.floor_bits);

    if distance.is_none() {
        return computed;
    }

    let thresholds: Option<Vec<WotPowThreshold>> =
        adaptive.wot_thresholds.as_ref().map(|thresholds| {
            thresholds
                .iter()
                .map(|threshold| WotPowThreshold {
                    max_distance: threshold.max_distance,
                    difficulty_factor: threshold.difficulty_factor,
                })
                .collect()
        });

    adaptive_pow::apply_wot_pow_policy(computed, distance, thresholds.as_deref())
}

/// `isAuthenticationRequired` (`:285-297`).
fn is_authentication_required(
    event: &Event,
    context: &HandlerContext,
    relay_public_key: &nostream_core::Pubkey,
) -> Option<String> {
    let required = context
        .settings
        .nip42
        .as_ref()
        .and_then(|nipp42| nipp42.auth_required)
        .unwrap_or(false);

    if !required {
        return None;
    }

    if event.pubkey == *relay_public_key {
        return None;
    }

    if !context.authenticated_pubkeys().contains(&event.pubkey) {
        return Some("auth-required: authentication is required to publish events".to_owned());
    }

    None
}

/// `isProtectedEventBlocked` (`:299-331`).
fn is_protected_event_blocked(event: &Event, context: &HandlerContext) -> Option<String> {
    if event.is_protected() && !context.authenticated_pubkeys().contains(&event.pubkey) {
        return Some("auth-required: this event may only be published by its author".to_owned());
    }

    if embeds_protected_event(event, 0) == Some(true) {
        return Some("blocked: reposts must not embed protected events".to_owned());
    }

    None
}

/// The capture's `checkEmbedded`: a kind-6/16 repost whose content parses as an event that
/// verifies and carries the NIP-70 tag, at any depth up to ten.
fn embeds_protected_event(event: &Event, depth: u32) -> Option<bool> {
    if depth > 10 {
        return Some(false);
    }

    if !REPOST_KINDS.contains(&event.kind) || event.content.is_empty() {
        return Some(false);
    }

    let value: serde_json::Value = match serde_json::from_str(&event.content) {
        Ok(value) => value,
        Err(_) => return Some(false),
    };

    let embedded = match nostream_core::messages::validate_event_value(&value) {
        Ok(embedded) => embedded,
        Err(_) => return Some(false),
    };

    if crypto::compute_event_id(&embedded).ok() != Some(embedded.id)
        || crypto::verify_event_signature(&embedded).is_err()
    {
        return Some(false);
    }

    if embedded.is_protected() {
        return Some(true);
    }

    embeds_protected_event(&embedded, depth + 1)
}

/// `isBlockedByRequestToVanish` (`:360-374`).
async fn is_blocked_by_request_to_vanish(
    event: &Event,
    context: &HandlerContext,
    relay_public_key: &nostream_core::Pubkey,
) -> Option<Gate> {
    if event.kind == Kind::REQUEST_TO_VANISH {
        return None;
    }

    if event.pubkey == *relay_public_key {
        return None;
    }

    match context.stores.users.is_vanished(&event.pubkey).await {
        Ok(true) => Some(Gate::Refused(
            "blocked: request to vanish active for pubkey",
        )),
        Ok(false) => None,
        Err(error) => {
            tracing::error!(error = %error, "admission read failed");
            Some(Gate::Unavailable)
        }
    }
}

/// `isUserAdmitted` (`:445-522`).
async fn is_user_admitted(
    event: &Event,
    context: &HandlerContext,
    relay_public_key: &nostream_core::Pubkey,
) -> Option<Gate> {
    let settings: &Settings = context.settings.as_ref();
    let payments_enabled = settings
        .payments
        .as_ref()
        .is_some_and(|payments| payments.enabled);
    let nip43_enabled = settings.nip43.as_ref().is_some_and(|nip43| nip43.enabled);

    if !payments_enabled && !nip43_enabled {
        return None;
    }

    if event.pubkey == *relay_public_key {
        return None;
    }

    // Join, leave and invite requests are the admission flow itself, and the invite request
    // must reach its strategy to answer "use a REQ instead".
    if NIP43_REQUEST_KINDS.contains(&event.kind) {
        return None;
    }

    let fee_schedules = payments_enabled
        .then(|| {
            settings
                .payments
                .as_ref()
                .map(|payments| &payments.fee_schedules)
        })
        .flatten()
        .map(|schedules| {
            schedules
                .admission
                .iter()
                .filter(|schedule| {
                    schedule.enabled
                        && !schedule
                            .whitelists
                            .as_ref()
                            .and_then(|whitelists| whitelists.pubkeys.as_ref())
                            .is_some_and(|pubkeys| {
                                pubkeys
                                    .iter()
                                    .any(|pubkey| pubkey.0 == event.pubkey.to_string())
                            })
                        && !schedule
                            .whitelists
                            .as_ref()
                            .and_then(|whitelists| whitelists.event_kinds.as_ref())
                            .is_some_and(|kinds| {
                                kinds
                                    .iter()
                                    .any(|selector| kind_selector_matches(*selector, event.kind))
                            })
                })
                .count()
        });

    let admission_fee_required = fee_schedules.is_some_and(|count| count > 0);

    if !admission_fee_required && !nip43_enabled {
        return None;
    }

    let not_admitted_reason = if nip43_enabled {
        "restricted: pubkey not admitted; send a join request (kind 28934) with a valid invite code"
    } else {
        "blocked: pubkey not admitted"
    };

    let user = match context.stores.users.find_by_pubkey(&event.pubkey).await {
        Ok(user) => user,
        Err(error) => {
            tracing::error!(error = %error, "user read failed");
            return Some(Gate::Unavailable);
        }
    };

    let Some(user) = user.filter(|user| user.is_admitted) else {
        return Some(Gate::Refused(not_admitted_reason));
    };

    let min_balance = if payments_enabled {
        settings
            .limits
            .as_ref()
            .and_then(|limits| limits.event.as_ref())
            .and_then(|event| event.pubkey.as_ref())
            .map_or(0, |pubkey| pubkey.min_balance)
    } else {
        0
    };

    if min_balance > 0 && user.balance < min_balance {
        return Some(Gate::Refused("blocked: insufficient balance"));
    }

    None
}

/// `checkNip05Verification` (`:542-590`).
///
/// The background refresh `processNip05Metadata` fires for a kind-0 event is the NIP-05
/// verifier's (`nostream-services`); it has no wire effect, so it is not run here.
async fn check_nip05_verification(
    event: &Event,
    context: &HandlerContext,
    relay_public_key: &nostream_core::Pubkey,
) -> Option<Gate> {
    let settings = context.settings.nip05.as_ref()?;

    if settings.mode != nostream_config::settings::Nip05Mode::Enabled {
        return None;
    }

    if event.pubkey == *relay_public_key {
        return None;
    }

    if matches!(event.kind, Kind(28_934) | Kind(28_936) | SET_METADATA_KIND) {
        return None;
    }

    let verification = match context.stores.nip05.find_by_pubkey(&event.pubkey).await {
        Ok(verification) => verification,
        Err(error) => {
            tracing::error!(error = %error, "nip05 read failed");
            return Some(Gate::Unavailable);
        }
    };

    let Some(verification) = verification else {
        return Some(Gate::Refused("blocked: NIP-05 verification required"));
    };

    if !nip05::is_domain_allowed(
        &verification.domain,
        settings.domain_whitelist.as_deref(),
        settings.domain_blacklist.as_deref(),
    ) {
        return Some(Gate::Refused("blocked: NIP-05 domain not allowed"));
    }

    let Some(last_verified_at) = verification.last_verified_at else {
        return Some(Gate::Refused("blocked: NIP-05 verification required"));
    };

    let expiration = settings
        .verify_expiration
        .map_or(nip05::DEFAULT_NIP05_VERIFY_EXPIRATION_MS, |value| {
            i64::try_from(value).unwrap_or(i64::MAX)
        });

    let elapsed = context
        .now_ms()
        .saturating_sub(u64::try_from(last_verified_at.timestamp_millis()).unwrap_or_default());

    if elapsed > u64::try_from(expiration).unwrap_or(u64::MAX) {
        return Some(Gate::Refused("blocked: NIP-05 verification expired"));
    }

    None
}

/// `ALL_RELAYS`, re-exported for the tests that build kind-62 events.
pub const ALL_RELAYS_TAG: &str = ALL_RELAYS;

/// `EventKinds.REACTION`, re-exported for the tests.
pub const REACTION: Kind = REACTION_KIND;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use nostream_config::settings::{AdaptivePowSettings, EventLimits, WotPowThreshold};

    use super::*;

    #[test]
    fn required_difficulty_skips_thresholds_when_distance_is_none() {
        let limits = EventLimits {
            pow: Some(AdaptivePowSettings {
                enabled: true,
                floor_bits: 16,
                ceiling_bits: 32,
                target_events_per_second: 50.0,
                period_ms: 60_000,
                wot_thresholds: Some(vec![
                    WotPowThreshold {
                        max_distance: 1,
                        difficulty_factor: 0.0,
                    },
                    WotPowThreshold {
                        max_distance: 2,
                        difficulty_factor: 0.5,
                    },
                ]),
            }),
            ..Default::default()
        };

        // When distance is None, the computed difficulty is returned without WoT discount.
        assert_eq!(required_difficulty(Some(&limits), 0.0, None), 16);

        // When distance is provided, eligible thresholds are applied.
        assert_eq!(required_difficulty(Some(&limits), 0.0, Some(1)), 0);
        assert_eq!(required_difficulty(Some(&limits), 0.0, Some(2)), 8);
        assert_eq!(required_difficulty(Some(&limits), 0.0, Some(3)), 16);
    }

    #[test]
    fn required_difficulty_handles_empty_or_absent_thresholds() {
        let no_thresholds = EventLimits {
            pow: Some(AdaptivePowSettings {
                enabled: true,
                floor_bits: 20,
                ceiling_bits: 32,
                target_events_per_second: 50.0,
                period_ms: 60_000,
                wot_thresholds: None,
            }),
            ..Default::default()
        };
        assert_eq!(required_difficulty(Some(&no_thresholds), 0.0, None), 20);
        assert_eq!(required_difficulty(Some(&no_thresholds), 0.0, Some(1)), 20);

        let empty_thresholds = EventLimits {
            pow: Some(AdaptivePowSettings {
                enabled: true,
                floor_bits: 20,
                ceiling_bits: 32,
                target_events_per_second: 50.0,
                period_ms: 60_000,
                wot_thresholds: Some(Vec::new()),
            }),
            ..Default::default()
        };
        assert_eq!(required_difficulty(Some(&empty_thresholds), 0.0, None), 20);
        assert_eq!(
            required_difficulty(Some(&empty_thresholds), 0.0, Some(1)),
            20
        );
    }

    #[test]
    fn required_difficulty_scales_with_rate_above_target() {
        let limits = EventLimits {
            pow: Some(AdaptivePowSettings {
                enabled: true,
                floor_bits: 16,
                ceiling_bits: 32,
                target_events_per_second: 50.0,
                period_ms: 60_000,
                wot_thresholds: None,
            }),
            ..Default::default()
        };

        // At rate <= target (50.0), required difficulty is the floor (16).
        assert_eq!(required_difficulty(Some(&limits), 0.0, None), 16);
        assert_eq!(required_difficulty(Some(&limits), 50.0, None), 16);

        // At rate > target, difficulty scales up to ceiling (32).
        assert_eq!(required_difficulty(Some(&limits), 100.0, None), 32);
        assert_eq!(required_difficulty(Some(&limits), 187.8, None), 32);
    }
}
