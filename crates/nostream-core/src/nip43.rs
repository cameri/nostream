//! NIP-43: relay membership and invite codes. Mirrors `src/utils/nip43.ts` and
//! `src/utils/nip43-invites.ts`.
//!
//! The pure half is implemented: the invite code's entropy, the limits the settings
//! resolve, the relay-signed kind-28935 event that answers a REQ, and the relay-signed
//! kind-13534 membership list. Persisting the code is the REQ handler's call into
//! `InviteCodeRepository`; [`InviteCode`] is the row shape.

use crate::error::{CoreError, MessageError};
use crate::event::{Event, Kind, Pubkey};

/// An invite code with its mint parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteCode {
    pub code: String,
    pub max_uses: u32,
    pub expires_at: Option<i64>,
    pub claimed_by: Vec<Pubkey>,
}

/// The default number of uses one minted code carries (`DEFAULT_INVITE_MAX_USES`,
/// `src/utils/nip43-invites.ts:10`).
pub const DEFAULT_INVITE_MAX_USES: u32 = 1;

/// The default lifetime of one minted code (`DEFAULT_INVITE_CODE_EXPIRY_SECONDS`,
/// `src/utils/nip43-invites.ts:11`).
pub const DEFAULT_INVITE_CODE_EXPIRY_SECONDS: u64 = 600;

/// The most members one published kind-13534 membership list carries
/// (`MAX_MEMBERSHIP_LIST_ENTRIES`, `src/utils/nip43-membership.ts:17`).
pub const MAX_MEMBERSHIP_LIST_ENTRIES: usize = 10_000;

/// The limits one minted code carries (`resolveInviteCodeLimits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InviteCodeLimits {
    pub remaining_uses: u32,
    /// Unix seconds, `None` when the code never expires.
    pub expires_at: Option<i64>,
}

/// Resolves the limits from `nip43.defaultMaxUses` and `nip43.inviteCodeExpirySeconds`
/// (`resolveInviteCodeLimits`, `src/utils/nip43-invites.ts:47-66`). A non-positive or
/// non-finite expiry means no expiry.
pub fn resolve_invite_limits(
    default_max_uses: Option<u32>,
    expiry_seconds: Option<u64>,
    now_secs: i64,
) -> Result<InviteCodeLimits, CoreError> {
    let remaining_uses = default_max_uses.unwrap_or(DEFAULT_INVITE_MAX_USES);

    if remaining_uses < 1 {
        return Err(CoreError::InvalidMessage(
            MessageError::InviteRemainingUsesNotPositive,
        ));
    }

    let expiry_seconds = expiry_seconds.unwrap_or(DEFAULT_INVITE_CODE_EXPIRY_SECONDS);
    let expires_at = (expiry_seconds > 0)
        .then(|| i64::try_from(expiry_seconds).unwrap_or(i64::MAX))
        .map(|seconds| now_secs.saturating_add(seconds));

    Ok(InviteCodeLimits {
        remaining_uses,
        expires_at,
    })
}

/// A fresh invite code: 16 random bytes, hex (`generateInviteCode`,
/// `src/utils/nip43-invites.ts:14`).
pub fn generate_invite_code() -> Result<String, CoreError> {
    invite_code_from(&crate::random::SystemRandom)
}

/// The same code over an injected source, for the differential fixture.
pub fn invite_code_from(random: &dyn crate::random::RandomSource) -> Result<String, CoreError> {
    Ok(hex::encode(random.bytes(16)?))
}

/// Builds the relay-signed kind-28935 event that answers an invite request
/// (`buildInviteCodeEvent`, `src/utils/nip43-invites.ts:96-121`).
///
/// The `claim` tag is a bearer secret: the caller sends this event only to the socket that
/// asked for it, and never persists or broadcasts it.
pub fn build_invite_code_event(
    secret_key: &[u8; 32],
    code: &str,
    limits: &InviteCodeLimits,
    created_at: i64,
) -> Result<Event, CoreError> {
    let mut tags = vec![
        vec!["claim".to_owned(), code.to_owned()],
        vec!["-".to_owned()],
    ];

    if let Some(expires_at) = limits.expires_at {
        tags.push(vec!["expiration".to_owned(), expires_at.to_string()]);
    }

    let mut event = Event {
        id: crate::event::EventId::from_byte_array([0; 32]),
        pubkey: crate::event::Pubkey::from_byte_array([0; 32]),
        created_at,
        kind: Kind(28_935),
        tags,
        content: String::new(),
        sig: crate::event::Signature::from_byte_array([0; 64]),
    };

    crate::crypto::sign_event(secret_key, &mut event)?;

    Ok(event)
}

/// Builds the relay-signed kind-13534 membership list (`buildMembershipListEvent`,
/// `src/utils/nip43-membership.ts:23-44`).
///
/// The NIP-70 `-` tag comes first, then one `member` tag per pubkey in the order given: the
/// query's ascending order, never sorted here. A list with no members is exactly `[["-"]]`.
pub fn build_membership_list_event(
    secret_key: &[u8; 32],
    members: &[Pubkey],
    created_at: i64,
) -> Result<Event, CoreError> {
    let mut tags = vec![vec!["-".to_owned()]];
    tags.extend(
        members
            .iter()
            .map(|member| vec!["member".to_owned(), member.to_string()]),
    );

    let mut event = Event {
        id: crate::event::EventId::from_byte_array([0; 32]),
        pubkey: crate::event::Pubkey::from_byte_array([0; 32]),
        created_at,
        kind: Kind(13_534),
        tags,
        content: String::new(),
        sig: crate::event::Signature::from_byte_array([0; 64]),
    };

    crate::crypto::sign_event(secret_key, &mut event)?;

    Ok(event)
}

/// Whether `stored_tags` is exactly the tag list [`build_membership_list_event`] writes for
/// `members`: the NIP-70 `-` tag first, then one `member` tag per pubkey in the order given.
///
/// Exact sequence, not set equality: a different order, a duplicate, an extra tag, an arity
/// other than 1 or 2, a missing protected tag or a value [`Pubkey`] refuses is not a match.
/// A matching comparison allocates nothing, comparing values as borrowed slices and parsing
/// them into the 32-byte array; a refused value's error is built by the parser and dropped.
pub fn membership_list_tags_match(stored_tags: &[Vec<String>], members: &[Pubkey]) -> bool {
    let Some((protected, rest)) = stored_tags.split_first() else {
        return false;
    };

    if protected.len() != 1 || protected[0] != "-" {
        return false;
    }

    if rest.len() != members.len() {
        return false;
    }

    members.iter().zip(rest).all(|(member, tag)| {
        tag.len() == 2
            && tag[0] == "member"
            && tag[1]
                .parse::<Pubkey>()
                .is_ok_and(|parsed| parsed == *member)
    })
}

/// Whether a kind is the membership join request (`src/utils/nip43.ts`).
pub fn is_join_request(kind: Kind) -> bool {
    kind == Kind(28_934)
}

/// `getClaimTag` (`src/utils/nip43.ts:19-22`): the value of the first `claim` tag that carries
/// one.
pub fn get_claim_tag(event: &Event) -> Option<&str> {
    event
        .tags
        .iter()
        .find(|tag| tag.len() >= 2 && tag[0] == "claim")
        .map(|tag| tag[1].as_str())
}

/// How far a join or leave request's `created_at` may sit from the relay's clock
/// (`MAX_TIMESTAMP_DELTA_SECONDS`, `src/utils/nip43.ts:26`). Same tolerance as NIP-42.
pub const MAX_TIMESTAMP_DELTA_SECONDS: i64 = 600;

/// `isNip43RequestTimestampValid` (`src/utils/nip43.ts:28-29`), with the reference time taken
/// from the caller so the relay's clock decides it rather than `Date.now()`.
pub fn is_request_timestamp_valid(created_at: i64, now_secs: i64) -> bool {
    now_secs.saturating_sub(created_at).saturating_abs() <= MAX_TIMESTAMP_DELTA_SECONDS
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn event_with(tags: Vec<Vec<&str>>) -> Event {
        Event {
            id: crate::event::EventId::from_byte_array([1; 32]),
            pubkey: crate::event::Pubkey::from_byte_array([2; 32]),
            created_at: 1_700_000_000,
            kind: Kind(28_934),
            tags: tags
                .into_iter()
                .map(|tag| tag.into_iter().map(str::to_owned).collect())
                .collect(),
            content: String::new(),
            sig: crate::event::Signature::from_byte_array([0; 64]),
        }
    }

    #[test]
    fn invite_limits_refuse_zero_remaining_uses() {
        let error = resolve_invite_limits(Some(0), None, 1_700_000_000).unwrap_err();

        assert!(matches!(
            error,
            CoreError::InvalidMessage(MessageError::InviteRemainingUsesNotPositive)
        ));
        assert_eq!(
            error.to_string(),
            "invalid message: remainingUses must be a positive integer"
        );
    }

    #[test]
    fn the_claim_tag_is_the_first_one_with_a_value() {
        let event = event_with(vec![vec!["claim"], vec!["-,", "x"], vec!["claim", "code"]]);

        assert_eq!(get_claim_tag(&event), Some("code"));
    }

    #[test]
    fn an_event_without_a_claim_tag_has_none() {
        assert_eq!(get_claim_tag(&event_with(vec![vec!["p", "pubkey"]])), None);
    }

    #[test]
    fn the_timestamp_window_is_six_hundred_seconds_either_way() {
        let now = 1_700_000_000;

        assert!(is_request_timestamp_valid(now, now));
        assert!(is_request_timestamp_valid(now - 600, now));
        assert!(is_request_timestamp_valid(now + 600, now));
        assert!(!is_request_timestamp_valid(now - 601, now));
        assert!(!is_request_timestamp_valid(now + 3600, now));
    }

    fn member(byte: u8) -> Pubkey {
        Pubkey::from_byte_array([byte; 32])
    }

    #[test]
    fn membership_list_event_has_the_captures_kind_tags_and_signature() {
        let secret = [1u8; 32];
        let first = member(0xaa);
        let second = member(0xbb);

        let event = build_membership_list_event(&secret, &[first, second], 1_700_000_000).unwrap();

        assert_eq!(event.kind, Kind(13_534));
        assert_eq!(event.pubkey, crate::crypto::public_key(&secret).unwrap());
        assert_eq!(event.created_at, 1_700_000_000);
        assert_eq!(event.content, "");
        assert_eq!(
            event.tags,
            vec![
                vec!["-".to_owned()],
                vec!["member".to_owned(), first.to_string()],
                vec!["member".to_owned(), second.to_string()],
            ]
        );
        assert!(event.is_protected());
        crate::crypto::verify_event_signature(&event).expect("the relay-signed event verifies");
    }

    #[test]
    fn an_empty_membership_list_has_only_the_protected_tag() {
        let event = build_membership_list_event(&[1u8; 32], &[], 1_700_000_000).unwrap();

        assert_eq!(event.tags, vec![vec!["-".to_owned()]]);
        assert!(event.is_protected());
    }

    #[test]
    fn the_membership_list_builder_keeps_the_member_order_it_is_given() {
        let first = member(0xaa);
        let second = member(0xbb);

        let event =
            build_membership_list_event(&[1u8; 32], &[second, first], 1_700_000_000).unwrap();

        assert_eq!(event.tags[1][1], second.to_string());
        assert_eq!(event.tags[2][1], first.to_string());
    }

    #[test]
    fn the_membership_tags_match_the_builders_output() {
        let first = member(0xaa);
        let second = member(0xbb);

        let event =
            build_membership_list_event(&[1u8; 32], &[first, second], 1_700_000_000).unwrap();
        assert!(membership_list_tags_match(&event.tags, &[first, second]));

        let empty = build_membership_list_event(&[1u8; 32], &[], 1_700_000_000).unwrap();
        assert!(membership_list_tags_match(&empty.tags, &[]));
    }

    #[test]
    fn a_list_that_is_not_the_builders_output_is_not_a_match() {
        let first = member(0xaa);
        let second = member(0xbb);
        let member_tag = |pubkey: Pubkey| vec!["member".to_owned(), pubkey.to_string()];
        let protected = vec!["-".to_owned()];
        let canonical = vec![protected.clone(), member_tag(first), member_tag(second)];

        assert!(!membership_list_tags_match(
            &canonical,
            &[first, member(0xcc)]
        ));
        assert!(!membership_list_tags_match(
            &[protected.clone(), member_tag(second), member_tag(first)],
            &[first, second]
        ));
        assert!(!membership_list_tags_match(
            &[protected.clone(), member_tag(first), member_tag(first)],
            &[first]
        ));

        let mut extra = canonical.clone();
        extra.push(member_tag(first));
        assert!(!membership_list_tags_match(&extra, &[first, second]));

        assert!(!membership_list_tags_match(
            &[
                protected.clone(),
                vec!["member".to_owned(), first.to_string(), "extra".to_owned()],
                member_tag(second),
            ],
            &[first, second]
        ));
        assert!(!membership_list_tags_match(
            &canonical[1..],
            &[first, second]
        ));
        assert!(!membership_list_tags_match(&[], &[]));
        assert!(!membership_list_tags_match(&[vec!["x".to_owned()]], &[]));
        assert!(!membership_list_tags_match(
            &[vec!["-".to_owned(), "extra".to_owned()]],
            &[]
        ));
        assert!(!membership_list_tags_match(
            &[protected.clone(), vec!["p".to_owned(), first.to_string()]],
            &[first]
        ));
        assert!(!membership_list_tags_match(
            &[
                protected.clone(),
                vec!["member".to_owned(), first.to_string().to_uppercase()],
                member_tag(second),
            ],
            &[first, second]
        ));
        assert!(!membership_list_tags_match(&[protected], &[first]));
    }
}
