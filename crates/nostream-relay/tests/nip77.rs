//! NIP-77 server sessions and configured peering peer recognition.
//!
//! Covers the behaviour of `src/utils/negentropy-sessions.ts`, the three `neg-*` handlers and
//! the AUTH-peer recognition in `src/handlers/auth-message-handler.ts` /
//! `src/utils/peering-auth.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use common::{CLIENT_SECRET, NOW_SECS, Server, fast_config, relay_keys, signed_event};
use nostream_config::Settings;
use nostream_config::settings::{
    ClientLimits, ClientSubscriptionLimits, EventStoreSettings, Limits, Nip42RestrictedReads,
    Nip42Settings, Nip56Settings, Nip77Settings, PeeringPeer, PeeringSettings,
};
use nostream_core::crypto::public_key;
use nostream_core::messages::{ClientMessage, RelayMessage};
use nostream_core::negentropy::{Negentropy, storage_from_items};
use nostream_core::{Clock, Event, EventId, EventStoreBackend, Kind, Pubkey, Signature};
use nostream_relay::RelayConfig;
use nostream_relay::handlers::Stores;
use nostream_relay::testing::{Fixture, nip42_settings, nip56_settings, settings};
use nostream_storage::repositories::{EventRecord, NewReport, ReportType};
use nostream_storage::{LmdbBackend, Repositories};
use serde_json::json;

async fn start(fixture: Fixture) -> Server {
    Server::start_with(fixture, relay_keys(), fast_config()).await
}

async fn start_with_budget(
    fixture: Fixture,
    max_concurrent_reads: usize,
    max_read_duration: Duration,
) -> Server {
    let config = RelayConfig {
        nip77_max_concurrent_reads: max_concurrent_reads,
        nip77_max_read_duration: max_read_duration,
        ..fast_config()
    };
    Server::start_with(fixture, relay_keys(), config).await
}

fn nip77(max_events: u64, max_sessions: u64, idle_ms: u64) -> Nip77Settings {
    Nip77Settings {
        enabled: true,
        max_events_per_session: Some(max_events),
        max_sessions_per_connection: Some(max_sessions),
        session_idle_timeout_ms: Some(idle_ms),
    }
}

fn settings_with_nip77(nip77: Option<Nip77Settings>) -> Settings {
    let mut settings = settings();
    settings.nip77 = nip77;
    settings
}

fn client_pubkey() -> Pubkey {
    public_key(&CLIENT_SECRET).expect("the test client key derives")
}

fn stored_event_at(index: usize, created_at: i64) -> Event {
    let mut id = [0u8; 32];
    id[24..].copy_from_slice(&(index as u64).to_be_bytes());

    Event {
        id: EventId::from_byte_array(id),
        pubkey: client_pubkey(),
        created_at,
        kind: Kind::TEXT_NOTE,
        tags: Vec::new(),
        content: format!("event {index}"),
        sig: Signature::from_byte_array([0; 64]),
    }
}

fn stored_event(index: usize) -> Event {
    stored_event_at(index, NOW_SECS + i64::try_from(index).expect("index fits"))
}

fn initial_message() -> Vec<u8> {
    let storage = storage_from_items([]).expect("empty storage");
    let mut client = Negentropy::owned(storage, 0).expect("valid frame limit");
    client.initiate().expect("the empty set initiates")
}

fn neg_open_frame(id: &str, filter: serde_json::Value, initial: &[u8]) -> String {
    json!(["NEG-OPEN", id, filter, hex::encode(initial)]).to_string()
}

fn neg_msg_frame(id: &str, message: &[u8]) -> String {
    json!(["NEG-MSG", id, hex::encode(message)]).to_string()
}

async fn wait_until(mut condition: impl FnMut() -> bool, message: &str) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if condition() {
                break;
            }

            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{message}"));
}

fn payload_of(frame: &str) -> Vec<u8> {
    let value: serde_json::Value = serde_json::from_str(frame).expect("a JSON frame");
    assert_eq!(value[0], "NEG-MSG", "{frame}");
    hex::decode(value[2].as_str().expect("a hex string")).expect("valid hex")
}

fn auth_event(secret: &[u8; 32], challenge: &str, created_at: i64) -> Event {
    signed_event(
        secret,
        22_242,
        vec![
            vec!["relay", "wss://relay.example.com"],
            vec!["challenge", challenge],
        ],
        "",
        created_at,
    )
}

fn with_configured_peer(mut settings: Settings, pubkey: &str, enabled: Option<bool>) -> Settings {
    settings.peering = Some(PeeringSettings {
        enabled: false,
        contact: None,
        endpoint: None,
        min_request_pow_difficulty: None,
        scopes: Vec::new(),
        terms: Vec::new(),
        peers: vec![PeeringPeer {
            pubkey: pubkey.to_owned(),
            relay_url: "wss://peer.example.com".to_owned(),
            enabled,
        }],
    });
    settings
}

#[tokio::test]
async fn disabled_nip77_answers_neg_err_without_reading_events() {
    let server = start(Fixture::new(settings_with_nip77(None))).await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;

    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","blocked: NIP-77 is disabled by relay configuration"]"#
    );

    // An LMDB-backed relay refuses it too, matching the capture's PostgreSQL-only condition.
    let mut settings = settings_with_nip77(Some(nip77(100, 3, 60_000)));
    settings.event_store = Some(EventStoreSettings {
        backend: EventStoreBackend::Lmdb,
    });
    let server = start(Fixture::new(settings)).await;
    let (mut client, _challenge) = server.connect().await;
    client
        .send(&neg_open_frame(
            "sync1",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","blocked: NIP-77 is disabled by relay configuration"]"#
    );
}

#[tokio::test]
async fn neg_open_replies_neg_msg_and_answers_malformed_and_missing_sessions() {
    let server = start(Fixture::new(settings_with_nip77(Some(nip77(
        100, 3, 60_000,
    )))))
    .await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    let frame = client.expect_frame().await;
    let payload = payload_of(&frame);
    assert_eq!(payload.first(), Some(&0x61));

    // NEG-CLOSE draws no reply.
    client.send(r#"["NEG-CLOSE","sync1"]"#).await;
    client.send(&neg_msg_frame("sync1", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","closed: unknown negentropy subscription"]"#
    );

    // A malformed initial message closes the old session and writes one NEG-ERR.
    client
        .send(&neg_open_frame("bad", json!({}), &[0xff, 0x00]))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","bad","invalid: malformed negentropy message"]"#
    );
    client.send(&neg_msg_frame("bad", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","bad","closed: unknown negentropy subscription"]"#
    );
}

#[tokio::test]
async fn a_full_reconciliation_round_trip_converges() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000))));
    let first = signed_event(&CLIENT_SECRET, 1, vec![], "one", NOW_SECS);
    let second = signed_event(&CLIENT_SECRET, 1, vec![], "two", NOW_SECS + 1);
    fixture.seed_event(first.clone()).await;
    fixture.seed_event(second.clone()).await;
    let server = start(fixture).await;
    let (mut client, _challenge) = server.connect().await;

    let empty = storage_from_items([]).expect("empty storage");
    let mut client_neg = Negentropy::owned(empty, 0).expect("valid client frame limit");
    let mut outgoing = Some(client_neg.initiate().expect("client initiates"));
    let mut have_ids = Vec::new();
    let mut need_ids = Vec::new();
    let mut rounds = 0;

    while let Some(bytes) = outgoing.take() {
        rounds += 1;
        assert!(rounds < 20, "reconciliation must converge");

        if rounds == 1 {
            client
                .send(&neg_open_frame("sync1", json!({"kinds": [1]}), &bytes))
                .await;
        } else {
            client.send(&neg_msg_frame("sync1", &bytes)).await;
        }

        let frame = client.expect_frame().await;
        let response = payload_of(&frame);
        outgoing = client_neg
            .reconcile_with_ids(&response, &mut have_ids, &mut need_ids)
            .expect("the client reconciles the relay's message");
    }

    assert!(have_ids.is_empty(), "the client held no events to offer");
    let needed: HashSet<[u8; 32]> = need_ids.iter().map(|id| id.to_bytes()).collect();
    assert_eq!(
        needed,
        HashSet::from([*first.id.as_bytes(), *second.id.as_bytes()])
    );
}

#[tokio::test]
async fn oversized_queries_and_session_limits_answer_with_the_recorded_bounds() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(2, 1, 60_000))));
    for index in 0..3 {
        fixture
            .seed_event(signed_event(
                &CLIENT_SECRET,
                1,
                vec![],
                &format!("event {index}"),
                NOW_SECS + index,
            ))
            .await;
    }
    let server = start(fixture).await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "big",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","big","blocked: this query is too big",2]"#
    );
    client.send(&neg_msg_frame("big", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","big","closed: unknown negentropy subscription"]"#
    );

    client
        .send(&neg_open_frame(
            "a",
            json!({"kinds": [2]}),
            &initial_message(),
        ))
        .await;
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
    client
        .send(&neg_open_frame(
            "b",
            json!({"kinds": [2]}),
            &initial_message(),
        ))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","b","blocked: too many negentropy sessions or reads in progress on this connection (max 1)"]"#
    );

    // Re-opening the existing id replaces it even at the cap.
    client
        .send(&neg_open_frame(
            "a",
            json!({"kinds": [2]}),
            &initial_message(),
        ))
        .await;
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
}

#[tokio::test]
async fn nip42_restricted_reconciliation_requires_a_self_scoped_authenticated_filter() {
    let mut settings = settings_with_nip77(Some(nip77(100, 3, 60_000)));
    settings.nip42 = Some(nip42_settings());
    let server = start(Fixture::new(settings)).await;
    let (mut client, challenge) = server.connect().await;

    client
        .send(&neg_open_frame("sync1", json!({}), &initial_message()))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","auth-required: authentication is required to sync these event kinds"]"#
    );

    let pubkey = client_pubkey();
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"authors": [pubkey.to_string()]}),
            &initial_message(),
        ))
        .await;
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
    client.send(r#"["NEG-CLOSE","sync1"]"#).await;
}

#[tokio::test]
async fn a_live_neg_session_closes_when_nip42_expires() {
    let mut settings = settings_with_nip77(Some(nip77(100, 3, 60_000)));
    settings.nip42 = Some(Nip42Settings {
        auth_required: None,
        session_expiry_seconds: Some(30),
        restricted_reads: Some(Nip42RestrictedReads {
            enabled: true,
            kinds: None,
        }),
    });
    let server = start(Fixture::new(settings)).await;
    let (mut client, challenge) = server.connect().await;
    let pubkey = client_pubkey();
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"authors": [pubkey.to_string()]}),
            &initial_message(),
        ))
        .await;
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));

    server.clock.advance(30_000);
    client.send(&neg_msg_frame("sync1", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","auth-required: authentication is required to sync these event kinds"]"#
    );
    client.send(&neg_msg_frame("sync1", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","closed: unknown negentropy subscription"]"#
    );
}

#[tokio::test]
async fn a_restricted_neg_open_read_that_outlives_auth_is_refused_at_its_first_reply() {
    let mut settings = settings_with_nip77(Some(nip77(100, 3, 60_000)));
    settings.nip42 = Some(Nip42Settings {
        auth_required: None,
        session_expiry_seconds: Some(30),
        restricted_reads: Some(Nip42RestrictedReads {
            enabled: true,
            kinds: None,
        }),
    });
    let fixture = Fixture::new(settings);
    let gate = fixture.events.gate_reads();
    let server = start(fixture).await;
    let (mut client, challenge) = server.connect().await;
    let pubkey = client_pubkey();
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"authors": [pubkey.to_string()]}),
            &initial_message(),
        ))
        .await;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if server.fixture.events.reads() == 1 {
                break;
            }

            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the read reached the gate");
    assert_eq!(server.fixture.events.reads(), 1);

    server.clock.advance(30_000);
    gate.add_permits(1);

    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","auth-required: authentication is required to sync these event kinds"]"#
    );
    client.send(&neg_msg_frame("sync1", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","closed: unknown negentropy subscription"]"#
    );
}

#[tokio::test]
async fn an_idle_neg_session_times_out_with_neg_err() {
    let server = start(Fixture::new(settings_with_nip77(Some(nip77(100, 3, 150))))).await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","closed: negentropy session timed out"]"#
    );
}

#[tokio::test]
async fn configured_peer_is_recognized_after_auth_and_unconfigured_clients_are_not() {
    let pubkey = client_pubkey();
    let settings = with_configured_peer(
        settings_with_nip77(Some(nip77(100, 3, 60_000))),
        &pubkey.to_string(),
        Some(true),
    );
    let server = start(Fixture::new(settings)).await;
    let (mut client, challenge) = server.connect().await;
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);

    assert!(server.relay.connections().iter().all(|connection| {
        connection
            .peer_pubkey(&server.fixture.settings, NOW_SECS)
            .is_none()
    }));

    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );

    let connection = server.relay.connections().pop().expect("the connection");
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, NOW_SECS),
        Some(pubkey)
    );

    // An unconfigured key on a fresh relay is an ordinary client.
    let server = start(Fixture::new(settings_with_nip77(Some(nip77(
        100, 3, 60_000,
    )))))
    .await;
    let (mut client, challenge) = server.connect().await;
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );
    let connection = server.relay.connections().pop().expect("the connection");
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, NOW_SECS),
        None
    );

    // A disabled peer entry is not recognized either.
    let disabled = with_configured_peer(
        settings_with_nip77(Some(nip77(100, 3, 60_000))),
        &pubkey.to_string(),
        Some(false),
    );
    let server = start(Fixture::new(disabled)).await;
    let (mut client, challenge) = server.connect().await;
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );
    let connection = server.relay.connections().pop().expect("the connection");
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, NOW_SECS),
        None
    );
}

#[tokio::test]
async fn peer_recognition_uses_npub_entries_and_is_independent_of_peering_advertisement() {
    let pubkey = client_pubkey();
    let npub = nostream_core::nip19::encode_npub(&pubkey.to_string()).expect("the npub");
    let settings = with_configured_peer(settings(), &npub, None);
    assert!(
        !settings.peering.as_ref().expect("peering").enabled,
        "the trust list is independent of NIP-11 publication"
    );
    let server = start(Fixture::new(settings)).await;
    let (mut client, challenge) = server.connect().await;
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );
    let connection = server.relay.connections().pop().expect("the connection");
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, NOW_SECS),
        Some(pubkey)
    );
}

#[tokio::test]
async fn peer_recognition_clears_on_session_expiry_and_socket_close() {
    let pubkey = client_pubkey();
    let mut settings = with_configured_peer(settings(), &pubkey.to_string(), Some(true));
    settings.nip42 = Some(Nip42Settings {
        auth_required: None,
        session_expiry_seconds: Some(30),
        restricted_reads: None,
    });
    let server = start(Fixture::new(settings)).await;
    let (mut client, challenge) = server.connect().await;
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );
    let connection = server.relay.connections().pop().expect("the connection");
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, NOW_SECS),
        Some(pubkey)
    );

    server.clock.advance(30_000);
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, server.clock.now_secs()),
        None,
        "the peer follows the NIP-42 session lifetime"
    );

    // A fresh auth is recognized again; closing the socket clears it.
    let auth = auth_event(&CLIENT_SECRET, &challenge, NOW_SECS + 1);
    client.send(&json!(["AUTH", auth]).to_string()).await;
    assert_eq!(
        client.expect_frame().await,
        format!(r#"["OK","{}",true,""]"#, auth.id)
    );
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, server.clock.now_secs()),
        Some(pubkey)
    );
    client.close().await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !server.relay.connections().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the connection task exits after the socket closes");
    assert_eq!(
        connection.peer_pubkey(&server.fixture.settings, server.clock.now_secs()),
        None
    );
}

#[test]
fn decoded_nip77_frame_types_are_distinct() {
    let open = nostream_core::messages::decode(r#"["NEG-OPEN","sync1",{},"61000002"]"#)
        .expect("a NEG-OPEN decodes");
    let msg = nostream_core::messages::decode(r#"["NEG-MSG","sync1","6100"]"#)
        .expect("a NEG-MSG decodes");
    let close =
        nostream_core::messages::decode(r#"["NEG-CLOSE","sync1"]"#).expect("a NEG-CLOSE decodes");

    assert!(matches!(open, ClientMessage::NegOpen(_)));
    assert!(matches!(msg, ClientMessage::NegMsg(_)));
    assert!(matches!(close, ClientMessage::NegClose(_)));

    let frame = RelayMessage::NegMsg(nostream_core::messages::NegMsgMessage {
        subscription_id: "sync1".to_owned(),
        message: vec![0x61, 0x00],
    })
    .to_text();
    assert_eq!(frame, r#"["NEG-MSG","sync1","6100"]"#);
}

#[tokio::test]
async fn draining_ends_open_neg_sessions_with_a_closed_neg_err() {
    let server = start(Fixture::new(settings_with_nip77(Some(nip77(
        100, 3, 60_000,
    )))))
    .await;
    let (mut client, _challenge) = server.connect().await;

    // Open ids out of sorted order: drain notifications follow map insertion (open) order,
    // as the capture's `getSessionIds()` does, not lexicographic order.
    for id in ["z", "a"] {
        client
            .send(&neg_open_frame(
                id,
                json!({"kinds": [1]}),
                &initial_message(),
            ))
            .await;
        assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
    }

    server.begin_draining();
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","z","closed: relay shutting down"]"#
    );
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","a","closed: relay shutting down"]"#
    );
}

#[tokio::test]
async fn a_configured_filter_value_and_id_bound_rejects_neg_open() {
    let mut settings = settings_with_nip77(Some(nip77(100, 3, 60_000)));
    settings.limits = Some(Limits {
        client: Some(ClientLimits {
            subscription: Some(ClientSubscriptionLimits {
                max_filter_values: Some(1),
                max_subscription_id_length: Some(4),
                ..Default::default()
            }),
        }),
        ..Default::default()
    });
    let server = start(Fixture::new(settings)).await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"authors": ["a".repeat(64), "b".repeat(64)]}),
            &initial_message(),
        ))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","blocked: too many filter values (max 1)"]"#
    );

    client
        .send(&neg_open_frame("longer", json!({}), &initial_message()))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","longer","invalid: subscription id too long (max 4)"]"#
    );
}

#[tokio::test]
async fn the_process_wide_read_budget_serializes_reads_across_sockets() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000))));
    let gate = fixture.events.gate_reads();
    let server = start_with_budget(fixture, 1, Duration::from_secs(60)).await;

    let (mut first, _challenge) = server.connect().await;
    first
        .send(&neg_open_frame(
            "first",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    wait_until(
        || server.fixture.events.reads() == 1,
        "the first read reached the gate",
    )
    .await;
    assert_eq!(server.relay.reconciliation_budget().available(), 0);

    let (mut second, _challenge) = server.connect().await;
    second
        .send(&neg_open_frame(
            "second",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        server.fixture.events.reads(),
        1,
        "the second socket's read must wait for the shared budget"
    );

    gate.add_permits(1);
    assert!(payload_of(&first.expect_frame().await).starts_with(&[0x61]));
    wait_until(
        || server.fixture.events.reads() == 2,
        "the second read acquired the returned budget slot",
    )
    .await;
    gate.add_permits(1);
    assert!(payload_of(&second.expect_frame().await).starts_with(&[0x61]));
}

#[tokio::test]
async fn an_opening_read_that_cannot_get_a_budget_slot_times_out() {
    let server = start_with_budget(
        Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000)))),
        1,
        Duration::from_millis(80),
    )
    .await;
    let held = server
        .relay
        .reconciliation_budget()
        .acquire()
        .await
        .expect("hold the only read slot");

    let (mut client, _challenge) = server.connect().await;
    client
        .send(&neg_open_frame(
            "waiting",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","waiting","blocked: too many reconciliation reads in progress"]"#
    );

    drop(held);
    wait_until(
        || server.relay.reconciliation_budget().available() == 1,
        "the held slot came back",
    )
    .await;
}

#[tokio::test]
async fn an_opening_read_is_bounded_even_when_the_session_idle_timer_is_long() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(100, 3, 600_000))));
    let _gate = fixture.events.gate_reads();
    let server = start_with_budget(fixture, 1, Duration::from_millis(100)).await;

    let (mut client, _challenge) = server.connect().await;
    client
        .send(&neg_open_frame(
            "slow",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    wait_until(
        || server.fixture.events.reads() == 1,
        "the slow read reached the gate",
    )
    .await;

    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","slow","error: reconciliation read timed out"]"#
    );
    wait_until(
        || server.relay.reconciliation_budget().available() == 1,
        "the timed-out read returned its budget permit",
    )
    .await;

    client.send(&neg_msg_frame("slow", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","slow","closed: unknown negentropy subscription"]"#
    );
}

#[tokio::test]
async fn closing_a_pending_neg_open_cancels_its_read_and_returns_the_budget() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000))));
    let gate = fixture.events.gate_reads();
    let server = start_with_budget(fixture, 1, Duration::from_secs(60)).await;

    let (mut client, _challenge) = server.connect().await;
    client
        .send(&neg_open_frame(
            "pending",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    wait_until(
        || server.fixture.events.reads() == 1,
        "the pending read reached the gate",
    )
    .await;
    assert_eq!(server.relay.reconciliation_budget().available(), 0);

    client.send(r#"["NEG-CLOSE","pending"]"#).await;
    wait_until(
        || server.relay.reconciliation_budget().available() == 1,
        "the cancelled read returned its budget permit",
    )
    .await;

    // A new opening read gets the returned slot and is the only reply after the gate opens.
    client
        .send(&neg_open_frame(
            "next",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    wait_until(
        || server.fixture.events.reads() == 2,
        "the next read reached the gate",
    )
    .await;
    gate.add_permits(1);
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
}

#[tokio::test]
async fn closing_the_socket_cancels_a_pending_reconciliation_read_and_returns_budget() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000))));
    let _gate = fixture.events.gate_reads();
    let server = start_with_budget(fixture, 1, Duration::from_secs(60)).await;

    let (mut client, _challenge) = server.connect().await;
    client
        .send(&neg_open_frame(
            "socket-drop",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    wait_until(
        || server.fixture.events.reads() == 1,
        "the pending read reached the gate",
    )
    .await;
    assert_eq!(server.relay.reconciliation_budget().available(), 0);

    client.close().await;
    wait_until(
        || server.relay.reconciliation_budget().available() == 1,
        "socket teardown released the read budget",
    )
    .await;
}

#[tokio::test]
async fn a_neg_msg_hides_an_event_soft_deleted_after_the_session_opened() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(5000, 3, 60_000))));
    let events: Vec<Event> = (0..2000).map(stored_event).collect();
    let records: Vec<EventRecord> = events.iter().map(EventRecord::from_event).collect();
    nostream_storage::repositories::EventRepository::create_many(fixture.events.as_ref(), &records)
        .await
        .expect("the events store");
    let deleted = events.last().expect("events exist").id;
    let author = client_pubkey();
    let server = start(fixture).await;
    let (mut client, _challenge) = server.connect().await;

    let empty = storage_from_items([]).expect("empty storage");
    let mut client_neg = Negentropy::owned(empty, 0).expect("valid client frame limit");
    let mut outgoing = Some(client_neg.initiate().expect("client initiates"));
    let mut have_ids = Vec::new();
    let mut need_ids = Vec::new();
    let mut rounds = 0;

    while let Some(bytes) = outgoing.take() {
        rounds += 1;
        assert!(
            rounds < 12,
            "reconciliation must converge after invalidation"
        );

        if rounds == 1 {
            client
                .send(&neg_open_frame("sync1", json!({"kinds": [1]}), &bytes))
                .await;
        } else {
            client.send(&neg_msg_frame("sync1", &bytes)).await;
        }

        let frame = client.expect_frame().await;
        let response = payload_of(&frame);
        if rounds == 1 {
            assert!(
                !response
                    .windows(deleted.as_bytes().len())
                    .any(|window| window == deleted.as_bytes()),
                "the newest event is beyond the first frame limit and not disclosed yet"
            );
            let deleted_rows =
                nostream_storage::repositories::EventRepository::delete_by_pubkey_and_ids(
                    server.fixture.events.as_ref(),
                    &author,
                    &[deleted],
                )
                .await
                .expect("the event soft-deletes");
            assert_eq!(deleted_rows, 1);
        }

        outgoing = client_neg
            .reconcile_with_ids(&response, &mut have_ids, &mut need_ids)
            .expect("the client reconciles the relay's message");
    }

    let needed: HashSet<[u8; 32]> = need_ids.iter().map(|id| id.to_bytes()).collect();
    assert!(
        !needed.contains(deleted.as_bytes()),
        "the soft-deleted event must not be disclosed after invalidation"
    );
    let expected: HashSet<[u8; 32]> = events
        .iter()
        .filter(|event| event.id != deleted)
        .map(|event| *event.id.as_bytes())
        .collect();
    assert_eq!(needed, expected);
    assert!(
        have_ids.is_empty(),
        "the client held nothing extra: {have_ids:?}"
    );
}

#[tokio::test]
async fn a_neg_msg_hides_an_event_moderated_after_the_session_opened() {
    let mut settings = settings_with_nip77(Some(nip77(5000, 3, 60_000)));
    settings.nip56 = Some(Nip56Settings {
        enabled: true,
        hide_actionable_reports: true,
        ..nip56_settings()
    });
    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens")
        .with_settings(Arc::new(settings.clone()));
    let repositories = Repositories::over(backend);

    let events: Vec<Event> = (0..2000).map(stored_event).collect();
    let records: Vec<EventRecord> = events.iter().map(EventRecord::from_event).collect();
    repositories
        .events
        .create_many(&records)
        .await
        .expect("the events store");
    let moderated = events.last().expect("events exist").id;

    let mut fixture = Fixture::new(settings);
    fixture.stores = Arc::new(Stores::from(&repositories));
    let server = start(fixture).await;
    let (mut client, _challenge) = server.connect().await;

    let empty = storage_from_items([]).expect("empty storage");
    let mut client_neg = Negentropy::owned(empty, 0).expect("valid client frame limit");
    let mut outgoing = Some(client_neg.initiate().expect("client initiates"));
    let mut have_ids = Vec::new();
    let mut need_ids = Vec::new();
    let mut rounds = 0;

    while let Some(bytes) = outgoing.take() {
        rounds += 1;
        assert!(rounds < 12, "reconciliation must converge after moderation");

        if rounds == 1 {
            client
                .send(&neg_open_frame("sync1", json!({"kinds": [1]}), &bytes))
                .await;
        } else {
            client.send(&neg_msg_frame("sync1", &bytes)).await;
        }

        let frame = client.expect_frame().await;
        let response = payload_of(&frame);
        if rounds == 1 {
            assert!(
                !response
                    .windows(moderated.as_bytes().len())
                    .any(|window| window == moderated.as_bytes()),
                "the newest event is beyond the first frame limit and not disclosed yet"
            );
            repositories
                .reports
                .create(&NewReport {
                    event_id: EventId::from_byte_array([9; 32]),
                    reporter_pubkey: Pubkey::from_byte_array([8; 32]),
                    reported_pubkey: None,
                    reported_event_id: Some(moderated),
                    report_type: ReportType::Spam,
                    weight: 1.0,
                    actionable: true,
                })
                .await
                .expect("the actionable report stores");
        }

        outgoing = client_neg
            .reconcile_with_ids(&response, &mut have_ids, &mut need_ids)
            .expect("the client reconciles the relay's message");
    }

    let needed: HashSet<[u8; 32]> = need_ids.iter().map(|id| id.to_bytes()).collect();
    assert!(
        !needed.contains(moderated.as_bytes()),
        "the moderated event must not be disclosed after invalidation"
    );
    let expected: HashSet<[u8; 32]> = events
        .iter()
        .filter(|event| event.id != moderated)
        .map(|event| *event.id.as_bytes())
        .collect();
    assert_eq!(needed, expected);
    assert!(
        have_ids.is_empty(),
        "the client held nothing extra: {have_ids:?}"
    );
}

#[tokio::test]
async fn a_zero_capacity_relay_refuses_neg_open_immediately() {
    let server = start_with_budget(
        Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000)))),
        0,
        Duration::from_secs(60),
    )
    .await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","blocked: NIP-77 is disabled by relay configuration"]"#
    );
}

#[tokio::test]
async fn a_neg_msg_closes_the_session_when_the_snapshot_refresh_cannot_get_a_permit() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000))));
    fixture.seed_event(stored_event(0)).await;
    let server = start_with_budget(fixture, 1, Duration::from_millis(80)).await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
    wait_until(
        || server.relay.reconciliation_budget().available() == 1,
        "the opening read returned its budget permit",
    )
    .await;

    let held = server
        .relay
        .reconciliation_budget()
        .acquire()
        .await
        .expect("hold the only read slot");
    client.send(&neg_msg_frame("sync1", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","blocked: too many reconciliation reads in progress"]"#
    );

    drop(held);
    client.send(&neg_msg_frame("sync1", &[0x61])).await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","closed: unknown negentropy subscription"]"#
    );
}

#[tokio::test]
async fn older_events_arriving_after_open_do_not_displace_snapshot_items() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(2000, 3, 60_000))));
    let events: Vec<Event> = (0..2000).map(stored_event).collect();
    let records: Vec<EventRecord> = events.iter().map(EventRecord::from_event).collect();
    nostream_storage::repositories::EventRepository::create_many(fixture.events.as_ref(), &records)
        .await
        .expect("the events store");
    let newest_snapshot_id = events.last().expect("events exist").id;
    let server = start(fixture).await;
    let (mut client, _challenge) = server.connect().await;

    let empty = storage_from_items([]).expect("empty storage");
    let mut client_neg = Negentropy::owned(empty, 0).expect("valid client frame limit");
    let mut outgoing = Some(client_neg.initiate().expect("client initiates"));
    let mut have_ids = Vec::new();
    let mut need_ids = Vec::new();
    let mut rounds = 0;

    while let Some(bytes) = outgoing.take() {
        rounds += 1;
        assert!(rounds < 12, "reconciliation must converge");

        if rounds == 1 {
            client
                .send(&neg_open_frame("sync1", json!({"kinds": [1]}), &bytes))
                .await;
        } else {
            client.send(&neg_msg_frame("sync1", &bytes)).await;
        }

        let frame = client.expect_frame().await;
        let response = payload_of(&frame);
        if rounds == 1 {
            assert!(
                !response
                    .windows(newest_snapshot_id.as_bytes().len())
                    .any(|window| window == newest_snapshot_id.as_bytes()),
                "the newest snapshot event is beyond the first frame limit"
            );
            // Two older matching events fill the opening read's cap when a later round reads
            // from scratch; they must not push the visible snapshot item out of its sealed set.
            let late = vec![
                EventRecord::from_event(&stored_event_at(3000, NOW_SECS - 2)),
                EventRecord::from_event(&stored_event_at(3001, NOW_SECS - 1)),
            ];
            nostream_storage::repositories::EventRepository::create_many(
                server.fixture.events.as_ref(),
                &late,
            )
            .await
            .expect("the late events store");
        }

        outgoing = client_neg
            .reconcile_with_ids(&response, &mut have_ids, &mut need_ids)
            .expect("the client reconciles the relay's message");
    }

    let needed: HashSet<[u8; 32]> = need_ids.iter().map(|id| id.to_bytes()).collect();
    assert!(
        needed.contains(newest_snapshot_id.as_bytes()),
        "the sealed snapshot event remains visible and must still be reconciled"
    );
    let expected: HashSet<[u8; 32]> = events.iter().map(|event| *event.id.as_bytes()).collect();
    assert_eq!(needed, expected);
    assert!(
        have_ids.is_empty(),
        "the client held nothing extra: {have_ids:?}"
    );
}

#[tokio::test]
async fn an_overlapping_neg_msg_round_is_rejected_and_closes_the_session() {
    let fixture = Fixture::new(settings_with_nip77(Some(nip77(100, 3, 60_000))));
    fixture.seed_event(stored_event(0)).await;
    let gate = fixture.events.gate_reads();
    let server = start_with_budget(fixture, 1, Duration::from_secs(60)).await;
    let (mut client, _challenge) = server.connect().await;

    client
        .send(&neg_open_frame(
            "sync1",
            json!({"kinds": [1]}),
            &initial_message(),
        ))
        .await;
    wait_until(
        || server.fixture.events.reads() == 1,
        "the opening read reached the gate",
    )
    .await;
    gate.add_permits(1);
    assert!(payload_of(&client.expect_frame().await).starts_with(&[0x61]));
    wait_until(
        || server.relay.reconciliation_budget().available() == 1,
        "the opening read returned its permit",
    )
    .await;
    // The gate keeps the permit its stream returned after opening; drain it so the next read
    // actually waits at the gate.
    let _leftover_gate_permit = gate
        .try_acquire()
        .expect("the opening stream returned its gate permit");

    client
        .send(&neg_msg_frame("sync1", &initial_message()))
        .await;
    wait_until(
        || server.fixture.events.reads() == 2,
        "the first NEG-MSG refresh reached the gate",
    )
    .await;
    assert_eq!(server.relay.reconciliation_budget().available(), 0);

    client
        .send(&neg_msg_frame("sync1", &initial_message()))
        .await;
    assert_eq!(
        client.expect_frame().await,
        r#"["NEG-ERR","sync1","blocked: a reconciliation round is already in progress"]"#
    );
    wait_until(
        || server.relay.reconciliation_budget().available() == 1,
        "cancelling the active round returned its permit",
    )
    .await;
}
