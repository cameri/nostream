//! The relay-signed kind-13534 membership list (`14b7c200:src/utils/nip43-membership.ts`).
//!
//! One replaceable event lists every admitted, not-vanished member and is signed with the
//! relay's own key. A successful join, leave or vanish publishes it after the membership write
//! and before that request's `OK`, so a refresh never fails the request. A publish whose derived
//! member list equals the stored list's writes and broadcasts nothing. The stored event is
//! served by an ordinary REQ until the next publish replaces it.
//!
//! A revoke written by a process that holds no key — the `--mcp-stdio` sidecar — cannot publish
//! it, so the daemon also reconciles the list once per interval
//! (`crates/nostream-services/src/workers/membership_list.rs`); the worker is the only timer.
//! Direct publishes share the derived set across sockets on one relay. Like the reconcile
//! worker, they still check the stored list on a cache hit so a missing or deleted row heals.

use std::sync::{Arc, Mutex, Weak};

use tokio::sync::broadcast;

use nostream_config::Settings;
use nostream_core::Kind;
use nostream_core::Pubkey;
use nostream_core::clock::Clock;
use nostream_core::nip19;
use nostream_core::nip43::{
    MAX_MEMBERSHIP_LIST_ENTRIES, build_membership_list_event, membership_list_tags_match,
};
use nostream_storage::repositories::{EventRecord, EventRepository, UserRepository};

use crate::error::RelayError;
use crate::handlers::HandlerContext;
use crate::relay::PublishedEvent;
use crate::relay_key::RelayKeySource;
use tracing::{info, warn};

/// The kind of the membership list (`NIP43_MEMBERSHIP_LIST`, `src/constants/base.ts:61`).
const MEMBERSHIP_LIST_KIND: Kind = Kind(13_534);

/// How many rows one publish asks for: the cap plus one, so a truncated list is detectable.
const QUERY_LIMIT: u64 = MAX_MEMBERSHIP_LIST_ENTRIES as u64 + 1;

/// v3's module-level promise queue (`14b7c200:src/utils/nip43-membership.ts:46-49`) as a mutex: one
/// publish's read-modify-write at a time, so two cannot both read the same stored `created_at`.
static PUBLISH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What a configured `info.self` says about the derived key (`isRelaySelfConsistent`,
/// `src/utils/nip43.ts:59-71`, over `parseRelayPubkey`, `src/utils/nip43-invites.ts:26-47`).
#[derive(Debug, PartialEq, Eq)]
enum RelaySelf {
    /// Absent, empty, or a string v3's parser does not recognise: nothing to compare.
    Unset,
    Matches,
    Differs,
    /// An `npub1…` value that does not decode.
    Unparsable(String),
}

/// Revisions are local to a user store. Never reuse a set from a different store.
pub(crate) struct CachedMembers {
    users: Weak<dyn UserRepository>,
    revision: u64,
    members: Arc<[Pubkey]>,
}

pub(crate) type MembershipCache = Arc<Mutex<Option<CachedMembers>>>;

/// The publisher as a value, so a process that holds no [`HandlerContext`] — the payments
/// service, the daemon's reconcile worker — can carry it. It holds the same six collaborators
/// the context supplies and applies the same rules. A publisher that is kept across ticks
/// remembers the admitted set with the users revision it came from; a fresh publisher scans
/// once.
pub struct MembershipListPublisher {
    settings: Arc<Settings>,
    clock: Arc<dyn Clock>,
    events: Arc<dyn EventRepository>,
    users: Arc<dyn UserRepository>,
    keys: Arc<RelayKeySource>,
    broadcast: broadcast::Sender<Arc<PublishedEvent>>,
    cached_members: MembershipCache,
}

impl MembershipListPublisher {
    /// Builds a publisher over its six collaborators.
    pub fn new(
        settings: Arc<Settings>,
        clock: Arc<dyn Clock>,
        events: Arc<dyn EventRepository>,
        users: Arc<dyn UserRepository>,
        keys: Arc<RelayKeySource>,
        broadcast: broadcast::Sender<Arc<PublishedEvent>>,
    ) -> Self {
        Self {
            settings,
            clock,
            events,
            users,
            keys,
            broadcast,
            cached_members: MembershipCache::default(),
        }
    }

    /// The derived admitted set, reused while the users revision holds and re-scanned when it
    /// moves. A revision read that fails warns and scans, because the read only decides
    /// whether the scan can be skipped and must never block a membership change.
    async fn admitted_members(&self) -> Result<Arc<[Pubkey]>, RelayError> {
        let revision = match self.users.users_revision().await {
            Ok(revision) => Some(revision),
            Err(error) => {
                warn!("unable to read the users revision: {error}");
                None
            }
        };

        if let Some(revision) = revision {
            let cached = self
                .cached_members
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = cached.as_ref()
                && entry.revision == revision
                && entry.users.ptr_eq(&Arc::downgrade(&self.users))
            {
                return Ok(Arc::clone(&entry.members));
            }
        }

        let members: Arc<[Pubkey]> = self
            .users
            .find_admitted_pubkeys(QUERY_LIMIT)
            .await
            .map_err(RelayError::Storage)?
            .into();
        if let Some(revision) = revision {
            *self
                .cached_members
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(CachedMembers {
                users: Arc::downgrade(&self.users),
                revision,
                members: Arc::clone(&members),
            });
        }
        Ok(members)
    }

    /// Publishes the membership list when the settings ask for it, and does nothing otherwise.
    pub async fn publish(&self) {
        let Some(nip43) = self.settings.nip43.as_ref() else {
            return;
        };

        if !nip43.enabled || nip43.publish_membership_list != Some(true) {
            return;
        }

        let keys = match self.keys.resolve(&self.settings.info.relay_url) {
            Ok(keys) => keys,
            Err(error) => {
                warn!("unable to derive the relay signing pubkey: {error}");

                return;
            }
        };

        match relay_self(self.settings.info.self_.as_deref(), &keys.public_key) {
            RelaySelf::Unset | RelaySelf::Matches => {}
            RelaySelf::Differs => {
                warn!(
                    "info.self does not match the relay signing pubkey, not publishing the membership list"
                );

                return;
            }
            RelaySelf::Unparsable(error) => {
                warn!(
                    "info.self is not a valid pubkey, not publishing the membership list: {error}"
                );

                return;
            }
        }

        // Acquired after the gate so a disabled publish never waits, and held across the whole
        // read-modify-write so the later of two publishes sees the earlier one's row.
        let _guard = PUBLISH_LOCK.lock().await;

        let members = match self.admitted_members().await {
            Ok(members) => members,
            Err(error) => {
                warn!("unable to publish the membership list: {error}");

                return;
            }
        };

        let members = if members.len() > MAX_MEMBERSHIP_LIST_ENTRIES {
            warn!("more than 10000 members, the membership list is cut to the first ones");

            &members[..MAX_MEMBERSHIP_LIST_ENTRIES]
        } else {
            &members[..]
        };

        let stored = match self
            .events
            .find_stored_replaceable(&keys.public_key, MEMBERSHIP_LIST_KIND)
            .await
        {
            Ok(stored) => stored,
            Err(error) => {
                warn!("unable to publish the membership list: {error}");

                return;
            }
        };

        // A publish whose derived list is the stored list's writes and broadcasts nothing. The
        // comparison reads the slot's row because the slot carries no tags, and every state the
        // guard cannot prove equal — an absent slot, a missing or soft-deleted row, a read error
        // — falls through to publish: a read that only decides whether to skip must never become
        // a new reason for a membership change not to land.
        if let Some(item) = stored.as_ref() {
            match self.events.find_stored(&item.event_id).await {
                Ok(Some(record))
                    if record.deleted_at.is_none()
                        && membership_list_tags_match(&record.event.tags, members) =>
                {
                    return;
                }
                Ok(_) => {}
                Err(error) => warn!("unable to publish the membership list: {error}"),
            }
        }

        let now = self.clock.now_secs();
        let created_at = stored.map_or(now, |item| now.max(item.created_at.saturating_add(1)));

        let event = match build_membership_list_event(&keys.secret_key, members, created_at) {
            Ok(event) => event,
            Err(error) => {
                warn!("unable to publish the membership list: {error}");

                return;
            }
        };

        let record = EventRecord::from_event(&event);

        match self.events.upsert(&record).await {
            Ok(count) => {
                info!("published a membership list with {} members", members.len());

                if count > 0 {
                    let _ = self
                        .broadcast
                        .send(Arc::new(PublishedEvent::new(Arc::new(event))));
                }
            }
            Err(error) => warn!("unable to publish the membership list: {error}"),
        }
    }
}

/// Publishes the membership list when the settings ask for it, and does nothing otherwise.
pub async fn publish_membership_list(context: &HandlerContext) {
    MembershipListPublisher {
        settings: Arc::clone(&context.settings),
        clock: Arc::clone(&context.clock),
        events: Arc::clone(&context.stores.events),
        users: Arc::clone(&context.stores.users),
        keys: Arc::clone(&context.keys),
        broadcast: context.broadcast_sender(),
        cached_members: Arc::clone(&context.membership_cache),
    }
    .publish()
    .await;
}

/// v3's `info.self` rule: a 64-hex value compares case-insensitively, an `npub1…` value is
/// decoded (a failure is [`RelaySelf::Unparsable`]), and any other string is treated as unset.
fn relay_self(configured: Option<&str>, derived: &Pubkey) -> RelaySelf {
    let Some(configured) = configured.filter(|value| !value.is_empty()) else {
        return RelaySelf::Unset;
    };
    let derived_hex = derived.to_string();

    if configured.len() == 64 && configured.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return if configured.eq_ignore_ascii_case(&derived_hex) {
            RelaySelf::Matches
        } else {
            RelaySelf::Differs
        };
    }

    if configured.to_ascii_lowercase().starts_with("npub1") {
        return match nip19::decode_npub_hex(configured) {
            Ok(hex) if hex == derived_hex => RelaySelf::Matches,
            Ok(_) => RelaySelf::Differs,
            Err(error) => RelaySelf::Unparsable(error.to_string()),
        };
    }

    RelaySelf::Unset
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    const DERIVED: &str = "22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793";
    const OTHER: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";

    fn derived() -> nostream_core::Pubkey {
        serde_json::from_value(serde_json::Value::String(DERIVED.to_owned())).expect("a pubkey")
    }

    #[test]
    fn info_self_is_read_as_v3_reads_it() {
        assert_eq!(relay_self(None, &derived()), RelaySelf::Unset);
        assert_eq!(relay_self(Some(""), &derived()), RelaySelf::Unset);
        assert_eq!(
            relay_self(Some("not-a-pubkey"), &derived()),
            RelaySelf::Unset
        );
        assert_eq!(relay_self(Some(DERIVED), &derived()), RelaySelf::Matches);
        assert_eq!(
            relay_self(Some(&DERIVED.to_ascii_uppercase()), &derived()),
            RelaySelf::Matches
        );
        assert_eq!(relay_self(Some(OTHER), &derived()), RelaySelf::Differs);

        let matching_npub = nip19::encode_npub(DERIVED).expect("the npub");
        assert_eq!(
            relay_self(Some(&matching_npub), &derived()),
            RelaySelf::Matches
        );
        let other_npub = nip19::encode_npub(OTHER).expect("the npub");
        assert_eq!(
            relay_self(Some(&other_npub), &derived()),
            RelaySelf::Differs
        );
        assert!(matches!(
            relay_self(Some("npub1invalid"), &derived()),
            RelaySelf::Unparsable(_)
        ));
    }
}
