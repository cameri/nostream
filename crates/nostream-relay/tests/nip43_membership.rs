//! The relay-signed kind-13534 membership list (`src/utils/nip43-membership.ts`).
//!
//! These drive the public publisher and the three strategies that call it: the gate, the
//! `info.self` refusals, the cap, the `created_at` rule, the serialisation, a real LMDB slot
//! and one full-size frame over a socket.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use nostream_config::settings::Settings;
use nostream_core::clock::TestClock;
use nostream_core::crypto::public_key;
use nostream_core::event::{EventId, Signature};
use nostream_core::messages::{CommandResult, RelayMessage};
use nostream_core::nip19;
use nostream_core::nip42::Nip42Session;
use nostream_core::{Event, Filter, Kind, Pubkey};
use nostream_relay::PublishedEvent;
use nostream_relay::connection::Connection;
use nostream_relay::handlers::{HandlerContext, Stores};
use nostream_relay::nip43_membership::publish_membership_list;
use nostream_relay::sink::FrameSink;
use nostream_relay::strategies::EventStrategy;
use nostream_relay::strategies::join_request::JoinRequestStrategy;
use nostream_relay::testing::{Fixture, UpsertFailure, hub_receiver, nip43_settings, settings};
use nostream_storage::repositories::{
    CreateInviteCodeOptions, EventRepository, FieldUpdate, InviteCodeRepository, StorageFuture,
    User, UserPatch, UserRepository,
};
use nostream_storage::{LmdbBackend, Repositories, StorageError};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot};

use common::{
    CLIENT_SECRET, NOW_MS, NOW_SECS, RELAY_SECRET, Server, fast_config, relay_keys, signed_event,
};

/// Settings with NIP-43 on and the membership list gated by `publish`.
fn publish_settings(publish: Option<bool>, enabled: bool) -> Settings {
    let mut settings = settings();
    let mut nip43 = nip43_settings();
    nip43.enabled = enabled;
    nip43.publish_membership_list = publish;
    settings.nip43 = Some(nip43);

    settings
}

fn publishing_context(fixture: &Fixture) -> HandlerContext {
    fixture.anonymous_context(Arc::new(TestClock::new(NOW_MS)), relay_keys())
}

fn membership_filter() -> Filter {
    Filter {
        kinds: Some(vec![Kind(13_534)]),
        ..Filter::default()
    }
}

fn membership_event(fixture: &Fixture) -> Event {
    fixture
        .events
        .events()
        .into_iter()
        .find(|event| event.kind == Kind(13_534))
        .expect("a published membership list")
}

fn user(pubkey: Pubkey) -> User {
    User {
        pubkey,
        is_admitted: true,
        is_vanished: false,
        balance: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

/// A pubkey whose ascending order is its index: the first 28 bytes are zero.
fn counter_member(index: u32) -> Pubkey {
    let mut bytes = [0u8; 32];
    bytes[28..].copy_from_slice(&index.to_be_bytes());
    Pubkey::from_byte_array(bytes)
}

fn member_tag(pubkey: &Pubkey) -> Vec<String> {
    vec!["member".to_owned(), pubkey.to_string()]
}

fn protected_tag() -> Vec<String> {
    vec!["-".to_owned()]
}

fn options(remaining_uses: i32) -> CreateInviteCodeOptions {
    CreateInviteCodeOptions {
        expires_at: None,
        remaining_uses: FieldUpdate::Set(remaining_uses),
        created_by: None,
    }
}

fn event(kind: u64, tags: Vec<Vec<String>>) -> Event {
    Event {
        id: EventId::from_byte_array([0x11; 32]),
        pubkey: author(),
        created_at: NOW_SECS,
        kind: Kind(kind),
        tags,
        content: String::new(),
        sig: Signature::from_byte_array([0x33; 64]),
    }
}

fn author() -> Pubkey {
    Pubkey::from_byte_array([0x22; 32])
}

fn join_event() -> Event {
    event(
        28_934,
        vec![vec!["claim".to_owned(), "valid-code".to_owned()]],
    )
}

/// A context whose sink a test can read, with its frames.
fn socket(fixture: &Fixture) -> (HandlerContext, mpsc::UnboundedReceiver<String>) {
    let (sink, frames) = FrameSink::channel(64 * 1024, None);
    let connection = Arc::new(Connection::new(
        "127.0.0.1".to_owned(),
        Nip42Session::with_challenge("challenge", 0),
        Arc::new(nostream_relay::metrics::RelayMetrics::default()),
    ));

    (
        fixture.context(
            Arc::new(TestClock::new(NOW_MS)),
            relay_keys(),
            connection,
            sink,
        ),
        frames,
    )
}

fn authenticated_socket(
    fixture: &Fixture,
    pubkey: Pubkey,
) -> (HandlerContext, mpsc::UnboundedReceiver<String>) {
    let (context, frames) = socket(fixture);

    context.connection.authenticate(
        pubkey,
        EventId::from_byte_array([0x09; 32]),
        context.now_secs(),
    );

    (context, frames)
}

fn frames(receiver: &mut mpsc::UnboundedReceiver<String>) -> Vec<String> {
    let mut queued = Vec::new();

    while let Ok(frame) = receiver.try_recv() {
        queued.push(frame);
    }

    queued
}

/// The event a hub send queued, if any: the hub carries the shared publish, not a bare event.
fn next_event(
    hub: &mut broadcast::Receiver<Arc<PublishedEvent>>,
) -> Result<Event, broadcast::error::TryRecvError> {
    hub.try_recv().map(|published| published.event().clone())
}

fn ok_frame(event: &Event, accepted: bool, message: &str) -> String {
    RelayMessage::Ok(CommandResult {
        event_id: event.id,
        accepted,
        message: message.to_owned(),
        params: None,
    })
    .to_text()
}

#[tokio::test]
async fn two_changes_in_one_second_leave_one_row_and_two_frames() {
    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let repositories = Repositories::over(backend);
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let mut context = publishing_context(&fixture);
    context.stores = Arc::new(Stores::from(&repositories));
    let relay_pubkey = public_key(&RELAY_SECRET).expect("the relay pubkey");

    let admitted_at = DateTime::from_timestamp(NOW_SECS, 0).expect("a timestamp");
    let first = counter_member(0x11);
    let second = counter_member(0x22);
    let vanished = counter_member(0x33);
    for pubkey in [first, second, vanished] {
        repositories
            .users
            .admit_user(&pubkey, admitted_at)
            .await
            .expect("the admission");
    }
    repositories
        .users
        .set_vanished(&vanished, true)
        .await
        .expect("the vanish write");

    let mut hub = hub_receiver(&fixture.hub);
    publish_membership_list(&context).await;
    let first_frame = next_event(&mut hub).expect("the first frame");

    let third = counter_member(0x44);
    repositories
        .users
        .admit_user(&third, admitted_at)
        .await
        .expect("the admission");

    publish_membership_list(&context).await;

    let filter = Filter {
        kinds: Some(vec![Kind(13_534)]),
        authors: Some(vec![relay_pubkey.to_string()]),
        ..Filter::default()
    };
    assert_eq!(
        repositories
            .events
            .count_by_filters(std::slice::from_ref(&filter))
            .await
            .expect("the count"),
        1
    );

    let second_slot = repositories
        .events
        .find_stored_replaceable(&relay_pubkey, Kind(13_534))
        .await
        .expect("the slot")
        .expect("a stored list");
    assert_eq!(
        second_slot.created_at,
        NOW_SECS + 1,
        "the second publish is stored + 1"
    );

    let first_expected = vec![protected_tag(), member_tag(&first), member_tag(&second)];
    let expected = vec![
        protected_tag(),
        member_tag(&first),
        member_tag(&second),
        member_tag(&third),
    ];
    let stored = repositories
        .events
        .find_stored(&second_slot.event_id)
        .await
        .expect("the row")
        .expect("a row");
    assert_eq!(stored.event.created_at, NOW_SECS + 1);
    assert_eq!(stored.event.tags, expected);

    let second_frame = next_event(&mut hub).expect("the second frame");
    assert_eq!(first_frame.created_at, NOW_SECS);
    assert_eq!(second_frame.created_at, NOW_SECS + 1);
    assert_ne!(first_frame.id, second_frame.id);
    assert_eq!(first_frame.tags, first_expected);
    assert_eq!(second_frame.tags, expected);

    publish_membership_list(&context).await;

    let third_slot = repositories
        .events
        .find_stored_replaceable(&relay_pubkey, Kind(13_534))
        .await
        .expect("the slot")
        .expect("a stored list");
    assert_eq!(
        third_slot.created_at,
        NOW_SECS + 1,
        "the unchanged publish does not bump created_at"
    );
    assert_eq!(
        third_slot.event_id, second_slot.event_id,
        "the unchanged publish leaves the stored event alone"
    );
    assert_eq!(
        repositories
            .events
            .count_by_filters(std::slice::from_ref(&filter))
            .await
            .expect("the count"),
        1
    );
    assert!(next_event(&mut hub).is_err(), "exactly two frames");
}

#[tokio::test]
async fn an_unchanged_admitted_set_publishes_nothing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let repositories = Repositories::over(backend);
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let mut context = publishing_context(&fixture);
    context.stores = Arc::new(Stores::from(&repositories));
    let relay_pubkey = public_key(&RELAY_SECRET).expect("the relay pubkey");

    let admitted_at = DateTime::from_timestamp(NOW_SECS, 0).expect("a timestamp");
    let first = counter_member(0x11);
    let second = counter_member(0x22);
    let vanished = counter_member(0x33);
    for pubkey in [first, second, vanished] {
        repositories
            .users
            .admit_user(&pubkey, admitted_at)
            .await
            .expect("the admission");
    }
    repositories
        .users
        .set_vanished(&vanished, true)
        .await
        .expect("the vanish write");

    let mut hub = hub_receiver(&fixture.hub);
    publish_membership_list(&context).await;
    let first_frame = next_event(&mut hub).expect("the first frame");

    let slot = repositories
        .events
        .find_stored_replaceable(&relay_pubkey, Kind(13_534))
        .await
        .expect("the slot")
        .expect("a stored list");
    assert_eq!(slot.created_at, NOW_SECS);
    assert_eq!(slot.event_id, first_frame.id);

    publish_membership_list(&context).await;

    let second_slot = repositories
        .events
        .find_stored_replaceable(&relay_pubkey, Kind(13_534))
        .await
        .expect("the slot")
        .expect("a stored list");
    assert_eq!(
        second_slot.created_at, NOW_SECS,
        "the unchanged publish does not bump created_at"
    );
    assert_eq!(
        second_slot.event_id, slot.event_id,
        "the unchanged publish leaves the stored event alone"
    );

    let filter = Filter {
        kinds: Some(vec![Kind(13_534)]),
        authors: Some(vec![relay_pubkey.to_string()]),
        ..Filter::default()
    };
    assert_eq!(
        repositories
            .events
            .count_by_filters(std::slice::from_ref(&filter))
            .await
            .expect("the count"),
        1,
        "one kind-13534 row"
    );

    let stored = repositories
        .events
        .find_stored(&slot.event_id)
        .await
        .expect("the row")
        .expect("a row");
    assert_eq!(
        stored.event.tags,
        vec![protected_tag(), member_tag(&first), member_tag(&second)]
    );

    assert!(next_event(&mut hub).is_err(), "exactly one frame");
}

#[tokio::test]
async fn an_unchanged_publish_skips_the_scan_until_membership_changes() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    fixture.users.insert(user(counter_member(0x11)));
    let context = publishing_context(&fixture);
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;
    next_event(&mut hub).expect("the first frame");
    assert_eq!(fixture.users.admitted_queries(), vec![10_001]);
    fixture.users.clear_admitted_queries();

    publish_membership_list(&publishing_context(&fixture)).await;
    assert!(fixture.users.admitted_queries().is_empty());
    assert_eq!(
        fixture.events.upserts().len(),
        1,
        "an unchanged publish writes nothing"
    );
    assert_eq!(fixture.events.events().len(), 1, "one row");
    assert_eq!(membership_event(&fixture).created_at, NOW_SECS);
    assert!(next_event(&mut hub).is_err(), "exactly one frame");

    // The member count alone cannot distinguish these two lists.
    fixture
        .users
        .revoke_admission(&counter_member(0x11))
        .await
        .expect("the revoke");
    let replacement = counter_member(0x22);
    fixture.users.insert(user(replacement));
    publish_membership_list(&context).await;
    assert_eq!(fixture.users.admitted_queries(), vec![10_001]);
    let changed = next_event(&mut hub).expect("the replacement frame");
    assert_eq!(
        changed.tags,
        vec![protected_tag(), member_tag(&replacement)]
    );
}

#[tokio::test]
async fn a_revision_only_identifies_members_in_its_own_store() {
    let first = Fixture::new(publish_settings(Some(true), true));
    let second = Fixture::new(publish_settings(Some(true), true));
    first.users.insert(user(counter_member(1)));
    let member = counter_member(2);
    second.users.insert(user(member));

    let mut context = publishing_context(&first);
    publish_membership_list(&context).await;
    context.stores = Arc::clone(&second.stores);
    publish_membership_list(&context).await;

    assert_eq!(second.users.admitted_queries(), vec![10_001]);
    assert_eq!(
        membership_event(&second).tags,
        vec![protected_tag(), member_tag(&member)]
    );
}

#[tokio::test]
async fn a_repeated_vanish_skips_the_admitted_scan() {
    let server = Server::start_with(
        Fixture::new(publish_settings(Some(true), true)),
        relay_keys(),
        fast_config(),
    )
    .await;
    let users = &server.fixture.users;
    users.insert(user(public_key(&CLIENT_SECRET).expect("the member")));
    let mut hub = server.relay.hub().subscribe();

    for at in [NOW_SECS - 1, NOW_SECS] {
        let (mut client, _) = server.connect().await;
        let request = signed_event(&CLIENT_SECRET, 62, vec![vec!["r", "ALL_RELAYS"]], "", at);
        client
            .send(&format!(
                r#"["EVENT",{}]"#,
                serde_json::to_string(&request).expect("the request")
            ))
            .await;
        assert_eq!(client.expect_frame().await, ok_frame(&request, true, ""));

        if at == NOW_SECS - 1 {
            let list = next_event(&mut hub).expect("the first frame");
            assert_eq!(list.tags, vec![protected_tag()]);
            assert_eq!(users.admitted_queries(), vec![10_001]);
            users.clear_admitted_queries();
        }
    }
    assert!(users.admitted_queries().is_empty());
    assert!(next_event(&mut hub).is_err());
}

#[tokio::test]
async fn a_vanished_member_leaves_the_republished_list() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let first = counter_member(0x11);
    let second = counter_member(0x22);
    fixture.users.insert(user(first));
    fixture.users.insert(user(second));
    let context = publishing_context(&fixture);
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;
    let first_frame = next_event(&mut hub).expect("the first frame");
    assert_eq!(
        first_frame.tags,
        vec![protected_tag(), member_tag(&first), member_tag(&second)]
    );

    fixture
        .users
        .set_vanished(&second, true)
        .await
        .expect("the vanish write");
    publish_membership_list(&context).await;

    let second_frame = next_event(&mut hub).expect("the second frame");
    assert_eq!(second_frame.tags, vec![protected_tag(), member_tag(&first)]);
    assert_eq!(membership_event(&fixture).created_at, NOW_SECS + 1);
    assert_eq!(fixture.events.upserts().len(), 2);
    assert_eq!(fixture.events.live_events().len(), 1);
}

#[tokio::test]
async fn a_deleted_stored_list_is_republished() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    fixture.users.insert(user(counter_member(0x11)));
    let context = publishing_context(&fixture);
    let mut hub = hub_receiver(&fixture.hub);
    let relay_pubkey = public_key(&RELAY_SECRET).expect("the relay pubkey");

    publish_membership_list(&context).await;
    let first = next_event(&mut hub).expect("the first frame");

    assert_eq!(
        fixture
            .events
            .delete_by_pubkey_and_ids(&relay_pubkey, &[first.id])
            .await
            .expect("the delete"),
        1
    );
    assert!(fixture.events.live_events().is_empty());

    publish_membership_list(&context).await;

    let second = next_event(&mut hub).expect("the republished frame");
    assert_eq!(second.created_at, NOW_SECS + 1);
    assert_eq!(fixture.events.live_events().len(), 1);
    assert_ne!(second.id, first.id);
}

#[tokio::test]
async fn a_missing_stored_list_body_still_publishes() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let context = publishing_context(&fixture);
    publish_membership_list(&context).await;
    fixture.events.missing_stored();
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;

    let repaired = next_event(&mut hub).expect("a missing body must not suppress the publish");
    assert_eq!(repaired.created_at, NOW_SECS + 1);
    assert_eq!(fixture.events.upserts().len(), 2);
}

#[tokio::test]
async fn a_failed_stored_list_read_still_publishes() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    fixture.users.insert(user(counter_member(0x11)));
    let context = publishing_context(&fixture);
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;
    let first = next_event(&mut hub).expect("the first frame");
    assert_eq!(first.created_at, NOW_SECS);

    fixture.events.fail_find_stored();
    publish_membership_list(&context).await;

    let second = next_event(&mut hub).expect("the read failure must not suppress the publish");
    assert_eq!(second.created_at, NOW_SECS + 1);
    assert_eq!(fixture.events.upserts().len(), 2);
    assert_eq!(membership_event(&fixture).created_at, NOW_SECS + 1);
}

#[tokio::test]
async fn the_created_at_is_the_later_of_the_clock_and_the_stored_second() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let clock = Arc::new(TestClock::new(NOW_MS));
    let context = fixture.anonymous_context(clock.clone(), relay_keys());
    fixture.users.insert(user(counter_member(0x11)));
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;
    let first = next_event(&mut hub).expect("the first frame");
    assert_eq!(first.created_at, NOW_SECS);

    fixture.users.insert(user(counter_member(0x12)));
    publish_membership_list(&context).await;
    let second = next_event(&mut hub).expect("the second frame");
    assert_eq!(second.created_at, NOW_SECS + 1, "the stored + 1 branch");
    assert_eq!(second.tags.len(), first.tags.len() + 1);
    assert_eq!(
        membership_event(&fixture).created_at,
        NOW_SECS + 1,
        "the stored row follows the frame"
    );

    clock.advance(500_000);
    fixture.users.insert(user(counter_member(0x13)));
    publish_membership_list(&context).await;
    let third = next_event(&mut hub).expect("the third frame");
    assert_eq!(third.created_at, NOW_SECS + 500, "the clock branch");
    assert_eq!(third.tags.len(), second.tags.len() + 1);
    assert_eq!(membership_event(&fixture).created_at, NOW_SECS + 500);
}

#[tokio::test]
async fn the_gate_setting_off_publishes_nothing() {
    for publish in [None, Some(false)] {
        let fixture = Fixture::new(publish_settings(publish, true));
        let context = publishing_context(&fixture);
        let mut hub = hub_receiver(&fixture.hub);

        publish_membership_list(&context).await;

        assert_eq!(
            fixture
                .events
                .count_by_filters(&[membership_filter()])
                .await
                .expect("the count"),
            0
        );
        assert!(next_event(&mut hub).is_err());
        assert!(fixture.users.admitted_queries().is_empty());
    }
}

#[tokio::test]
async fn the_gate_nip43_disabled_publishes_nothing() {
    let fixture = Fixture::new(publish_settings(Some(true), false));
    let context = publishing_context(&fixture);
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;

    assert_eq!(
        fixture
            .events
            .count_by_filters(&[membership_filter()])
            .await
            .expect("the count"),
        0
    );
    assert!(next_event(&mut hub).is_err());
    assert!(fixture.users.admitted_queries().is_empty());
}

async fn publish_with_self(value: Option<&str>) -> (Fixture, u64, bool) {
    let mut settings = publish_settings(Some(true), true);
    settings.info.self_ = value.map(str::to_owned);
    let fixture = Fixture::new(settings);
    fixture.users.insert(user(counter_member(0x11)));
    let context = publishing_context(&fixture);
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;

    let rows = fixture
        .events
        .count_by_filters(&[membership_filter()])
        .await
        .expect("the count");
    let broadcast = next_event(&mut hub).is_ok();

    (fixture, rows, broadcast)
}

#[tokio::test]
async fn info_self_matching_hex_publishes() {
    let relay_hex = public_key(&RELAY_SECRET)
        .expect("the relay pubkey")
        .to_string();
    let (fixture, rows, broadcast) = publish_with_self(Some(&relay_hex)).await;

    assert_eq!(rows, 1);
    assert!(broadcast);
    assert_eq!(fixture.users.admitted_queries(), vec![10_001]);
}

#[tokio::test]
async fn info_self_matching_npub_publishes() {
    let relay_hex = public_key(&RELAY_SECRET)
        .expect("the relay pubkey")
        .to_string();
    let npub = nip19::encode_npub(&relay_hex).expect("the npub");
    let (fixture, rows, broadcast) = publish_with_self(Some(&npub)).await;

    assert_eq!(rows, 1);
    assert!(broadcast);
    assert_eq!(fixture.users.admitted_queries(), vec![10_001]);
}

#[tokio::test]
async fn info_self_mismatched_hex_publishes_nothing() {
    let other = public_key(&[2u8; 32]).expect("a pubkey").to_string();
    let (fixture, rows, broadcast) = publish_with_self(Some(&other)).await;

    assert_eq!(rows, 0);
    assert!(!broadcast);
    assert!(fixture.users.admitted_queries().is_empty());
}

#[tokio::test]
async fn info_self_mismatched_npub_publishes_nothing() {
    let other = public_key(&[2u8; 32]).expect("a pubkey").to_string();
    let npub = nip19::encode_npub(&other).expect("the npub");
    let (fixture, rows, broadcast) = publish_with_self(Some(&npub)).await;

    assert_eq!(rows, 0);
    assert!(!broadcast);
    assert!(fixture.users.admitted_queries().is_empty());
}

#[tokio::test]
async fn info_self_malformed_npub_publishes_nothing() {
    let (fixture, rows, broadcast) = publish_with_self(Some("npub1invalid")).await;

    assert_eq!(rows, 0);
    assert!(!broadcast);
    assert!(fixture.users.admitted_queries().is_empty());
}

#[tokio::test]
async fn info_self_non_pubkey_is_treated_as_unset() {
    let (fixture, rows, broadcast) = publish_with_self(Some("relay.example.com")).await;

    assert_eq!(rows, 1);
    assert!(broadcast);
    assert_eq!(fixture.users.admitted_queries(), vec![10_001]);
}

#[tokio::test]
async fn the_list_is_cut_to_the_cap() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    for index in 0..10_001u32 {
        fixture.users.insert(user(counter_member(index)));
    }
    let context = publishing_context(&fixture);

    publish_membership_list(&context).await;

    let event = membership_event(&fixture);
    assert_eq!(
        event.tags.len(),
        10_001,
        "the protected tag plus 10,000 members"
    );
    assert_eq!(event.tags[0], protected_tag());
    for (index, tag) in event.tags[1..].iter().enumerate() {
        assert_eq!(
            tag,
            &member_tag(&counter_member(index as u32)),
            "the lowest pubkeys survive"
        );
    }
    assert_eq!(fixture.users.admitted_queries(), vec![10_001]);
}

struct LatchingUsers {
    inner: Arc<nostream_relay::testing::InMemoryUserRepository>,
    first_members: Vec<Pubkey>,
    entries: mpsc::UnboundedSender<()>,
    release: Mutex<Option<oneshot::Receiver<()>>>,
    calls: AtomicUsize,
    answered: Mutex<Vec<usize>>,
    fail_admitted: bool,
}

impl LatchingUsers {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn answered(&self) -> Vec<usize> {
        self.answered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl UserRepository for LatchingUsers {
    fn find_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<User>> {
        self.inner.find_by_pubkey(pubkey)
    }

    fn upsert<'a>(&'a self, user: &'a UserPatch) -> StorageFuture<'a, u64> {
        self.inner.upsert(user)
    }

    fn get_balance_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, i64> {
        self.inner.get_balance_by_pubkey(pubkey)
    }

    fn is_vanished<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        self.inner.is_vanished(pubkey)
    }

    fn set_vanished<'a>(&'a self, pubkey: &'a Pubkey, vanished: bool) -> StorageFuture<'a, u64> {
        self.inner.set_vanished(pubkey, vanished)
    }

    fn admit_user<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        admitted_at: DateTime<Utc>,
    ) -> StorageFuture<'a, ()> {
        self.inner.admit_user(pubkey, admitted_at)
    }

    fn revoke_admission<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        self.inner.revoke_admission(pubkey)
    }

    fn users_revision<'a>(&'a self) -> StorageFuture<'a, u64> {
        self.inner.users_revision()
    }

    /// The first call latches and answers a fixed set; later calls delegate.
    fn find_admitted_pubkeys<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Pubkey>> {
        if self.fail_admitted {
            return Box::pin(async {
                Err(StorageError::InvalidArgument {
                    message: "admitted scan failed",
                })
            });
        }
        Box::pin(async move {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let _ = self.entries.send(());

            if call == 0 {
                let receiver = self
                    .release
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                    .expect("the release is armed");
                let _ = receiver.await;

                self.answered
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(self.first_members.len());

                Ok(self.first_members.clone())
            } else {
                let members = self.inner.find_admitted_pubkeys(limit).await?;

                self.answered
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(members.len());

                Ok(members)
            }
        })
    }
}

#[tokio::test]
async fn concurrent_publishes_are_serialised() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let second_set = counter_member(0x22);

    let (entry_tx, mut entry_rx) = mpsc::unbounded_channel();
    let (release_tx, release_rx) = oneshot::channel();
    let stub = Arc::new(LatchingUsers {
        inner: Arc::clone(&fixture.users),
        first_members: vec![counter_member(0x10), counter_member(0x11)],
        entries: entry_tx,
        release: Mutex::new(Some(release_rx)),
        calls: AtomicUsize::new(0),
        answered: Mutex::new(Vec::new()),
        fail_admitted: false,
    });

    let users: Arc<dyn UserRepository> = stub.clone();
    let stores = Stores {
        events: Arc::clone(&fixture.stores.events),
        users,
        nip05: Arc::clone(&fixture.stores.nip05),
        invites: Arc::clone(&fixture.stores.invites),
        dvm_jobs: Arc::clone(&fixture.stores.dvm_jobs),
        reports: Arc::clone(&fixture.stores.reports),
    };
    let mut context = publishing_context(&fixture);
    context.stores = Arc::new(stores);

    let mut hub = hub_receiver(&fixture.hub);
    let first = tokio::spawn({
        let context = context.clone();
        async move { publish_membership_list(&context).await }
    });
    tokio::time::timeout(Duration::from_secs(5), entry_rx.recv())
        .await
        .expect("the first publish reaches its query")
        .expect("one entry");

    // The users revision moves while the first scan is in flight.
    fixture.users.insert(user(second_set));
    let second = tokio::spawn({
        let context = context.clone();
        async move { publish_membership_list(&context).await }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(100), entry_rx.recv())
            .await
            .is_err(),
        "the second publish cannot reach the query while the first holds the lock"
    );

    release_tx.send(()).expect("the release");
    first.await.expect("the first publish");
    second.await.expect("the second publish");

    assert_eq!(stub.calls(), 2);
    assert_eq!(stub.answered(), vec![2, 1], "A's set, then B's");
    assert_eq!(
        membership_event(&fixture).tags,
        vec![protected_tag(), member_tag(&second_set)],
        "the newest member set is what the slot holds"
    );

    assert_eq!(
        membership_event(&fixture).created_at,
        NOW_SECS + 1,
        "the later publish writes the stored second plus one"
    );
    assert!(next_event(&mut hub).is_ok(), "the first frame");
    assert!(next_event(&mut hub).is_ok(), "the second frame");
    assert!(next_event(&mut hub).is_err(), "exactly two frames");
}

#[tokio::test]
async fn an_admitted_scan_failure_skips_the_publish() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let (entry_tx, _entry_rx) = mpsc::unbounded_channel();
    let stub = Arc::new(LatchingUsers {
        inner: Arc::clone(&fixture.users),
        first_members: Vec::new(),
        entries: entry_tx,
        release: Mutex::new(None),
        calls: AtomicUsize::new(0),
        answered: Mutex::new(Vec::new()),
        fail_admitted: true,
    });
    let stores = Stores {
        events: Arc::clone(&fixture.stores.events),
        users: stub.clone(),
        nip05: Arc::clone(&fixture.stores.nip05),
        invites: Arc::clone(&fixture.stores.invites),
        dvm_jobs: Arc::clone(&fixture.stores.dvm_jobs),
        reports: Arc::clone(&fixture.stores.reports),
    };
    let mut context = publishing_context(&fixture);
    context.stores = Arc::new(stores);
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;

    assert!(
        fixture.events.events().is_empty(),
        "an admitted scan failure publishes no membership list"
    );
    assert!(
        next_event(&mut hub).is_err(),
        "an admitted scan failure broadcasts nothing"
    );
}

#[tokio::test]
async fn a_connected_client_receives_the_full_list() {
    let server = Server::start_with(
        Fixture::new(publish_settings(Some(true), true)),
        relay_keys(),
        fast_config(),
    )
    .await;

    // The seeds sort below the joiner: 30 zero bytes then the index.
    let joiner = public_key(&CLIENT_SECRET).expect("the joiner pubkey");
    let mut seeds = Vec::new();
    for index in 0..9_999u16 {
        let mut bytes = [0u8; 32];
        bytes[30..].copy_from_slice(&index.to_be_bytes());
        let seed = Pubkey::from_byte_array(bytes);
        assert!(seed < joiner, "every seed sorts below the joiner");
        seeds.push(seed);
        server.fixture.users.insert(user(seed));
    }
    server
        .fixture
        .invites
        .create("valid-code", &options(1))
        .await
        .expect("the invite code");

    let (mut client, challenge) = server.connect().await;
    let auth = signed_event(
        &CLIENT_SECRET,
        22_242,
        vec![
            vec!["relay", "wss://relay.example.com"],
            vec!["challenge", challenge.as_str()],
        ],
        "",
        NOW_SECS,
    );
    client
        .send(&format!(
            r#"["AUTH",{}]"#,
            serde_json::to_string(&auth).expect("the auth json")
        ))
        .await;
    assert!(client.expect_frame().await.ends_with(r#"true,""]"#));

    client.send(r#"["REQ","members",{"kinds":[13534]}]"#).await;
    client.read_until_eose().await;

    let join = signed_event(
        &CLIENT_SECRET,
        28_934,
        vec![vec!["claim", "valid-code"]],
        "",
        NOW_SECS,
    );
    client
        .send(&format!(
            r#"["EVENT",{}]"#,
            serde_json::to_string(&join).expect("the join json")
        ))
        .await;

    let frame = loop {
        let frame = client.expect_frame().await;
        if frame.starts_with(r#"["EVENT","members","#) {
            break frame;
        }
    };
    let document: Value = serde_json::from_str(
        frame
            .strip_prefix(r#"["EVENT","members","#)
            .and_then(|rest| rest.strip_suffix(']'))
            .expect("an EVENT frame"),
    )
    .expect("the event json");

    assert_eq!(document["kind"], 13_534);
    assert_eq!(
        document["pubkey"],
        Value::String(
            public_key(&RELAY_SECRET)
                .expect("the relay pubkey")
                .to_string()
        )
    );
    assert_eq!(document["content"], "");
    let tags = document["tags"].as_array().expect("tags");
    assert_eq!(tags.len(), 10_001);
    assert_eq!(tags[0], serde_json::json!(["-"]));

    let mut expected: Vec<String> = seeds.iter().map(ToString::to_string).collect();
    expected.push(joiner.to_string());
    for (index, pubkey) in expected.iter().enumerate() {
        assert_eq!(
            tags[index + 1],
            serde_json::json!(["member", pubkey]),
            "the admitted set ascending"
        );
    }
    assert_eq!(
        tags[10_000],
        serde_json::json!(["member", joiner.to_string()]),
        "the joiner is last"
    );

    let event: Event = serde_json::from_value(document).expect("a wire event");
    nostream_core::crypto::verify_event_signature(&event).expect("the relay's signature verifies");
    assert_eq!(
        server
            .fixture
            .events
            .events()
            .iter()
            .filter(|event| event.kind == Kind(13_534))
            .count(),
        1
    );
}

#[tokio::test]
async fn an_unwritable_store_does_not_fail_the_membership_change() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    fixture
        .invites
        .create("valid-code", &options(1))
        .await
        .expect("the invite code");
    fixture.events.fail_upsert(UpsertFailure::Unavailable);

    let (context, mut sink) = authenticated_socket(&fixture, author());
    let mut hub = hub_receiver(&fixture.hub);
    let event = join_event();

    JoinRequestStrategy
        .execute(&Arc::new(event.clone()), &context)
        .await
        .expect("the join answers");

    assert_eq!(
        frames(&mut sink),
        vec![ok_frame(
            &event,
            true,
            "info: welcome to wss://relay.example.com!"
        )]
    );
    assert!(
        fixture
            .events
            .events()
            .iter()
            .all(|event| event.kind != Kind(13_534))
    );
    assert!(next_event(&mut hub).is_err());
}

#[tokio::test]
async fn a_store_that_did_not_write_is_not_broadcast() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    fixture.users.insert(user(counter_member(0x11)));
    fixture.events.upsert_answers_zero(true);
    let context = publishing_context(&fixture);
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;

    assert!(fixture.events.events().is_empty());
    assert_eq!(
        fixture.events.upserts().len(),
        1,
        "one upsert was attempted"
    );
    assert!(next_event(&mut hub).is_err());
}

#[tokio::test]
async fn a_failed_publish_is_repaired_by_the_next_membership_change() {
    let fixture = Fixture::new(publish_settings(Some(true), true));
    let first = counter_member(0x11);
    let second = counter_member(0x22);
    let third = counter_member(0x33);
    fixture.users.insert(user(first));
    fixture.users.insert(user(second));
    let context = publishing_context(&fixture);
    let relay_pubkey = public_key(&RELAY_SECRET).expect("the relay pubkey");
    let mut hub = hub_receiver(&fixture.hub);

    publish_membership_list(&context).await;
    let published = hub.try_recv().expect("the first frame");
    assert_eq!(
        published.event().tags,
        vec![protected_tag(), member_tag(&first), member_tag(&second)]
    );
    let slot = fixture
        .events
        .find_stored_replaceable(&relay_pubkey, Kind(13_534))
        .await
        .expect("the slot")
        .expect("a stored list");

    fixture
        .users
        .revoke_admission(&second)
        .await
        .expect("the revoke");

    // The revoke's own publish fails: the store answers 0 and writes nothing.
    fixture.events.upsert_answers_zero(true);
    publish_membership_list(&context).await;

    let stale = fixture
        .events
        .find_stored_replaceable(&relay_pubkey, Kind(13_534))
        .await
        .expect("the slot")
        .expect("a stored list");
    assert_eq!(
        stale.event_id, slot.event_id,
        "the failed publish leaves the row unmoved"
    );
    assert_eq!(stale.created_at, slot.created_at);
    assert_eq!(
        membership_event(&fixture).tags,
        vec![protected_tag(), member_tag(&first), member_tag(&second)],
        "the failed publish leaves the revoked key named"
    );
    assert!(
        hub.try_recv().is_err(),
        "a failed publish broadcasts nothing"
    );

    // The failure clears and the next membership change republishes the canonical list.
    fixture.events.upsert_answers_zero(false);
    fixture.users.insert(user(third));
    publish_membership_list(&context).await;

    let repaired = hub.try_recv().expect("the repaired frame");
    assert_eq!(
        repaired.event().tags,
        vec![protected_tag(), member_tag(&first), member_tag(&third)]
    );
    let repaired_slot = fixture
        .events
        .find_stored_replaceable(&relay_pubkey, Kind(13_534))
        .await
        .expect("the slot")
        .expect("a stored list");
    assert_eq!(repaired_slot.event_id, repaired.event().id);
    assert_eq!(
        repaired_slot.created_at,
        NOW_SECS + 1,
        "the repaired slot moves forward"
    );
    assert_eq!(membership_event(&fixture).tags, repaired.event().tags);
    assert!(hub.try_recv().is_err(), "exactly one repaired frame");
}
