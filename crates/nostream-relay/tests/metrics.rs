//! The relay's counters, driven by real frames through the harness (AC1–AC6).
//!
//! Each case reads its reply frame as the synchronisation point and then polls the counter
//! with a 2 s bound: every counter except `connections_total` moves before the frame it
//! answers is queued, but a scheduling delay must not be able to flake a case.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{CLIENT_SECRET, NOW_SECS, Server, fast_config, relay_keys, signed_event};
use nostream_core::Event;
use nostream_relay::metrics::REJECT_LABELS;
use nostream_relay::testing::{Fixture, settings};

/// The relay's own URL in the harness's settings.
const RELAY_URL: &str = "wss://relay.example.com";

async fn start(fixture: Fixture) -> Server {
    Server::start_with(fixture, relay_keys(), fast_config()).await
}

/// The event frame a client sends for one signed event.
fn event_frame(event: &Event) -> String {
    format!(
        r#"["EVENT",{}]"#,
        serde_json::to_string(event).expect("event json")
    )
}

/// The AUTH frame a client sends for one signed kind-22242 event.
fn auth_frame(event: &Event) -> String {
    format!(
        r#"["AUTH",{}]"#,
        serde_json::to_string(event).expect("event json")
    )
}

/// Polls `condition` for at most two seconds, then fails the case.
async fn poll_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);

    while Instant::now() < deadline {
        if condition() {
            return;
        }

        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    panic!("the condition did not hold within two seconds");
}

#[tokio::test]
async fn a_connect_and_disconnect_move_the_connection_counters() {
    let server = start(Fixture::new(settings())).await;
    let metrics = Arc::clone(server.relay.metrics());

    assert_eq!(metrics.connections_total(), 0);
    assert_eq!(server.relay.connection_cap().live_total(), 0);

    let (client, _challenge) = server.connect().await;

    // The NIP-42 challenge is queued inside `Connection::accept`, ahead of the counter's site,
    // so this is the one pair a reply frame cannot order: poll both.
    poll_until(|| {
        metrics.connections_total() == 1 && server.relay.connection_cap().live_total() == 1
    })
    .await;
    assert_eq!(metrics.connections_total(), 1);
    assert_eq!(server.relay.connection_cap().live_total(), 1);

    drop(client);

    poll_until(|| server.relay.connection_cap().live_total() == 0).await;
    assert_eq!(
        metrics.connections_total(),
        1,
        "a client that left still counted once"
    );
}

#[tokio::test]
async fn an_event_counts_its_kind_once() {
    let server = start(Fixture::new(settings())).await;
    let metrics = Arc::clone(server.relay.metrics());
    let (mut client, _challenge) = server.connect().await;

    let first = signed_event(&CLIENT_SECRET, 1, vec![], "first", NOW_SECS);
    let mut tampered = signed_event(&CLIENT_SECRET, 1, vec![], "second", NOW_SECS);
    tampered.content = "tampered".to_owned();
    // A kind-7 event needs an `e` or `a` tag before the handler answers anything but a NOTICE.
    let target = "0".repeat(64);
    let reaction = signed_event(
        &CLIENT_SECRET,
        7,
        vec![vec!["e", target.as_str()]],
        "+",
        NOW_SECS,
    );

    for event in [&first, &tampered, &reaction] {
        client.send(&event_frame(event)).await;

        // The counter moves before validation, so the OK reply is the synchronisation point
        // whatever the verdict is.
        let reply = client.expect_frame().await;
        assert!(
            reply.starts_with(r#"["OK",""#),
            "an EVENT is answered with an OK: {reply}"
        );
    }

    poll_until(|| metrics.events_received(1) == 2 && metrics.events_received(7) == 1).await;
    assert_eq!(metrics.events_received(1), 2);
    assert_eq!(metrics.events_received(7), 1);
    assert_eq!(metrics.event_received_other(), 0);
}

#[tokio::test]
async fn an_auth_reply_is_not_an_accepted_event() {
    let server = start(Fixture::new(settings())).await;
    let metrics = Arc::clone(server.relay.metrics());
    let (mut client, challenge) = server.connect().await;

    let auth = signed_event(
        &CLIENT_SECRET,
        22_242,
        vec![vec!["relay", RELAY_URL], vec!["challenge", &challenge]],
        "",
        NOW_SECS,
    );

    client.send(&auth_frame(&auth)).await;
    let accepted = client.expect_frame().await;
    assert_eq!(
        accepted,
        format!(r#"["OK","{}",true,""]"#, auth.id),
        "send_auth_ok must not move the frame's bytes"
    );

    let stale = signed_event(
        &CLIENT_SECRET,
        22_242,
        vec![vec!["relay", RELAY_URL], vec!["challenge", &challenge]],
        "",
        NOW_SECS - 601,
    );

    client.send(&auth_frame(&stale)).await;
    let refused = client.expect_frame().await;
    assert_eq!(
        refused,
        format!(
            r#"["OK","{}",false,"invalid: created_at is too far from the current time"]"#,
            stale.id
        )
    );

    // Both replies are read, and the carve-out means no counter moves: there is nothing to
    // wait for.
    assert_eq!(metrics.events_accepted(), 0);
    assert_eq!(metrics.events_rejected("invalid"), 0);

    for label in REJECT_LABELS {
        assert_eq!(metrics.events_rejected(label), 0, "{label}");
    }

    // An EVENT is an event: its accepted verdict counts.
    let note = signed_event(&CLIENT_SECRET, 1, vec![], "an event", NOW_SECS);
    client.send(&event_frame(&note)).await;
    let reply = client.expect_frame().await;
    assert_eq!(reply, format!(r#"["OK","{}",true,""]"#, note.id));

    poll_until(|| metrics.events_accepted() == 1).await;
    assert_eq!(metrics.events_accepted(), 1);

    for label in REJECT_LABELS {
        assert_eq!(metrics.events_rejected(label), 0, "{label}");
    }
}

#[tokio::test]
async fn a_rejection_counts_its_reason_label() {
    let server = start(Fixture::new(settings())).await;
    let metrics = Arc::clone(server.relay.metrics());
    let (mut client, _challenge) = server.connect().await;

    // An id that does not match the content.
    let mut tampered = signed_event(&CLIENT_SECRET, 1, vec![], "tampered", NOW_SECS);
    tampered.content = "tampered after signing".to_owned();

    // An `expiration` tag in the past: the bare `event is expired` message.
    let expired = signed_event(
        &CLIENT_SECRET,
        1,
        vec![vec!["expiration", "1000000000"]],
        "",
        NOW_SECS,
    );

    for event in [&tampered, &expired] {
        client.send(&event_frame(event)).await;

        let reply = client.expect_frame().await;
        assert!(
            reply.contains(r#"false,"#),
            "a refusal is an OK with false: {reply}"
        );
    }

    poll_until(|| {
        metrics.events_rejected("invalid") == 1 && metrics.events_rejected("expired") == 1
    })
    .await;
    assert_eq!(metrics.events_rejected("invalid"), 1);
    assert_eq!(metrics.events_rejected("expired"), 1);

    for label in REJECT_LABELS {
        if matches!(label, "invalid" | "expired") {
            continue;
        }

        assert_eq!(metrics.events_rejected(label), 0, "{label}");
    }
}

#[tokio::test]
async fn a_subscription_counts_once_and_leaves_once() {
    let server = start(Fixture::new(settings())).await;
    let metrics = Arc::clone(server.relay.metrics());
    let (mut client, _challenge) = server.connect().await;

    assert_eq!(metrics.subscriptions_active(), 0);

    client.send(r#"["REQ","a",{"kinds":[1]}]"#).await;
    let frames = client.read_until_eose().await;
    assert!(
        frames
            .last()
            .is_some_and(|frame| frame.starts_with(r#"["EOSE","a""#))
    );
    assert_eq!(metrics.subscriptions_active(), 1);

    // A re-REQ under the same id replaces in place and must not add a second subscription.
    // The filter differs because an identical one is refused as a duplicate
    // (`subscribe.rs`'s `can_subscribe`), and this re-REQ has to reach `Connection::subscribe`
    // for the gauge's `insert` to be exercised at all.
    client.send(r#"["REQ","a",{"kinds":[1],"limit":5}]"#).await;
    let frames = client.read_until_eose().await;
    assert!(
        frames
            .last()
            .is_some_and(|frame| frame.starts_with(r#"["EOSE","a""#))
    );
    assert_eq!(metrics.subscriptions_active(), 1);

    client.send(r#"["REQ","b",{"kinds":[1]}]"#).await;
    client.read_until_eose().await;
    assert_eq!(metrics.subscriptions_active(), 2);

    client.send(r#"["CLOSE","a"]"#).await;
    poll_until(|| metrics.subscriptions_active() == 1).await;
    assert_eq!(metrics.subscriptions_active(), 1);

    drop(client);
    poll_until(|| metrics.subscriptions_active() == 0).await;
    assert_eq!(metrics.subscriptions_active(), 0);
}

#[tokio::test]
async fn an_eose_records_one_sample_and_an_abort_records_none() {
    let server = start(Fixture::new(settings())).await;
    let metrics = Arc::clone(server.relay.metrics());
    let (mut client, _challenge) = server.connect().await;

    // The tested clock is frozen, so the sample is zero milliseconds and lands in the first
    // bucket.
    client.send(r#"["REQ","a",{"kinds":[1]}]"#).await;
    let frames = client.read_until_eose().await;
    assert!(
        frames
            .last()
            .is_some_and(|frame| frame.starts_with(r#"["EOSE","a""#))
    );

    poll_until(|| metrics.eose_count() == 1).await;
    assert_eq!(metrics.eose_count(), 1);
    assert_eq!(metrics.eose_bucket("0.01"), 1);
    assert_eq!(metrics.eose_bucket("+Inf"), 1);
    assert_eq!(metrics.eose_sum_seconds(), 0.0);

    // An aborted read sends no EOSE, so it records no sample.
    let fixture = Fixture::new(settings());
    // No permit is ever added: the stored read waits until the CLOSE aborts it.
    let _gate = fixture.events.gate_reads();
    let aborted = start(fixture).await;
    let aborted_metrics = Arc::clone(aborted.relay.metrics());
    let (mut aborted_client, _challenge) = aborted.connect().await;

    aborted_client
        .send(r#"["REQ","blocked",{"kinds":[1]}]"#)
        .await;
    aborted_client.send(r#"["CLOSE","blocked"]"#).await;

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(aborted_metrics.eose_count(), 0);
}
