//! NIP-42: authentication of clients to relays. Mirrors `src/utils/nip42.ts` and
//! `src/utils/nip42-session.ts`.
//!
//! [`authenticate`] is the pure check of one kind-22242 event against the connection's
//! challenge and the relay's URL; [`Nip42Session`] is the per-connection state — one
//! challenge, the accepted pubkeys with their authentication instant, the accepted AUTH
//! event ids, and the optional TTL. The read-authorisation guards are here too, because
//! `src/utils/nip42.ts` owns them and `nostream-relay` only wires them.

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashSet};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::error::CoreError;
use crate::event::{Event, EventId, Kind, KindSelector, Pubkey};
use crate::filter::Filter;

/// The kinds a client may only read as their author or a p-tagged recipient
/// (`DEFAULT_RESTRICTED_READ_KINDS`, `src/utils/nip42.ts:10-13`): kind 4 and kind 1059.
pub const DEFAULT_RESTRICTED_READ_KINDS: [Kind; 2] = [Kind(4), Kind(1059)];

/// `AUTH_EVENT_KIND` (`src/handlers/auth-message-handler.ts:19`).
pub const AUTH_EVENT_KIND: Kind = Kind(22_242);

/// `MAX_TIMESTAMP_DELTA_SECONDS` (`src/handlers/auth-message-handler.ts:20`).
pub const MAX_TIMESTAMP_DELTA_SECONDS: i64 = 600;

/// Why an AUTH event failed. Each variant carries the capture's reason text, without the
/// `invalid: ` prefix the handler adds (`src/handlers/auth-message-handler.ts:27-62`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFailure {
    /// `invalid: auth event must be kind 22242`
    WrongKind,
    /// `invalid: event id does not match`
    IdMismatch,
    /// `invalid: event signature verification failed`
    SignatureInvalid,
    /// `invalid: created_at is too far from the current time`
    TimestampTooFar,
    /// `invalid: challenge does not match`
    ChallengeMismatch,
    /// `invalid: relay url does not match`
    RelayMismatch,
}

impl AuthFailure {
    /// The capture's reason text, after `invalid: `.
    pub fn message(self) -> &'static str {
        match self {
            Self::WrongKind => "auth event must be kind 22242",
            Self::IdMismatch => "event id does not match",
            Self::SignatureInvalid => "event signature verification failed",
            Self::TimestampTooFar => "created_at is too far from the current time",
            Self::ChallengeMismatch => "challenge does not match",
            Self::RelayMismatch => "relay url does not match",
        }
    }
}

/// Checks that a kind-22242 event answers this challenge and is signed by its author.
///
/// The checks run in `AuthMessageHandler.handleMessage`'s order (`:25-62`): kind, id,
/// signature, the ±600 s window, the `challenge` tag, the `relay` tag's hostname. `now` is
/// supplied by the caller because no module reads the system clock
/// ([`crate::messages`] is pure; the relay owns the clock).
pub fn authenticate(
    event: &Event,
    challenge: &str,
    relay_url: &str,
    now: i64,
) -> Result<Pubkey, AuthFailure> {
    if event.kind != AUTH_EVENT_KIND {
        return Err(AuthFailure::WrongKind);
    }

    let id = crate::crypto::compute_event_id(event).map_err(|_| AuthFailure::IdMismatch)?;

    if id != event.id {
        return Err(AuthFailure::IdMismatch);
    }

    crate::crypto::verify_event_signature(event).map_err(|_| AuthFailure::SignatureInvalid)?;

    if (now - event.created_at).abs() > MAX_TIMESTAMP_DELTA_SECONDS {
        return Err(AuthFailure::TimestampTooFar);
    }

    let challenge_tag = event
        .tags
        .iter()
        .find(|tag| tag.len() >= 2 && tag[0] == "challenge");

    if !challenge_tag.is_some_and(|tag| tag[1] == challenge) {
        return Err(AuthFailure::ChallengeMismatch);
    }

    let relay_tag = event
        .tags
        .iter()
        .find(|tag| tag.len() >= 2 && tag[0] == "relay");

    if !relay_tag.is_some_and(|tag| is_relay_url_match(&tag[1], relay_url)) {
        return Err(AuthFailure::RelayMismatch);
    }

    Ok(event.pubkey)
}

/// NIP-42 says domain-match is sufficient (`isRelayUrlMatch`,
/// `src/handlers/auth-message-handler.ts:81-89`): the hostnames, lowercased, must be equal
/// and both URLs must parse.
pub fn is_relay_url_match(client_relay: &str, server_relay: &str) -> bool {
    let hostname = |value: &str| {
        url::Url::parse(value)
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
    };

    match (hostname(client_relay), hostname(server_relay)) {
        (Some(client), Some(server)) => client == server,
        _ => false,
    }
}

/// Generates a fresh challenge for a connection: 32 OS-random bytes, base64url without
/// padding (`Nip42SessionManager.createChallenge`, `src/utils/nip42-session.ts:29-31`).
pub fn generate_challenge() -> Result<String, CoreError> {
    challenge_from(&crate::random::SystemRandom)
}

/// The same challenge over an injected source, which is how a recorded fixture replays a
/// session byte-for-byte.
pub fn challenge_from(random: &dyn crate::random::RandomSource) -> Result<String, CoreError> {
    Ok(URL_SAFE_NO_PAD.encode(random.bytes(32)?))
}

/// The per-connection NIP-42 state (`Nip42SessionManager`, `src/utils/nip42-session.ts`).
///
/// One challenge per socket, never rotated by AUTH; accepted AUTH event ids are remembered so
/// a replay cannot refresh the session; a pubkey's session expires when
/// `now - authenticatedAt >= ttl`, and `ttl` of zero or less never expires.
#[derive(Debug, Clone)]
pub struct Nip42Session {
    challenge: String,
    ttl_seconds: i64,
    sessions: BTreeMap<Pubkey, i64>,
    accepted_auth_event_ids: HashSet<EventId>,
}

impl Nip42Session {
    /// Mints the connection's challenge. `ttl_seconds` is `nip42.sessionExpirySeconds`,
    /// where `0` means no expiry.
    pub fn new(ttl_seconds: i64) -> Result<Self, CoreError> {
        Self::from_random(ttl_seconds, &crate::random::SystemRandom)
    }

    /// The session for a challenge drawn from `random`.
    pub fn from_random(
        ttl_seconds: i64,
        random: &dyn crate::random::RandomSource,
    ) -> Result<Self, CoreError> {
        Ok(Self {
            challenge: challenge_from(random)?,
            ttl_seconds,
            sessions: BTreeMap::new(),
            accepted_auth_event_ids: HashSet::new(),
        })
    }

    /// The state for a challenge the caller already has. The differential fixture replays a
    /// recorded session, so its challenge must be the recording's, not fresh entropy.
    pub fn with_challenge(challenge: impl Into<String>, ttl_seconds: i64) -> Self {
        Self {
            challenge: challenge.into(),
            ttl_seconds,
            sessions: BTreeMap::new(),
            accepted_auth_event_ids: HashSet::new(),
        }
    }

    /// The connection's challenge, for the `["AUTH", …]` frame and the AUTH handler.
    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    /// Records a successful AUTH. Returns `false` when this AUTH event id was already
    /// accepted on this socket (a replay).
    pub fn authenticate(&mut self, pubkey: Pubkey, auth_event_id: EventId, now: i64) -> bool {
        if !self.accepted_auth_event_ids.insert(auth_event_id) {
            return false;
        }

        self.sessions.insert(pubkey, now);
        true
    }

    /// Clears the whole session (connection close).
    pub fn clear(&mut self) {
        self.sessions.clear();
        self.accepted_auth_event_ids.clear();
    }

    /// The live pubkeys, after pruning expired sessions.
    pub fn authenticated_pubkeys(&mut self, now: i64) -> HashSet<Pubkey> {
        self.prune_expired(now);
        self.sessions.keys().copied().collect()
    }

    /// The live pubkeys in stable (pubkey) order, after pruning expired sessions. The
    /// capture's `[...set]` yields insertion order; a whitelist pick needs *an* order, and
    /// this one cannot vary between runs.
    pub fn authenticated_pubkeys_in_order(&mut self, now: i64) -> Vec<Pubkey> {
        self.prune_expired(now);
        self.sessions.keys().copied().collect()
    }

    /// Whether one pubkey is authenticated, after pruning expired sessions.
    pub fn is_authenticated(&mut self, pubkey: &Pubkey, now: i64) -> bool {
        self.prune_expired(now);
        self.sessions.contains_key(pubkey)
    }

    /// The instant a pubkey authenticated at, after pruning expired sessions.
    pub fn authenticated_at(&mut self, pubkey: &Pubkey, now: i64) -> Option<i64> {
        self.prune_expired(now);
        self.sessions.get(pubkey).copied()
    }

    fn prune_expired(&mut self, now: i64) {
        if self.ttl_seconds <= 0 {
            return;
        }

        self.sessions
            .retain(|_, authenticated_at| now - *authenticated_at < self.ttl_seconds);
    }
}

/// `getRestrictedReadKinds`: the configured kinds when restricted reads are enabled, the
/// NIP-42 defaults otherwise, and none when the feature is off entirely.
pub fn restricted_read_kinds(enabled: bool, configured: &[KindSelector]) -> Vec<KindSelector> {
    if !enabled {
        return Vec::new();
    }

    if configured.is_empty() {
        DEFAULT_RESTRICTED_READ_KINDS
            .iter()
            .map(|kind| KindSelector::Single(*kind))
            .collect()
    } else {
        configured.to_vec()
    }
}

/// `isEventKindOrRangeMatch` for a restricted-read selector.
fn covers(selector: KindSelector, kind: Kind) -> bool {
    match selector {
        KindSelector::Single(candidate) => candidate == kind,
        KindSelector::Range([first, last]) => kind >= first && kind <= last,
    }
}

/// `isClientAuthorizedToReadMention` (`src/utils/nip42.ts:29-41`): the event's author or a
/// pubkey named by one of its `p` tags must be authenticated.
pub fn is_client_authorized_to_read_mention(
    event: &Event,
    authenticated: &HashSet<Pubkey>,
) -> bool {
    if authenticated.is_empty() {
        return false;
    }

    if authenticated.contains(&event.pubkey) {
        return true;
    }

    event.tags.iter().any(|tag| {
        tag.len() >= 2
            && tag[0] == "p"
            && tag[1]
                .parse::<Pubkey>()
                .is_ok_and(|pubkey| authenticated.contains(&pubkey))
    })
}

/// `createReadAuthorizationGuard` (`src/utils/nip42.ts:44-58`): unrestricted events pass;
/// a restricted event needs author or p-tag authorisation.
pub fn is_read_authorized(
    event: &Event,
    restricted_kinds: &[KindSelector],
    authenticated: &HashSet<Pubkey>,
) -> bool {
    is_read_authorized_with(event, restricted_kinds, || authenticated)
}

/// [`is_read_authorized`] with the authenticated set asked for only when it can matter: an
/// event whose kind no selector restricts passes without `authenticated` being called. With
/// restricted reads off the selector list is empty, so the set is never read at all.
pub fn is_read_authorized_with<S>(
    event: &Event,
    restricted_kinds: &[KindSelector],
    authenticated: impl FnOnce() -> S,
) -> bool
where
    S: Borrow<HashSet<Pubkey>>,
{
    if !restricted_kinds
        .iter()
        .any(|selector| covers(*selector, event.kind))
    {
        return true;
    }

    is_client_authorized_to_read_mention(event, authenticated().borrow())
}

/// `isSubscriptionAuthRequired` (`src/utils/nip42.ts:71-91`): a REQ whose every filter asks
/// only for restricted kinds can return nothing to an unauthenticated client, so it is
/// closed with `auth-required` instead of served empty.
pub fn is_subscription_auth_required(
    restricted_kinds: &[KindSelector],
    filters: &[Filter],
    authenticated: &HashSet<Pubkey>,
) -> bool {
    if restricted_kinds.is_empty() {
        return false;
    }

    let is_fully_restricted = |filter: &Filter| {
        filter.kinds.as_ref().is_some_and(|kinds| {
            !kinds.is_empty()
                && kinds.iter().all(|kind| {
                    restricted_kinds
                        .iter()
                        .any(|selector| covers(*selector, *kind))
                })
        })
    };

    if filters.is_empty() || !filters.iter().all(is_fully_restricted) {
        return false;
    }

    authenticated.is_empty()
}

/// `isCountAuthorized` (`src/utils/nip42.ts:94-115`): a COUNT for restricted kinds must be
/// scoped to the client's own `authors` or `#p` values.
pub fn is_count_authorized(
    restricted_kinds: &[KindSelector],
    filters: &[Filter],
    authenticated: &HashSet<Pubkey>,
) -> bool {
    if restricted_kinds.is_empty() {
        return true;
    }

    let restricted_filters: Vec<&Filter> = filters
        .iter()
        .filter(|filter| {
            filter.kinds.as_ref().is_some_and(|kinds| {
                kinds.iter().any(|kind| {
                    restricted_kinds
                        .iter()
                        .any(|selector| covers(*selector, *kind))
                })
            })
        })
        .collect();

    if restricted_filters.is_empty() {
        return true;
    }

    let is_scoped_to_client = |values: Option<&Vec<String>>| {
        values.is_some_and(|values| {
            !values.is_empty()
                && values.iter().all(|value| {
                    value
                        .parse::<Pubkey>()
                        .is_ok_and(|pubkey| authenticated.contains(&pubkey))
                })
        })
    };

    restricted_filters.iter().all(|filter| {
        is_scoped_to_client(filter.authors.as_ref()) || is_scoped_to_client(filter.tags.get("#p"))
    })
}

/// `isReconciliationAuthorized` (`src/utils/nip42.ts:101-119`): NIP-77 reconciliation
/// reveals the id of every event a filter matches — unlike REQ, it cannot hide restricted
/// events per event — so a filter that could match a restricted kind must be scoped to the
/// client's own pubkeys through `authors` or `#p`.
pub fn is_reconciliation_authorized(
    restricted_kinds: &[KindSelector],
    filter: &Filter,
    authenticated: &HashSet<Pubkey>,
) -> bool {
    if restricted_kinds.is_empty() {
        return true;
    }

    let may_match_restricted = filter.kinds.as_ref().is_none_or(|kinds| {
        kinds.iter().any(|kind| {
            restricted_kinds
                .iter()
                .any(|selector| covers(*selector, *kind))
        })
    });

    if !may_match_restricted {
        return true;
    }

    let is_scoped_to_client = |values: Option<&Vec<String>>| {
        values.is_some_and(|values| {
            !values.is_empty()
                && values.iter().all(|value| {
                    value
                        .parse::<Pubkey>()
                        .is_ok_and(|pubkey| authenticated.contains(&pubkey))
                })
        })
    };

    is_scoped_to_client(filter.authors.as_ref()) || is_scoped_to_client(filter.tags.get("#p"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::crypto::{compute_event_id, public_key, sign_event};
    use crate::event::{Signature, Tag};
    use crate::random::RecordedRandom;

    // Deterministic fixture keys, not production secrets.
    const SECRET: [u8; 32] = [0xaa; 32];
    const OTHER_SECRET: [u8; 32] = [0xbb; 32];
    const CHALLENGE: &str = "challenge-abc";
    const RELAY_URL: &str = "wss://relay.example.com";
    const NOW: i64 = 1_700_000_000;

    fn tags(tag_list: &[&[&str]]) -> Vec<Tag> {
        tag_list
            .iter()
            .map(|tag| tag.iter().map(|part| (*part).to_owned()).collect())
            .collect()
    }

    fn pubkey_of(secret: &[u8; 32]) -> Pubkey {
        public_key(secret).expect("the fixture key is a valid secret")
    }

    fn unsigned(tag_list: &[&[&str]]) -> Event {
        Event {
            id: EventId::from_byte_array([0; 32]),
            pubkey: pubkey_of(&SECRET),
            created_at: NOW,
            kind: AUTH_EVENT_KIND,
            tags: tags(tag_list),
            content: String::new(),
            sig: Signature::from_byte_array([0; 64]),
        }
    }

    fn signed(mut event: Event) -> Event {
        sign_event(&SECRET, &mut event).expect("the fixture key signs");
        event
    }

    /// A signed AUTH event answering [`CHALLENGE`] for [`RELAY_URL`] at [`NOW`].
    fn valid() -> Event {
        signed(unsigned(&[
            &["relay", RELAY_URL],
            &["challenge", CHALLENGE],
        ]))
    }

    fn check(event: &Event) -> Result<Pubkey, AuthFailure> {
        authenticate(event, CHALLENGE, RELAY_URL, NOW)
    }

    fn set(pubkeys: &[Pubkey]) -> HashSet<Pubkey> {
        pubkeys.iter().copied().collect()
    }

    fn restricted() -> Vec<KindSelector> {
        restricted_read_kinds(true, &[])
    }

    fn filter_for(kinds: &[u64]) -> Filter {
        Filter {
            kinds: Some(kinds.iter().copied().map(Kind).collect()),
            ..Filter::default()
        }
    }

    fn event_of_kind(kind: u64, author: Pubkey, tag_list: &[&[&str]]) -> Event {
        Event {
            kind: Kind(kind),
            pubkey: author,
            ..unsigned(tag_list)
        }
    }

    #[test]
    fn a_valid_auth_event_returns_its_author() {
        assert_eq!(check(&valid()), Ok(pubkey_of(&SECRET)));
    }

    #[test]
    fn a_signed_event_of_another_kind_is_refused_first() {
        let mut event = signed(Event {
            kind: Kind(1),
            ..unsigned(&[&["relay", RELAY_URL], &["challenge", CHALLENGE]])
        });
        event.content = "edited".to_owned();

        assert_eq!(check(&event), Err(AuthFailure::WrongKind));
    }

    #[test]
    fn a_change_after_signing_is_an_id_mismatch() {
        let mut event = valid();
        event.content = "edited".to_owned();

        assert_eq!(check(&event), Err(AuthFailure::IdMismatch));
    }

    #[test]
    fn a_signature_over_one_challenge_does_not_verify_under_another() {
        // Signed for "other", then re-tagged with the right challenge and a recomputed id:
        // the id matches, so only the signature can refuse it.
        let mut event = signed(unsigned(&[&["relay", RELAY_URL], &["challenge", "other"]]));
        event.tags = tags(&[&["relay", RELAY_URL], &["challenge", CHALLENGE]]);
        event.id = compute_event_id(&event).expect("the event hashes");

        assert_eq!(check(&event), Err(AuthFailure::SignatureInvalid));
    }

    #[test]
    fn another_key_s_signature_is_refused() {
        let mut event = valid();
        let mut forged = event.clone();
        sign_event(&OTHER_SECRET, &mut forged).expect("the other key signs");
        event.sig = forged.sig;

        assert_eq!(check(&event), Err(AuthFailure::SignatureInvalid));
    }

    #[test]
    fn the_window_is_600_seconds_inclusive_on_both_sides() {
        let at = |created_at: i64| {
            signed(Event {
                created_at,
                ..unsigned(&[&["relay", RELAY_URL], &["challenge", CHALLENGE]])
            })
        };

        assert!(check(&at(NOW - 600)).is_ok());
        assert!(check(&at(NOW + 600)).is_ok());
        assert_eq!(check(&at(NOW - 601)), Err(AuthFailure::TimestampTooFar));
        assert_eq!(check(&at(NOW + 601)), Err(AuthFailure::TimestampTooFar));
    }

    #[test]
    fn a_stale_event_is_refused_before_its_tags_are_read() {
        let event = signed(Event {
            created_at: NOW - 601,
            ..unsigned(&[])
        });

        assert_eq!(check(&event), Err(AuthFailure::TimestampTooFar));
    }

    #[test]
    fn a_missing_or_wrong_challenge_is_refused() {
        let missing = signed(unsigned(&[&["relay", RELAY_URL]]));
        let wrong = signed(unsigned(&[&["relay", RELAY_URL], &["challenge", "other"]]));
        let bare = signed(unsigned(&[&["relay", RELAY_URL], &["challenge"]]));

        assert_eq!(check(&missing), Err(AuthFailure::ChallengeMismatch));
        assert_eq!(check(&wrong), Err(AuthFailure::ChallengeMismatch));
        assert_eq!(check(&bare), Err(AuthFailure::ChallengeMismatch));
    }

    #[test]
    fn only_the_first_challenge_tag_counts() {
        let event = signed(unsigned(&[
            &["relay", RELAY_URL],
            &["challenge", "other"],
            &["challenge", CHALLENGE],
        ]));

        assert_eq!(check(&event), Err(AuthFailure::ChallengeMismatch));
    }

    #[test]
    fn the_challenge_is_checked_before_the_relay() {
        let event = signed(unsigned(&[
            &["relay", "wss://elsewhere.example.com"],
            &["challenge", "other"],
        ]));

        assert_eq!(check(&event), Err(AuthFailure::ChallengeMismatch));
    }

    #[test]
    fn a_missing_or_foreign_relay_is_refused() {
        let missing = signed(unsigned(&[&["challenge", CHALLENGE]]));
        let foreign = signed(unsigned(&[
            &["relay", "wss://elsewhere.example.com"],
            &["challenge", CHALLENGE],
        ]));

        assert_eq!(check(&missing), Err(AuthFailure::RelayMismatch));
        assert_eq!(check(&foreign), Err(AuthFailure::RelayMismatch));
    }

    #[test]
    fn the_relay_matches_on_the_hostname_alone() {
        assert!(is_relay_url_match(
            "ws://RELAY.example.com:8008/path?x=1",
            RELAY_URL
        ));
        assert!(!is_relay_url_match("wss://relay.example.org", RELAY_URL));
        assert!(!is_relay_url_match("relay.example.com", RELAY_URL));
        assert!(!is_relay_url_match(RELAY_URL, "not a url"));
        // A special scheme's host is lowercased by the parser; any other's is not.
        assert!(is_relay_url_match(
            "nostr://RELAY.example.com",
            "nostr://relay.example.com"
        ));
    }

    #[test]
    fn each_failure_carries_the_capture_s_reason() {
        let reasons = [
            (AuthFailure::WrongKind, "auth event must be kind 22242"),
            (AuthFailure::IdMismatch, "event id does not match"),
            (
                AuthFailure::SignatureInvalid,
                "event signature verification failed",
            ),
            (
                AuthFailure::TimestampTooFar,
                "created_at is too far from the current time",
            ),
            (AuthFailure::ChallengeMismatch, "challenge does not match"),
            (AuthFailure::RelayMismatch, "relay url does not match"),
        ];

        for (failure, reason) in reasons {
            assert_eq!(failure.message(), reason);
        }
    }

    #[test]
    fn a_challenge_is_32_bytes_of_unpadded_base64url() {
        let random = RecordedRandom::new(vec![vec![0xff; 32]]);
        let challenge = challenge_from(&random).expect("one draw is recorded");

        // 0xff bytes are `/` and `=`-padded in standard base64.
        assert_eq!(challenge, format!("{}8", "_".repeat(42)));
        assert!(challenge_from(&RecordedRandom::new(vec![vec![0; 16]])).is_err());
    }

    #[test]
    fn fresh_challenges_differ() {
        let first = generate_challenge().expect("the system source draws");
        let second = generate_challenge().expect("the system source draws");

        assert_eq!(first.len(), 43);
        assert_ne!(first, second);
    }

    #[test]
    fn a_session_keeps_the_challenge_it_was_given() {
        let session = Nip42Session::with_challenge(CHALLENGE, 0);
        let drawn =
            Nip42Session::from_random(0, &RecordedRandom::new(vec![vec![0xff; 32]])).unwrap();

        assert_eq!(session.challenge(), CHALLENGE);
        assert_eq!(drawn.challenge(), format!("{}8", "_".repeat(42)));
    }

    #[test]
    fn a_replayed_auth_event_is_refused_and_does_not_refresh_the_session() {
        let mut session = Nip42Session::with_challenge(CHALLENGE, 60);
        let pubkey = Pubkey::from_byte_array([1; 32]);
        let id = EventId::from_byte_array([9; 32]);

        assert!(session.authenticate(pubkey, id, 100));
        assert!(!session.authenticate(pubkey, id, 150));
        assert_eq!(session.authenticated_at(&pubkey, 150), Some(100));
        assert!(!session.is_authenticated(&pubkey, 160));
    }

    #[test]
    fn a_new_auth_event_refreshes_the_session() {
        let mut session = Nip42Session::with_challenge(CHALLENGE, 60);
        let pubkey = Pubkey::from_byte_array([1; 32]);

        assert!(session.authenticate(pubkey, EventId::from_byte_array([1; 32]), 100));
        assert!(session.authenticate(pubkey, EventId::from_byte_array([2; 32]), 150));
        assert_eq!(session.authenticated_at(&pubkey, 200), Some(150));
    }

    #[test]
    fn a_session_expires_once_its_age_reaches_the_ttl() {
        let pubkey = Pubkey::from_byte_array([1; 32]);
        // A fresh session per read, so each accessor has to prune on its own.
        let session = || {
            let mut session = Nip42Session::with_challenge(CHALLENGE, 60);
            session.authenticate(pubkey, EventId::from_byte_array([1; 32]), 100);
            session
        };

        assert!(session().is_authenticated(&pubkey, 159));
        assert!(!session().is_authenticated(&pubkey, 160));
        assert_eq!(session().authenticated_at(&pubkey, 159), Some(100));
        assert_eq!(session().authenticated_at(&pubkey, 160), None);
        assert!(session().authenticated_pubkeys(160).is_empty());
        assert!(session().authenticated_pubkeys_in_order(160).is_empty());
    }

    #[test]
    fn a_ttl_of_zero_or_less_never_expires() {
        for ttl in [0, -1] {
            let mut session = Nip42Session::with_challenge(CHALLENGE, ttl);
            let pubkey = Pubkey::from_byte_array([1; 32]);
            session.authenticate(pubkey, EventId::from_byte_array([1; 32]), 100);

            assert!(session.is_authenticated(&pubkey, i64::MAX));
        }
    }

    #[test]
    fn clearing_forgets_the_pubkeys_and_the_accepted_ids() {
        let mut session = Nip42Session::with_challenge(CHALLENGE, 0);
        let pubkey = Pubkey::from_byte_array([1; 32]);
        let id = EventId::from_byte_array([1; 32]);
        session.authenticate(pubkey, id, 100);

        session.clear();

        assert!(session.authenticated_pubkeys(100).is_empty());
        assert_eq!(session.challenge(), CHALLENGE);
        assert!(session.authenticate(pubkey, id, 100));
    }

    #[test]
    fn the_ordered_pubkeys_sort_by_key_not_by_arrival() {
        let mut session = Nip42Session::with_challenge(CHALLENGE, 0);
        let high = Pubkey::from_byte_array([9; 32]);
        let low = Pubkey::from_byte_array([1; 32]);
        session.authenticate(high, EventId::from_byte_array([1; 32]), 100);
        session.authenticate(low, EventId::from_byte_array([2; 32]), 100);

        assert_eq!(session.authenticated_pubkeys_in_order(100), vec![low, high]);
        assert_eq!(session.authenticated_pubkeys(100), set(&[low, high]));
    }

    #[test]
    fn restricted_kinds_are_none_off_the_defaults_when_unset_and_the_configured_otherwise() {
        let configured = [KindSelector::Range([Kind(30_000), Kind(30_010)])];

        assert!(restricted_read_kinds(false, &configured).is_empty());
        assert_eq!(
            restricted_read_kinds(true, &[]),
            vec![
                KindSelector::Single(Kind(4)),
                KindSelector::Single(Kind(1059))
            ]
        );
        assert_eq!(
            restricted_read_kinds(true, &configured),
            configured.to_vec()
        );
    }

    #[test]
    fn a_restricted_event_is_readable_by_its_author_or_a_tagged_recipient_only() {
        let author = Pubkey::from_byte_array([1; 32]);
        let recipient = Pubkey::from_byte_array([2; 32]);
        let stranger = Pubkey::from_byte_array([3; 32]);
        let recipient_hex = recipient.to_string();
        let message = event_of_kind(4, author, &[&["p", &recipient_hex]]);

        assert!(is_read_authorized(&message, &restricted(), &set(&[author])));
        assert!(is_read_authorized(
            &message,
            &restricted(),
            &set(&[recipient])
        ));
        assert!(!is_read_authorized(
            &message,
            &restricted(),
            &set(&[stranger])
        ));
        assert!(!is_read_authorized(&message, &restricted(), &set(&[])));
    }

    #[test]
    fn only_a_well_formed_p_tag_names_a_recipient() {
        let author = Pubkey::from_byte_array([1; 32]);
        let recipient = Pubkey::from_byte_array([0xab; 32]);
        let hex = recipient.to_string();
        let upper = hex.to_ascii_uppercase();
        let authenticated = set(&[recipient]);

        for tag_list in [
            vec![vec!["e", hex.as_str()]],
            vec![vec!["p", upper.as_str()]],
            vec![vec!["p"]],
        ] {
            let tag_refs: Vec<&[&str]> = tag_list.iter().map(Vec::as_slice).collect();
            let event = event_of_kind(1059, author, &tag_refs);

            assert!(!is_client_authorized_to_read_mention(
                &event,
                &authenticated
            ));
        }
    }

    #[test]
    fn an_unrestricted_event_is_readable_by_anyone() {
        let author = Pubkey::from_byte_array([1; 32]);

        assert!(is_read_authorized(
            &event_of_kind(1, author, &[]),
            &restricted(),
            &set(&[])
        ));
    }

    #[test]
    fn the_authenticated_set_is_not_read_for_an_unrestricted_event() {
        let author = Pubkey::from_byte_array([1; 32]);
        let reads = std::cell::Cell::new(0);
        let authenticated = || {
            reads.set(reads.get() + 1);
            set(&[])
        };

        assert!(is_read_authorized_with(
            &event_of_kind(1, author, &[]),
            &restricted(),
            authenticated
        ));
        assert!(is_read_authorized_with(
            &event_of_kind(4, author, &[]),
            &[],
            authenticated
        ));
        assert_eq!(reads.get(), 0);
    }

    #[test]
    fn the_authenticated_set_is_read_once_for_a_restricted_event() {
        let author = Pubkey::from_byte_array([1; 32]);
        let reads = std::cell::Cell::new(0);
        let authenticated = || {
            reads.set(reads.get() + 1);
            set(&[author])
        };

        assert!(is_read_authorized_with(
            &event_of_kind(4, author, &[]),
            &restricted(),
            authenticated
        ));
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn a_kind_range_restricts_both_of_its_ends_and_nothing_outside() {
        let range = [KindSelector::Range([Kind(10), Kind(20)])];
        let author = Pubkey::from_byte_array([1; 32]);
        let readable =
            |kind| is_read_authorized(&event_of_kind(kind, author, &[]), &range, &set(&[]));

        assert!(readable(9));
        assert!(!readable(10));
        assert!(!readable(20));
        assert!(readable(21));
    }

    #[test]
    fn a_req_for_restricted_kinds_only_needs_auth() {
        let pubkey = Pubkey::from_byte_array([1; 32]);
        let only_restricted = [filter_for(&[4, 1059])];

        assert!(is_subscription_auth_required(
            &restricted(),
            &only_restricted,
            &set(&[])
        ));
        assert!(!is_subscription_auth_required(
            &restricted(),
            &only_restricted,
            &set(&[pubkey])
        ));
        assert!(!is_subscription_auth_required(
            &[],
            &only_restricted,
            &set(&[])
        ));
    }

    #[test]
    fn a_req_that_can_return_anything_unrestricted_needs_no_auth() {
        let unauthenticated = set(&[]);
        let cases: [Vec<Filter>; 5] = [
            vec![],
            vec![filter_for(&[4, 1])],
            vec![filter_for(&[])],
            vec![Filter::default()],
            vec![filter_for(&[4]), filter_for(&[1])],
        ];

        for filters in cases {
            assert!(
                !is_subscription_auth_required(&restricted(), &filters, &unauthenticated),
                "{filters:?}"
            );
        }
    }

    #[test]
    fn a_restricted_count_must_be_scoped_to_the_client_s_own_keys() {
        let own = Pubkey::from_byte_array([1; 32]);
        let other = Pubkey::from_byte_array([2; 32]);
        let authenticated = set(&[own]);
        let scoped = |authors: Option<Vec<Pubkey>>, p: Option<Vec<Pubkey>>| {
            let mut filter = filter_for(&[4]);
            filter.authors = authors.map(|keys| keys.iter().map(Pubkey::to_string).collect());
            if let Some(keys) = p {
                filter.tags.insert(
                    "#p".to_owned(),
                    keys.iter().map(Pubkey::to_string).collect(),
                );
            }
            is_count_authorized(&restricted(), &[filter], &authenticated)
        };

        assert!(scoped(Some(vec![own]), None));
        assert!(scoped(None, Some(vec![own])));
        assert!(scoped(Some(vec![]), Some(vec![own])));
        assert!(!scoped(Some(vec![own, other]), None));
        assert!(!scoped(Some(vec![]), None));
        assert!(!scoped(None, None));

        let mut own_only = filter_for(&[4]);
        own_only.authors = Some(vec![own.to_string()]);
        assert!(!is_count_authorized(
            &restricted(),
            &[own_only, filter_for(&[1059])],
            &authenticated
        ));
    }

    #[test]
    fn a_count_with_no_restricted_kind_is_always_authorized() {
        let unauthenticated = set(&[]);

        assert!(is_count_authorized(
            &[],
            &[filter_for(&[4])],
            &unauthenticated
        ));
        assert!(is_count_authorized(
            &restricted(),
            &[filter_for(&[1]), Filter::default()],
            &unauthenticated
        ));
        assert!(!is_count_authorized(
            &restricted(),
            &[filter_for(&[1]), filter_for(&[1, 4])],
            &unauthenticated
        ));
    }

    #[test]
    fn reconciliation_auth_requires_restricted_capable_filters_to_be_self_scoped() {
        let own = Pubkey::from_byte_array([1; 32]);
        let other = Pubkey::from_byte_array([2; 32]);
        let authenticated = set(&[own]);
        let restricted = restricted();

        let filter =
            |kinds: Option<Vec<u64>>, authors: Option<Vec<Pubkey>>, p: Option<Vec<Pubkey>>| {
                let mut filter = Filter {
                    kinds: kinds.map(|kinds| kinds.into_iter().map(Kind).collect()),
                    authors: authors.map(|keys| keys.iter().map(Pubkey::to_string).collect()),
                    ..Filter::default()
                };
                if let Some(keys) = p {
                    filter.tags.insert(
                        "#p".to_owned(),
                        keys.iter().map(Pubkey::to_string).collect(),
                    );
                }
                filter
            };

        assert!(is_reconciliation_authorized(
            &[],
            &filter(None, None, None),
            &set(&[])
        ));
        assert!(!is_reconciliation_authorized(
            &restricted,
            &filter(None, None, None),
            &set(&[])
        ));
        assert!(is_reconciliation_authorized(
            &restricted,
            &filter(Some(vec![1]), None, None),
            &authenticated
        ));
        assert!(!is_reconciliation_authorized(
            &restricted,
            &filter(Some(vec![1, 1059]), None, None),
            &authenticated
        ));
        assert!(is_reconciliation_authorized(
            &restricted,
            &filter(Some(vec![1059]), Some(vec![own]), None),
            &authenticated
        ));
        assert!(is_reconciliation_authorized(
            &restricted,
            &filter(None, None, Some(vec![own])),
            &authenticated
        ));
        assert!(!is_reconciliation_authorized(
            &restricted,
            &filter(Some(vec![1059]), Some(vec![own, other]), None),
            &authenticated
        ));
        assert!(!is_reconciliation_authorized(
            &restricted,
            &filter(Some(vec![1059]), Some(vec![]), None),
            &authenticated
        ));
        assert!(is_reconciliation_authorized(
            &restricted,
            &filter(Some(vec![1, 7]), None, None),
            &set(&[])
        ));
    }
}
