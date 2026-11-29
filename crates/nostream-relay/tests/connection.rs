//! The per-socket state (R26): the subscription table, the NIP-42 session, the in-flight
//! read flags, and live dispatch over a real socket.
//!
//! Carries the state half of `test/unit/adapters/web-socket-adapter.spec.ts` (60) and
//! `message-handler-factory.spec.ts`'s dispatch ordering (6).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]

mod common;

use std::sync::Arc;

use common::{CLIENT_SECRET, NOW_MS, NOW_SECS, Server, fast_config, relay_keys, signed_event};
use nostream_core::clock::TestClock;
use nostream_core::filter::Filter;
use nostream_core::messages::{AuthMessage, ClientMessage, SubscribeMessage, UnsubscribeMessage};
use nostream_core::{EventId, Pubkey};
use nostream_relay::connection::{Connection, Subscription};
use nostream_relay::sink::FrameSink;
use nostream_relay::testing::{Fixture, settings};

/// A relay carrying the test's signing key, so an accepted event reaches the default path.
async fn start(fixture: Fixture) -> Server {
    Server::start_with(fixture, relay_keys(), fast_config()).await
}

fn connection() -> Arc<Connection> {
    Arc::new(Connection::new(
        "127.0.0.1".to_owned(),
        nostream_core::nip42::Nip42Session::with_challenge("challenge", 0),
        Arc::new(nostream_relay::metrics::RelayMetrics::default()),
    ))
}

// ---------------------------------------------------------------------------------------
// The subscription table
// ---------------------------------------------------------------------------------------

#[test]
fn a_subscription_registers_once_and_an_identical_re_req_is_recognised() {
    let connection = connection();
    let filters = vec![Filter {
        kinds: Some(vec![nostream_core::Kind(1)]),
        ..Default::default()
    }];

    assert!(connection.subscription("s1").is_none());

    connection.subscribe(Subscription {
        id: "s1".to_owned(),
        filters: filters.clone(),
    });

    assert_eq!(connection.subscription_count(), 1);
    assert!(connection.has_identical_subscription("s1", &filters));
    assert!(connection.subscription("s1").is_some());
    assert!(connection.subscription("other").is_none());
}

#[test]
fn unsubscribing_removes_the_entry_and_reports_it() {
    let connection = connection();

    connection.subscribe(Subscription {
        id: "s1".to_owned(),
        filters: Vec::new(),
    });

    let removed = connection.unsubscribe("s1").expect("the subscription");

    assert_eq!(removed.id, "s1");
    assert_eq!(connection.subscription_count(), 0);
    assert!(connection.unsubscribe("s1").is_none());
}

#[test]
fn a_later_subscription_replaces_the_filters_under_the_same_id() {
    let connection = connection();
    let first = vec![Filter {
        kinds: Some(vec![nostream_core::Kind(1)]),
        ..Default::default()
    }];
    let second = vec![Filter {
        kinds: Some(vec![nostream_core::Kind(4)]),
        ..Default::default()
    }];

    connection.subscribe(Subscription {
        id: "s1".to_owned(),
        filters: first,
    });
    connection.subscribe(Subscription {
        id: "s1".to_owned(),
        filters: second.clone(),
    });

    assert_eq!(connection.subscription_count(), 1);
    assert_eq!(
        connection
            .subscription("s1")
            .map(|subscription| subscription.filters),
        Some(second)
    );
}

#[test]
fn matching_subscription_ids_are_returned_in_id_order() {
    let connection = connection();
    let note = signed_event(&CLIENT_SECRET, 1, vec![], "", NOW_SECS);

    connection.subscribe(Subscription {
        id: "note".to_owned(),
        filters: vec![Filter {
            kinds: Some(vec![nostream_core::Kind(1)]),
            ..Default::default()
        }],
    });
    connection.subscribe(Subscription {
        id: "channel".to_owned(),
        filters: vec![Filter {
            kinds: Some(vec![nostream_core::Kind(4)]),
            ..Default::default()
        }],
    });
    connection.subscribe(Subscription {
        id: "everything".to_owned(),
        filters: vec![Filter::default()],
    });

    // The table is keyed by subscription id, so the ids come back sorted.
    assert_eq!(
        connection.matching_subscription_ids(&note),
        vec!["everything".to_owned(), "note".to_owned()]
    );
}

// ---------------------------------------------------------------------------------------
// The NIP-42 session
// ---------------------------------------------------------------------------------------

#[test]
fn a_connection_starts_unauthenticated_with_its_challenge() {
    let connection = connection();

    assert_eq!(connection.challenge(), "challenge");
    assert!(connection.authenticated_pubkeys(NOW_SECS).is_empty());
    assert!(
        !connection
            .authenticated_pubkeys(NOW_SECS)
            .contains(&Pubkey::from_byte_array([7; 32]))
    );
}

#[test]
fn authenticating_records_the_pubkey_in_order_and_refuses_a_replay() {
    let connection = connection();
    let first = Pubkey::from_byte_array([1; 32]);
    let second = Pubkey::from_byte_array([2; 32]);

    assert!(connection.authenticate(first, EventId::from_byte_array([1; 32]), NOW_SECS));
    assert!(connection.authenticate(second, EventId::from_byte_array([2; 32]), NOW_SECS));
    assert!(
        !connection.authenticate(first, EventId::from_byte_array([1; 32]), NOW_SECS),
        "an auth event id is single use"
    );

    assert_eq!(
        connection.authenticated_pubkeys_in_order(NOW_SECS),
        vec![first, second]
    );
    assert!(connection.authenticated_pubkeys(NOW_SECS).contains(&first));
}

// ---------------------------------------------------------------------------------------
// In-flight reads and close (R26)
// ---------------------------------------------------------------------------------------

#[test]
fn a_read_is_in_flight_until_it_ends_and_an_abort_notifies_it() {
    let connection = connection();

    assert!(!connection.read_in_flight("s1"));

    let mut read = connection.begin_read("s1");

    assert!(connection.read_in_flight("s1"));

    connection.abort_read("s1");

    assert!(*read.cancellation().borrow());
    assert!(!connection.read_in_flight("s1"));

    let read = connection.begin_read("s2");
    connection.end_read(read);

    assert!(!connection.read_in_flight("s2"));

    let mut read = connection.begin_read("s3");

    assert!(!*read.cancellation().borrow());
    connection.end_read(read);
}

#[test]
fn a_finished_read_does_not_remove_the_read_that_replaced_it() {
    let connection = connection();

    let mut first = connection.begin_read("s1");
    let mut second = connection.begin_read("s1");

    assert!(
        *first.cancellation().borrow(),
        "the replaced read is told to abort"
    );

    connection.end_read(first);

    assert!(
        connection.read_in_flight("s1"),
        "the replacement is still in flight"
    );
    assert!(
        second.cancellation().has_changed().is_ok(),
        "the replacement's sender is alive"
    );
    assert!(!*second.cancellation().borrow());
}

#[test]
fn close_clears_the_table_the_session_and_the_reads() {
    let connection = connection();
    let pubkey = Pubkey::from_byte_array([1; 32]);

    connection.subscribe(Subscription {
        id: "s1".to_owned(),
        filters: vec![Filter::default()],
    });
    connection.authenticate(pubkey, EventId::from_byte_array([1; 32]), NOW_SECS);
    let mut read = connection.begin_read("s1");

    connection.close();

    assert_eq!(connection.subscription_count(), 0);
    assert!(connection.authenticated_pubkeys(NOW_SECS).is_empty());
    assert!(!connection.read_in_flight("s1"));
    assert!(
        *read.cancellation().borrow(),
        "an in-flight read is aborted"
    );
}

// ---------------------------------------------------------------------------------------
// Live dispatch over a socket (R26)
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn two_overlapping_subscriptions_both_receive_a_live_event() {
    let server = start(Fixture::new(settings())).await;
    let (mut client, _challenge) = server.connect().await;

    client.send(r#"["REQ","wide",{}]"#).await;
    assert_eq!(client.expect_frame().await, r#"["EOSE","wide"]"#);
    client.send(r#"["REQ","notes",{"kinds":[1]}]"#).await;
    assert_eq!(client.expect_frame().await, r#"["EOSE","notes"]"#);

    let event = signed_event(&CLIENT_SECRET, 1, vec![], "live", NOW_SECS);

    client
        .send(&format!(
            r#"["EVENT",{}]"#,
            serde_json::to_string(&event).expect("event json")
        ))
        .await;

    // The author's own OK, then the event on each matching subscription in id order.
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, event.id)
    );
    assert_eq!(
        client.expect_frame().await,
        format!(
            r#"["EVENT","notes",{}]"#,
            serde_json::to_string(&event).expect("event json")
        )
    );
    assert_eq!(
        client.expect_frame().await,
        format!(
            r#"["EVENT","wide",{}]"#,
            serde_json::to_string(&event).expect("event json")
        )
    );
}

#[tokio::test]
async fn a_non_matching_subscription_receives_nothing() {
    let server = start(Fixture::new(settings())).await;
    let (mut client, _challenge) = server.connect().await;

    client.send(r#"["REQ","channels",{"kinds":[4]}]"#).await;
    assert_eq!(client.expect_frame().await, r#"["EOSE","channels"]"#);

    let event = signed_event(&CLIENT_SECRET, 1, vec![], "not a channel", NOW_SECS);

    client
        .send(&format!(
            r#"["EVENT",{}]"#,
            serde_json::to_string(&event).expect("event json")
        ))
        .await;

    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, event.id)
    );

    // A REQ proves the socket is still serving after the live dispatch produced no frame.
    client.send(r#"["REQ","probe",{"kinds":[1]}]"#).await;
    let frames = client.read_until_eose().await;

    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_eq!(
        frames[0],
        format!(
            r#"["EVENT","probe",{}]"#,
            serde_json::to_string(&event).expect("event json")
        )
    );
    assert_eq!(frames[1], r#"["EOSE","probe"]"#);
}

#[tokio::test]
async fn a_re_req_replaces_the_filters_so_only_the_new_set_receives() {
    let server = start(Fixture::new(settings())).await;
    let (mut client, _challenge) = server.connect().await;

    client.send(r#"["REQ","s1",{"kinds":[4]}]"#).await;
    assert_eq!(client.expect_frame().await, r#"["EOSE","s1"]"#);
    client.send(r#"["REQ","s1",{"kinds":[1]}]"#).await;
    assert_eq!(client.expect_frame().await, r#"["EOSE","s1"]"#);

    let event = signed_event(&CLIENT_SECRET, 1, vec![], "replaced", NOW_SECS);

    client
        .send(&format!(
            r#"["EVENT",{}]"#,
            serde_json::to_string(&event).expect("event json")
        ))
        .await;

    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, event.id)
    );
    assert_eq!(
        client.expect_frame().await,
        format!(
            r#"["EVENT","s1",{}]"#,
            serde_json::to_string(&event).expect("event json")
        )
    );
}

#[tokio::test]
async fn a_close_leaves_the_other_subscriptions_untouched() {
    let server = start(Fixture::new(settings())).await;
    let (mut client, _challenge) = server.connect().await;

    client.send(r#"["REQ","a",{"kinds":[1]}]"#).await;
    assert_eq!(client.expect_frame().await, r#"["EOSE","a"]"#);
    client.send(r#"["REQ","b",{"kinds":[1]}]"#).await;
    assert_eq!(client.expect_frame().await, r#"["EOSE","b"]"#);

    client.send(r#"["CLOSE","a"]"#).await;

    let event = signed_event(&CLIENT_SECRET, 1, vec![], "half", NOW_SECS);

    client
        .send(&format!(
            r#"["EVENT",{}]"#,
            serde_json::to_string(&event).expect("event json")
        ))
        .await;

    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, event.id)
    );
    assert_eq!(
        client.expect_frame().await,
        format!(
            r#"["EVENT","b",{}]"#,
            serde_json::to_string(&event).expect("event json")
        )
    );
}

#[tokio::test]
async fn closing_the_socket_aborts_an_in_flight_read() {
    // A gated read holds inside the repository until a permit is released, which is the
    // window a socket close lands in.
    let fixture = Fixture::new(settings());
    let gate = fixture.events.gate_reads();
    fixture
        .seed_event(signed_event(&CLIENT_SECRET, 1, vec![], "stored", NOW_SECS))
        .await;

    // The queue's bound plays no part here: the frames are a few hundred bytes.
    let (sink, mut frames) = FrameSink::channel(1024 * 1024, None);
    let connection = Arc::new(Connection::new(
        "127.0.0.1".to_owned(),
        nostream_core::nip42::Nip42Session::with_challenge("challenge", 0),
        Arc::new(nostream_relay::metrics::RelayMetrics::default()),
    ));
    let context = Arc::new(fixture.context(
        Arc::new(TestClock::new(NOW_MS)),
        relay_keys(),
        Arc::clone(&connection),
        sink,
    ));

    let reading = tokio::spawn({
        let context = Arc::clone(&context);

        async move {
            let continuation = nostream_relay::handlers::subscribe::begin(
                SubscribeMessage {
                    subscription_id: "s1".to_owned(),
                    filters: vec![Filter {
                        kinds: Some(vec![nostream_core::Kind(1)]),
                        ..Default::default()
                    }],
                },
                &context,
            )
            .expect("the REQ registers its subscription");

            continuation.await;
        }
    });

    // Let the handler register the subscription and reach the gated read.
    for _ in 0..100 {
        if connection.read_in_flight("s1") {
            break;
        }

        tokio::task::yield_now().await;
    }

    assert!(connection.read_in_flight("s1"), "the read is in flight");

    connection.close();
    gate.add_permits(1);
    reading
        .await
        .expect("the handler finishes once the read is released");

    assert!(
        frames.try_recv().is_err(),
        "a closed socket's read sends no frame"
    );
    assert_eq!(connection.subscription_count(), 0);
}

/// Starts a read that streams a public and then a restricted event, with the AUTH recorded
/// between the two when `authenticate_mid_read` is set, and returns the frames it produced.
///
/// The gate releases one record at a time, so the AUTH lands after the first record has been
/// judged and before the second one is.
async fn restricted_read_with(authenticate_mid_read: bool) -> Vec<String> {
    // Restricted reads on: they are the gate this test exercises. The zero session TTL these
    // settings carry plays no part — the connection below is built with its own.
    let mut configured = settings();
    configured.nip42 = Some(nostream_relay::testing::nip42_settings());

    let fixture = Fixture::new(configured);
    let gate = fixture.events.gate_reads_per_item();
    fixture
        .seed_event(signed_event(&CLIENT_SECRET, 1, vec![], "public", NOW_SECS))
        .await;
    fixture
        .seed_event(signed_event(
            &CLIENT_SECRET,
            4,
            vec![],
            "encrypted",
            NOW_SECS,
        ))
        .await;

    let (sink, mut frames) = FrameSink::channel(1024 * 1024, None);
    // The session outlives the read: this connection is built directly rather than by
    // `Connection::accept`, so the TTL is the one named here and the settings' expiry (a
    // zero TTL) plays no part.
    let connection = Arc::new(Connection::new(
        "127.0.0.1".to_owned(),
        nostream_core::nip42::Nip42Session::with_challenge("challenge", 3_600),
        Arc::new(nostream_relay::metrics::RelayMetrics::default()),
    ));
    let context = Arc::new(fixture.context(
        Arc::new(TestClock::new(NOW_MS)),
        relay_keys(),
        Arc::clone(&connection),
        sink,
    ));

    let reading = tokio::spawn({
        let context = Arc::clone(&context);

        async move {
            let continuation = nostream_relay::handlers::subscribe::begin(
                SubscribeMessage {
                    subscription_id: "restricted".to_owned(),
                    // A filter that names no kind is accepted while unauthenticated; the
                    // stream can still carry a restricted event, which the per-event guard is
                    // what withholds.
                    filters: vec![Filter::default()],
                },
                &context,
            )
            .expect("the REQ registers its subscription");

            continuation.await;
        }
    });

    for _ in 0..100 {
        if connection.read_in_flight("restricted") {
            break;
        }

        tokio::task::yield_now().await;
    }

    assert!(
        connection.read_in_flight("restricted"),
        "the read is in flight"
    );

    // The public record passes while the client is unauthenticated.
    gate.add_permits(1);

    let mut collected = Vec::new();
    for _ in 0..100 {
        if let Ok(frame) = frames.try_recv() {
            collected.push(frame);
            break;
        }

        tokio::task::yield_now().await;
    }

    assert_eq!(
        collected.len(),
        1,
        "the public record arrived: {collected:?}"
    );

    // The AUTH lands between the two records: the guard the read uses next is built after it,
    // as the capture's is (`createReadAuthorizationGuard(settings, () => getAuthenticatedPubkeys())`).
    if authenticate_mid_read {
        let now = i64::try_from(NOW_MS / 1_000).expect("seconds");
        let pubkey = nostream_core::crypto::public_key(&CLIENT_SECRET).expect("a pubkey");

        assert!(
            connection.authenticate(
                pubkey,
                nostream_core::event::EventId::from_byte_array([1; 32]),
                now,
            ),
            "the AUTH is recorded"
        );
    }

    gate.add_permits(1);
    reading.await.expect("the read finishes");
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    while let Ok(frame) = frames.try_recv() {
        collected.push(frame);
    }

    collected
}

#[tokio::test]
async fn a_restricted_read_is_judged_against_the_authenticated_set_at_each_event() {
    // No AUTH: the public record arrives and the restricted one is withheld, which is what
    // NIP-67's `auth` hint reports (`67.md` §"Specification").
    let withheld = restricted_read_with(false).await;

    assert_eq!(withheld.len(), 2, "{withheld:?}");
    assert!(withheld[0].starts_with(r#"["EVENT","restricted","#));
    assert!(withheld[0].contains("public"));
    assert_eq!(withheld[1], r#"["EOSE","restricted",["auth"]]"#);

    // AUTH between the two records: the second one is delivered, which a guard built once per
    // read could not do. Nothing was withheld, and the read carries no limit, so the `EOSE`
    // keeps its two-element form.
    let authenticated = restricted_read_with(true).await;

    assert_eq!(authenticated.len(), 3, "{authenticated:?}");
    assert!(authenticated[0].starts_with(r#"["EVENT","restricted","#));
    assert!(authenticated[0].contains("public"));
    assert!(authenticated[1].starts_with(r#"["EVENT","restricted","#));
    assert!(authenticated[1].contains("encrypted"));
    assert_eq!(authenticated[2], r#"["EOSE","restricted"]"#);
}

// ---------------------------------------------------------------------------------------
// Expiry on the stored read (NIP-40)
// ---------------------------------------------------------------------------------------

/// How far the clock moves between the two records: past the second one's expiration
/// (`NOW_SECS + 5`) and not onto the inclusive instant, which the boundary test pins.
const EXPIRY_ADVANCE_MS: u64 = 10_000;

/// The gate releases one record at a time, so the clock moves after the first record has been
/// judged and before the second one is — the same instrument the mid-read `AUTH` test uses.
#[tokio::test]
async fn an_event_that_expires_while_earlier_records_are_still_being_read_is_not_delivered() {
    let fixture = Fixture::new(settings());
    let gate = fixture.events.gate_reads_per_item();

    // The first record's expiration is an hour ahead, so it is unexpired at both instants this
    // test reaches: a read of milliseconds where seconds belong would withhold it too.
    let first_expiration = (NOW_SECS + 3_600).to_string();
    let second_expiration = (NOW_SECS + 5).to_string();
    let first = signed_event(
        &CLIENT_SECRET,
        1,
        vec![vec!["expiration", first_expiration.as_str()]],
        "first",
        NOW_SECS,
    );
    let second = signed_event(
        &CLIENT_SECRET,
        1,
        vec![vec!["expiration", second_expiration.as_str()]],
        "second",
        NOW_SECS,
    );
    // Seeding takes the event by value, so each frame is attributed by the id read here.
    let first_id = first.id.to_string();
    let second_id = second.id.to_string();

    fixture.seed_event(first).await;
    fixture.seed_event(second).await;

    let (sink, mut frames) = FrameSink::channel(1024 * 1024, None);
    let connection = connection();
    let clock = Arc::new(TestClock::new(NOW_MS));
    let context =
        Arc::new(fixture.context(clock.clone(), relay_keys(), Arc::clone(&connection), sink));

    let reading = tokio::spawn({
        let context = Arc::clone(&context);

        async move {
            let continuation = nostream_relay::handlers::subscribe::begin(
                SubscribeMessage {
                    subscription_id: "expiry".to_owned(),
                    filters: vec![Filter::default()],
                },
                &context,
            )
            .expect("the REQ registers its subscription");

            continuation.await;
        }
    });

    for _ in 0..100 {
        if connection.read_in_flight("expiry") {
            break;
        }

        tokio::task::yield_now().await;
    }

    assert!(connection.read_in_flight("expiry"), "the read is in flight");

    // The first record passes while the clock is still at `NOW_SECS`, below both expirations.
    gate.add_permits(1);

    let mut collected = Vec::new();
    for _ in 0..100 {
        if let Ok(frame) = frames.try_recv() {
            collected.push(frame);
            break;
        }

        tokio::task::yield_now().await;
    }

    assert_eq!(
        collected.len(),
        1,
        "the first record arrived: {collected:?}"
    );
    assert!(
        collected[0].starts_with(r#"["EVENT","expiry","#) && collected[0].contains(&first_id),
        "the first record's frame: {}",
        collected[0]
    );

    // The clock moves past the second record's expiration before the only permit that lets that
    // record reach the expiry check, so the check runs after the move by construction.
    clock.advance(EXPIRY_ADVANCE_MS);
    gate.add_permits(1);
    reading.await.expect("the read finishes");

    while let Ok(frame) = frames.try_recv() {
        collected.push(frame);
    }

    assert_eq!(collected.len(), 2, "{collected:?}");
    assert!(
        collected[0].starts_with(r#"["EVENT","expiry","#) && collected[0].contains(&first_id),
        "the first record's frame: {}",
        collected[0]
    );
    assert_eq!(collected[1], r#"["EOSE","expiry"]"#);
    assert!(
        !collected.iter().any(|frame| frame.contains(&second_id)),
        "the record that expired during the read was delivered: {collected:?}"
    );
}

#[tokio::test]
async fn an_event_expired_when_the_read_starts_is_not_delivered() {
    // No gate: the clock never moves here, so the subject is the comparison, not the interleave.
    // An expiration exactly at the instant the read starts is expired (`expiration <= now`,
    // `expiration.rs:52`), which a per-record read comparing strictly would deliver.
    let fixture = Fixture::new(settings());
    let expired_at = NOW_SECS.to_string();
    let kept = signed_event(&CLIENT_SECRET, 1, vec![], "kept", NOW_SECS);
    let expired = signed_event(
        &CLIENT_SECRET,
        1,
        vec![vec!["expiration", expired_at.as_str()]],
        "expired",
        NOW_SECS,
    );
    let kept_id = kept.id.to_string();
    let expired_id = expired.id.to_string();

    fixture.seed_event(kept).await;
    fixture.seed_event(expired).await;

    let (sink, mut frames) = FrameSink::channel(1024 * 1024, None);
    let connection = connection();
    let context = Arc::new(fixture.context(
        Arc::new(TestClock::new(NOW_MS)),
        relay_keys(),
        Arc::clone(&connection),
        sink,
    ));

    nostream_relay::handlers::subscribe::begin(
        SubscribeMessage {
            subscription_id: "boundary".to_owned(),
            filters: vec![Filter::default()],
        },
        &context,
    )
    .expect("the REQ registers its subscription")
    .await;

    let mut collected = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        collected.push(frame);
    }

    assert_eq!(collected.len(), 2, "{collected:?}");
    assert!(
        collected[0].starts_with(r#"["EVENT","boundary","#) && collected[0].contains(&kept_id),
        "the unexpired record's frame: {}",
        collected[0]
    );
    assert_eq!(collected[1], r#"["EOSE","boundary"]"#);
    assert!(
        !collected.iter().any(|frame| frame.contains(&expired_id)),
        "the record expired at the read's start was delivered: {collected:?}"
    );
}

// ---------------------------------------------------------------------------------------
// Handler dispatch order
// ---------------------------------------------------------------------------------------

/// A message's prefix has run by the time `begin` returns, before its continuation is polled.
///
/// No scheduler is involved: every assertion sits between two synchronous calls on this task,
/// so `Connection` either holds the registration or it does not.
#[tokio::test]
async fn a_handler_prefix_runs_before_its_continuation_is_polled() {
    let fixture = Fixture::new(settings());
    let connection = connection();
    let (sink, mut frames) = FrameSink::channel(1024 * 1024, None);
    let context = Arc::new(fixture.context(
        Arc::new(TestClock::new(NOW_MS)),
        relay_keys(),
        Arc::clone(&connection),
        sink,
    ));

    let continuation = nostream_relay::handlers::begin(
        ClientMessage::Subscribe(SubscribeMessage {
            subscription_id: "s1".to_owned(),
            filters: vec![Filter {
                kinds: Some(vec![nostream_core::Kind(1)]),
                ..Default::default()
            }],
        }),
        &context,
    );

    // Nothing above was awaited and nothing was polled, yet the REQ has registered.
    assert!(continuation.is_some(), "the REQ has a continuation");
    assert!(connection.read_in_flight("s1"));
    assert!(connection.subscription("s1").is_some());

    // Dropped unpolled: the registration is the whole of what this test needs from it.
    drop(continuation);

    assert!(
        nostream_relay::handlers::begin(
            ClientMessage::Unsubscribe(UnsubscribeMessage {
                subscription_id: "s1".to_owned(),
            }),
            &context,
        )
        .is_none(),
        "a CLOSE completes inside its prefix"
    );
    assert!(!connection.read_in_flight("s1"));
    assert!(connection.subscription("s1").is_none());

    let event = signed_event(
        &CLIENT_SECRET,
        22_242,
        vec![
            vec!["relay", "wss://relay.example.com"],
            vec!["challenge", "challenge"],
        ],
        "",
        NOW_SECS,
    );

    assert!(
        nostream_relay::handlers::begin(ClientMessage::Auth(AuthMessage { event }), &context)
            .is_none(),
        "an AUTH completes inside its prefix"
    );

    // The OK is already in the sink, so the AUTH's frame was written on this task.
    let ok = frames.try_recv().expect("the AUTH's OK frame");

    assert!(
        ok.starts_with(r#"["OK","#) && ok.ends_with(r#"true,""]"#),
        "{ok}"
    );
}
