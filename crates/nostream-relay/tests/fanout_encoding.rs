//! One encode per live publish (ADR 0034, D49–D50).
//!
//! The counter is process-wide, so this is a target of its own: a shared binary's other
//! publishing tests would move it. It counts `EncodedEventBody::encode`, which live dispatch
//! reaches through `PublishedEvent::body`; a stored read encodes through
//! `RelayMessage::to_text` and never moves it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{CLIENT_SECRET, Client, NOW_SECS, Server, fast_config, relay_keys, signed_event};
use nostream_core::Event;
use nostream_relay::testing::{Fixture, encoded_event_bodies, settings};

/// Long enough for a connection task to take the hub event a publish queued.
const DISPATCH_GRACE: Duration = Duration::from_millis(100);

/// Both tests in this target publish, and the encode counter is process-wide, so they take
/// this lock for their whole body rather than counting each other's encodes.
static PUBLISH_COUNT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A relay over `fixture` with the test's relay key, so an accepted event is signed and stored.
async fn start(fixture: Fixture) -> Server {
    Server::start_with(fixture, relay_keys(), fast_config()).await
}

#[tokio::test]
async fn one_publish_is_encoded_once_however_many_subscriptions_receive_it() {
    let _count_lock = PUBLISH_COUNT_LOCK.lock().await;
    // No matching subscription: the publish is stored and answered, and nothing is encoded.
    let server = start(Fixture::new(settings())).await;
    let (mut author, _challenge) = server.connect().await;
    author.send(r#"["REQ","other",{"kinds":[4]}]"#).await;
    assert_eq!(author.expect_frame().await, r#"["EOSE","other"]"#);

    let before = encoded_event_bodies();
    publish(&mut author, "nobody matches").await;
    tokio::time::sleep(DISPATCH_GRACE).await;
    assert_eq!(
        encoded_event_bodies() - before,
        0,
        "a publish no subscription matches costs no encode"
    );

    // The socket is still serving, and the grace above bought the fan-out its turn.
    author.send(r#"["REQ","probe",{"kinds":[4]}]"#).await;
    assert_eq!(author.expect_frame().await, r#"["EOSE","probe"]"#);

    // One socket, two overlapping subscriptions: two frames from one body.
    let server = start(Fixture::new(settings())).await;
    let (mut reader, _challenge) = server.connect().await;
    reader.send(r#"["REQ","wide",{}]"#).await;
    assert_eq!(reader.expect_frame().await, r#"["EOSE","wide"]"#);
    reader.send(r#"["REQ","notes",{"kinds":[1]}]"#).await;
    assert_eq!(reader.expect_frame().await, r#"["EOSE","notes"]"#);

    let (mut author, _challenge) = server.connect().await;
    let before = encoded_event_bodies();
    let event = publish(&mut author, "two subscriptions").await;

    assert_eq!(reader.expect_frame().await, event_frame("notes", &event));
    assert_eq!(reader.expect_frame().await, event_frame("wide", &event));
    assert_eq!(
        encoded_event_bodies() - before,
        1,
        "two frames on one socket cost one encode"
    );

    // Two sockets, one matching subscription each: two frames from one body.
    let server = start(Fixture::new(settings())).await;
    let (mut first, _challenge) = server.connect().await;
    first.send(r#"["REQ","first",{}]"#).await;
    assert_eq!(first.expect_frame().await, r#"["EOSE","first"]"#);
    let (mut second, _challenge) = server.connect().await;
    second.send(r#"["REQ","second",{}]"#).await;
    assert_eq!(second.expect_frame().await, r#"["EOSE","second"]"#);

    let (mut author, _challenge) = server.connect().await;
    let before = encoded_event_bodies();
    let event = publish(&mut author, "two sockets").await;

    assert_eq!(first.expect_frame().await, event_frame("first", &event));
    assert_eq!(second.expect_frame().await, event_frame("second", &event));
    assert_eq!(
        encoded_event_bodies() - before,
        1,
        "two sockets cost one encode"
    );
}

#[tokio::test]
async fn a_subscription_id_with_json_specials_is_quoted_not_escaped_into_the_wrapper() {
    let _count_lock = PUBLISH_COUNT_LOCK.lock().await;
    // `no"tes\` carries the two JSON metacharacters a subscription id may hold. The wrapper
    // writes the id through `quote` (#1513 security S4): escaped once, not dropped, not
    // truncated at its first quote, not escaped twice into the wire text.
    let id = "no\"tes\\";
    let quoted_id = serde_json::to_string(id).expect("the quoted subscription id");

    let server = start(Fixture::new(settings())).await;
    let (mut reader, _challenge) = server.connect().await;
    reader
        .send(&format!(r#"["REQ",{quoted_id},{{}}]"#))
        .await;
    assert_eq!(
        reader.expect_frame().await,
        format!(r#"["EOSE",{quoted_id}]"#)
    );

    let (mut author, _challenge) = server.connect().await;
    let event = publish(&mut author, "an id with a quote and a backslash").await;

    let expected = format!(
        r#"["EVENT",{quoted_id},{}]"#,
        serde_json::to_string(&event).expect("event json")
    );
    let frame = reader.expect_frame().await;
    assert_eq!(frame, expected);
    assert_eq!(
        frame.matches("no\\\"tes\\\\").count(),
        1,
        "the id appears once, escaped once: {frame}"
    );
}

/// Sends a signed kind-1 note from `client`, and consumes the `OK` it is answered with.
async fn publish(client: &mut Client, content: &str) -> Event {
    let event = signed_event(&CLIENT_SECRET, 1, vec![], content, NOW_SECS);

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

    event
}

/// The frame a live publish delivers for one subscription.
fn event_frame(subscription_id: &str, event: &Event) -> String {
    format!(
        r#"["EVENT","{subscription_id}",{}]"#,
        serde_json::to_string(event).expect("event json")
    )
}
