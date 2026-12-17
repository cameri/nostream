//! The membership-list reconciler: one tick republishes a list a keyless writer left stale, an
//! unchanged list writes and broadcasts nothing, the gate-off tick writes nothing, and the
//! loop's first tick waits one interval.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use chrono::DateTime;
use tokio::sync::broadcast;

use nostream_config::Settings;
use nostream_core::clock::TestClock;
use nostream_core::lifecycle::ShutdownState;
use nostream_core::nip43::build_membership_list_event;
use nostream_core::{Kind, Pubkey};
use nostream_relay::PublishedEvent;
use nostream_relay::nip43_membership::MembershipListPublisher;
use nostream_relay::relay_key::RelayKeySource;
use nostream_services::testing;
use nostream_services::workers::membership_list::{
    MEMBERSHIP_LIST_RECONCILE_INTERVAL_MS, MembershipListWorker,
};
use nostream_storage::repositories::{
    EventRecord, EventRepository, ReconciliationItem, UserRepository,
};

const NOW_MS: u64 = 1_700_000_000_000;
const NOW_SECS: i64 = 1_700_000_000;
const RELAY_URL: &str = "wss://relay.example.com";

struct Fixture {
    settings: Arc<Settings>,
    clock: Arc<TestClock>,
    events: Arc<testing::InMemoryEventRepository>,
    users: Arc<testing::InMemoryUserRepository>,
    keys: Arc<RelayKeySource>,
    hub: broadcast::Sender<Arc<PublishedEvent>>,
    receiver: broadcast::Receiver<Arc<PublishedEvent>>,
    relay_pubkey: Pubkey,
    secret_key: [u8; 32],
}

fn fixture(gate: Option<bool>, enabled: bool) -> Fixture {
    let mut settings = testing::settings();
    let mut nip43 = nostream_relay::testing::nip43_settings();
    nip43.enabled = enabled;
    nip43.publish_membership_list = gate;
    settings.nip43 = Some(nip43);

    let keys = Arc::new(RelayKeySource::from_values(Some("01".repeat(32)), None));
    let relay = keys.resolve(RELAY_URL).expect("the relay key");
    let (hub, receiver) = broadcast::channel(8);

    Fixture {
        settings: Arc::new(settings),
        clock: Arc::new(TestClock::new(NOW_MS)),
        events: testing::InMemoryEventRepository::new(),
        users: testing::InMemoryUserRepository::new(),
        keys,
        hub,
        receiver,
        relay_pubkey: relay.public_key,
        secret_key: relay.secret_key,
    }
}

impl Fixture {
    fn publisher(&self) -> MembershipListPublisher {
        MembershipListPublisher::new(
            Arc::clone(&self.settings),
            Arc::clone(&self.clock) as Arc<dyn nostream_core::clock::Clock>,
            Arc::clone(&self.events) as Arc<dyn EventRepository>,
            Arc::clone(&self.users) as Arc<dyn UserRepository>,
            Arc::clone(&self.keys),
            self.hub.clone(),
        )
    }
}

/// Writes the kind-13534 list `members` as a relay-signed row at the frozen second.
async fn seed(fixture: &Fixture, members: &[Pubkey]) {
    let event = build_membership_list_event(&fixture.secret_key, members, NOW_SECS)
        .expect("the seeded list");
    EventRepository::create(fixture.events.as_ref(), &EventRecord::from_event(&event))
        .await
        .expect("the seeded row");
}

async fn slot(fixture: &Fixture) -> Option<ReconciliationItem> {
    EventRepository::find_stored_replaceable(
        fixture.events.as_ref(),
        &fixture.relay_pubkey,
        Kind(13_534),
    )
    .await
    .expect("the slot")
}

async fn admit(fixture: &Fixture, pubkey: &Pubkey) {
    UserRepository::admit_user(
        fixture.users.as_ref(),
        pubkey,
        DateTime::from_timestamp(NOW_SECS, 0).expect("a date"),
    )
    .await
    .expect("the admission");
}

/// Spawns the loop at the interval and returns its task and the drain flag.
fn start(
    fixture: &Fixture,
    interval: Duration,
) -> (
    Arc<MembershipListWorker>,
    ShutdownState,
    tokio::task::JoinHandle<Result<(), nostream_services::ServicesError>>,
) {
    let worker = Arc::new(MembershipListWorker::new(fixture.publisher(), interval));
    let shutdown = ShutdownState::new();
    let task = tokio::spawn(Arc::clone(&worker).run(shutdown.clone()));

    (worker, shutdown, task)
}

#[tokio::test]
async fn a_tick_republishes_a_list_that_names_a_revoked_key() {
    let mut fixture = fixture(Some(true), true);
    let admitted = testing::pubkey(0x44);
    let revoked = testing::pubkey(0x55);
    admit(&fixture, &admitted).await;
    seed(&fixture, &[admitted, revoked]).await;
    let seeded = slot(&fixture).await.expect("the seeded slot");

    let (_worker, shutdown, task) = start(&fixture, Duration::from_millis(10));

    let moved = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if slot(&fixture)
                .await
                .is_some_and(|item| item.event_id != seeded.event_id)
            {
                return;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(moved.is_ok(), "a tick publishes within the bounded wait");

    let republished = slot(&fixture).await.expect("the republished slot");
    assert_eq!(republished.created_at, NOW_SECS + 1);
    let stored = EventRepository::find_stored(fixture.events.as_ref(), &republished.event_id)
        .await
        .expect("the row")
        .expect("a row");
    assert_eq!(
        stored.event.tags,
        vec![
            vec!["-".to_owned()],
            vec!["member".to_owned(), admitted.to_string()]
        ],
        "the revoked key is gone and the list is the builder's canonical sequence"
    );

    let frame = tokio::time::timeout(Duration::from_secs(1), fixture.receiver.recv())
        .await
        .expect("a frame within the bounded wait")
        .expect("the frame");
    assert_eq!(frame.event().id, republished.event_id);
    assert_eq!(frame.event().tags, stored.event.tags);

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the worker stops");
}

#[tokio::test]
async fn a_tick_with_an_unchanged_list_writes_and_broadcasts_nothing() {
    let mut fixture = fixture(Some(true), true);
    let admitted = testing::pubkey(0x44);
    admit(&fixture, &admitted).await;
    seed(&fixture, &[admitted]).await;
    let seeded = slot(&fixture).await.expect("the seeded slot");

    let (_worker, shutdown, task) = start(&fixture, Duration::from_millis(10));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let unchanged = slot(&fixture).await.expect("the seeded slot");
    assert_eq!(unchanged.event_id, seeded.event_id);
    assert_eq!(unchanged.created_at, seeded.created_at);
    assert_eq!(fixture.events.events().len(), 1, "no row is written");
    assert!(matches!(
        fixture.receiver.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the worker stops");
}

#[tokio::test]
async fn a_tick_with_the_gate_off_writes_nothing() {
    for (gate, enabled) in [(Some(false), true), (Some(true), false)] {
        let mut fixture = fixture(gate, enabled);
        let admitted = testing::pubkey(0x44);
        let revoked = testing::pubkey(0x55);
        admit(&fixture, &admitted).await;
        seed(&fixture, &[admitted, revoked]).await;
        let seeded = slot(&fixture).await.expect("the seeded slot");

        let (_worker, shutdown, task) = start(&fixture, Duration::from_millis(10));
        tokio::time::sleep(Duration::from_millis(100)).await;

        let unchanged = slot(&fixture).await.expect("the seeded slot");
        assert_eq!(unchanged.event_id, seeded.event_id);
        assert_eq!(unchanged.created_at, seeded.created_at);
        assert_eq!(fixture.events.events().len(), 1, "no row is written");
        assert!(matches!(
            fixture.receiver.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        shutdown.begin_draining();
        let _ = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("the worker stops");
    }
}

#[tokio::test]
async fn the_first_tick_waits_one_interval() {
    let mut fixture = fixture(Some(true), true);
    let admitted = testing::pubkey(0x44);
    let revoked = testing::pubkey(0x55);
    admit(&fixture, &admitted).await;
    seed(&fixture, &[admitted, revoked]).await;
    let seeded = slot(&fixture).await.expect("the seeded slot");

    let (_worker, shutdown, task) = start(
        &fixture,
        Duration::from_millis(MEMBERSHIP_LIST_RECONCILE_INTERVAL_MS),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;

    let unchanged = slot(&fixture).await.expect("the seeded slot");
    assert_eq!(unchanged.event_id, seeded.event_id, "no boot publish");
    assert!(matches!(
        fixture.receiver.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the worker stops");
}

#[tokio::test]
async fn an_unchanged_revision_tick_does_not_rescan_and_a_user_change_republishes() {
    let mut fixture = fixture(Some(true), true);
    let admitted = testing::pubkey(0x44);
    let revoked = testing::pubkey(0x55);
    admit(&fixture, &admitted).await;
    seed(&fixture, &[admitted]).await;
    let seeded = slot(&fixture).await.expect("the seeded slot");

    let (_worker, shutdown, task) = start(&fixture, Duration::from_millis(10));

    let first_scan = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if !fixture.users.admitted_queries().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(first_scan.is_ok(), "the first tick scans once");
    assert_eq!(fixture.users.admitted_queries(), vec![10_001]);

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        fixture.users.admitted_queries(),
        vec![10_001],
        "unchanged-revision ticks do not re-read the users rows"
    );
    let unchanged = slot(&fixture).await.expect("the slot");
    assert_eq!(unchanged.event_id, seeded.event_id);
    assert!(matches!(
        fixture.receiver.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    admit(&fixture, &revoked).await;
    let moved = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if slot(&fixture)
                .await
                .is_some_and(|item| item.event_id != seeded.event_id)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        moved.is_ok(),
        "the changed user set is published within the bounded wait"
    );
    assert_eq!(
        fixture.users.admitted_queries(),
        vec![10_001, 10_001],
        "the user change caused one new scan"
    );

    let published = slot(&fixture).await.expect("the slot");
    assert_eq!(published.created_at, NOW_SECS + 1);
    let stored = EventRepository::find_stored(fixture.events.as_ref(), &published.event_id)
        .await
        .expect("the row")
        .expect("a row");
    assert_eq!(
        stored.event.tags,
        vec![
            vec!["-".to_owned()],
            vec!["member".to_owned(), admitted.to_string()],
            vec!["member".to_owned(), revoked.to_string()],
        ]
    );
    let frame = tokio::time::timeout(Duration::from_secs(1), fixture.receiver.recv())
        .await
        .expect("a frame within the bounded wait")
        .expect("the frame");
    assert_eq!(frame.event().id, published.event_id);

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the worker stops");
}

#[tokio::test]
async fn a_changed_stored_list_is_republished_while_the_revision_holds() {
    let mut fixture = fixture(Some(true), true);
    let admitted = testing::pubkey(0x44);
    let foreign = testing::pubkey(0x55);
    admit(&fixture, &admitted).await;
    seed(&fixture, &[admitted]).await;

    let (_worker, shutdown, task) = start(&fixture, Duration::from_millis(10));

    let first_scan = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if !fixture.users.admitted_queries().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(first_scan.is_ok(), "the first tick scans once");

    // Replace the stored list with one naming a key the admitted set does not, while leaving
    // the users rows untouched so the revision holds.
    let foreign_event =
        build_membership_list_event(&fixture.secret_key, &[admitted, foreign], NOW_SECS + 1)
            .expect("the foreign list");
    EventRepository::create(
        fixture.events.as_ref(),
        &EventRecord::from_event(&foreign_event),
    )
    .await
    .expect("the foreign row");
    let foreign_slot = slot(&fixture).await.expect("the foreign slot");
    assert_eq!(foreign_slot.created_at, NOW_SECS + 1);

    let repaired = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(item) = slot(&fixture).await
                && item.created_at > foreign_slot.created_at
            {
                return item;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the stored list is repaired within the bounded wait");
    assert_eq!(repaired.created_at, NOW_SECS + 2);
    assert_eq!(
        fixture.users.admitted_queries(),
        vec![10_001],
        "the stored-list repair used the cached admitted set, not a new scan"
    );
    let stored = EventRepository::find_stored(fixture.events.as_ref(), &repaired.event_id)
        .await
        .expect("the row")
        .expect("a row");
    assert_eq!(
        stored.event.tags,
        vec![
            vec!["-".to_owned()],
            vec!["member".to_owned(), admitted.to_string()],
        ]
    );
    let frame = tokio::time::timeout(Duration::from_secs(1), fixture.receiver.recv())
        .await
        .expect("a frame within the bounded wait")
        .expect("the frame");
    assert_eq!(frame.event().id, repaired.event_id);

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the worker stops");
}

#[tokio::test]
async fn a_deleted_stored_list_is_republished_while_the_revision_holds() {
    let mut fixture = fixture(Some(true), true);
    let admitted = testing::pubkey(0x44);
    admit(&fixture, &admitted).await;
    seed(&fixture, &[admitted]).await;
    let seeded = slot(&fixture).await.expect("the seeded slot");

    let (_worker, shutdown, task) = start(&fixture, Duration::from_millis(10));

    let first_scan = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if !fixture.users.admitted_queries().is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(first_scan.is_ok(), "the first tick scans once");

    assert_eq!(
        fixture
            .events
            .delete_by_pubkey_and_ids(&fixture.relay_pubkey, &[seeded.event_id])
            .await
            .expect("the soft delete"),
        1
    );

    let repaired = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(item) = slot(&fixture).await
                && item.event_id != seeded.event_id
            {
                return item;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the deleted list is republished within the bounded wait");
    assert_eq!(repaired.created_at, NOW_SECS + 1);
    assert_eq!(
        fixture.users.admitted_queries(),
        vec![10_001],
        "the deleted-list repair used the cached admitted set, not a new scan"
    );
    let stored = EventRepository::find_stored(fixture.events.as_ref(), &repaired.event_id)
        .await
        .expect("the row")
        .expect("a row");
    assert_eq!(stored.deleted_at, None, "the new row is live");
    assert_eq!(
        stored.event.tags,
        vec![
            vec!["-".to_owned()],
            vec!["member".to_owned(), admitted.to_string()],
        ]
    );
    let frame = tokio::time::timeout(Duration::from_secs(1), fixture.receiver.recv())
        .await
        .expect("a frame within the bounded wait")
        .expect("the frame");
    assert_eq!(frame.event().id, repaired.event_id);

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the worker stops");
}

#[tokio::test]
async fn the_worker_stops_on_the_drain() {
    let fixture = fixture(Some(true), true);
    let (_worker, shutdown, task) = start(
        &fixture,
        Duration::from_millis(MEMBERSHIP_LIST_RECONCILE_INTERVAL_MS),
    );

    shutdown.begin_draining();

    let stopped = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the loop returns on the drain")
        .expect("the task joins");
    assert!(stopped.is_ok());
}
