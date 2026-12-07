//! The NIP-67 `finish` hint under NIP-56 hiding (`src/handlers/subscribe-message-handler.ts`).
//!
//! A row an actionable report names is dropped inside the storage matcher, not at the relay, so
//! the read cannot see it: neither as a refusal (the row was never yielded) nor as a short page
//! (the slot was never spent). The backend declares the capability through
//! `EventRepository::suppresses_rows`, and the relay withholds a `finish` hint over a limited
//! read whenever the gate is on — the conservative direction, pinned by a real LMDB store
//! because the in-memory double applies `Filter::matches` itself and has no NIP-56 gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use nostream_config::settings::{Nip56Settings, Settings};
use nostream_core::clock::TestClock;
use nostream_core::messages::SubscribeMessage;
use nostream_core::nip42::Nip42Session;
use nostream_core::{EventId, Filter, Kind, Pubkey};
use nostream_relay::connection::Connection;
use nostream_relay::handlers::{HandlerContext, Stores, subscribe};
use nostream_relay::metrics::RelayMetrics;
use nostream_relay::sink::FrameSink;
use nostream_relay::testing::{Fixture, nip56_settings, settings};
use nostream_storage::repositories::{EventRecord, NewReport, ReportType};
use nostream_storage::{LmdbBackend, Repositories};
use tokio::sync::mpsc;

use common::{NOW_MS, NOW_SECS, relay_keys, signed_event};

/// Settings with the NIP-56 gate on and actionable reports hidden, the composition that makes
/// the store withhold rows.
fn hiding_settings() -> Settings {
    let mut settings = settings();
    settings.nip56 = Some(Nip56Settings {
        enabled: true,
        hide_actionable_reports: true,
        ..nip56_settings()
    });

    settings
}

/// A context whose sink a test can read, with its frames.
fn socket(fixture: &Fixture) -> (HandlerContext, mpsc::UnboundedReceiver<String>) {
    let (sink, frames) = FrameSink::channel(64 * 1024, None);
    let connection = Arc::new(Connection::new(
        "127.0.0.1".to_owned(),
        Nip42Session::with_challenge("challenge", 0),
        Arc::new(RelayMetrics::default()),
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

/// Every frame queued by a read that has reached its EOSE.
fn frames(receiver: &mut mpsc::UnboundedReceiver<String>) -> Vec<String> {
    let mut queued = Vec::new();

    while let Ok(frame) = receiver.try_recv() {
        queued.push(frame);
    }

    queued
}

/// A `{"kinds":[1],"limit":3}` read against a store whose NIP-56 gate is on.
fn limited_kind_one_read() -> SubscribeMessage {
    SubscribeMessage {
        subscription_id: "s1".to_owned(),
        filters: vec![Filter {
            kinds: Some(vec![Kind(1)]),
            limit: Some(3),
            ..Filter::default()
        }],
    }
}

#[tokio::test]
async fn a_row_the_store_withholds_also_withholds_the_finish_hint() {
    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens")
        .with_settings(Arc::new(hiding_settings()));
    let repositories = Repositories::over(backend);

    // Two kind-1 events by distinct pubkeys, so a report naming one by event id hides exactly
    // one row: the gate matches `reported_event_id` OR `reported_pubkey`, and a shared pubkey
    // named by a pubkey report would hide both.
    let hidden = signed_event(&[1u8; 32], 1, vec![], "hidden", NOW_SECS);
    let visible = signed_event(&[2u8; 32], 1, vec![], "visible", NOW_SECS);
    let hidden_record = EventRecord::from_event(&hidden);
    let visible_record = EventRecord::from_event(&visible);
    repositories
        .events
        .create(&hidden_record)
        .await
        .expect("the hidden event stores");
    repositories
        .events
        .create(&visible_record)
        .await
        .expect("the visible event stores");

    let report = NewReport {
        event_id: EventId::from_byte_array([9; 32]),
        reporter_pubkey: Pubkey::from_byte_array([8; 32]),
        reported_pubkey: None,
        reported_event_id: Some(hidden.id),
        report_type: ReportType::Spam,
        weight: 1.0,
        actionable: true,
    };
    repositories
        .reports
        .create(&report)
        .await
        .expect("the report stores");

    let fixture = Fixture::new(hiding_settings());
    let (mut context, mut receiver) = socket(&fixture);
    context.stores = Arc::new(Stores::from(&repositories));

    let read = subscribe::begin(limited_kind_one_read(), &Arc::new(context))
        .expect("the subscription is registered");
    tokio::time::timeout(Duration::from_secs(1), read)
        .await
        .expect("the read reaches its EOSE");

    let delivered = frames(&mut receiver);

    assert_eq!(delivered.len(), 2, "{delivered:?}");
    assert!(
        delivered[0].starts_with(r#"["EVENT","s1","#),
        "the visible event is served: {delivered:?}"
    );
    assert_eq!(
        delivered[1], r#"["EOSE","s1"]"#,
        "a row the store withheld carries no finish hint"
    );
}

#[tokio::test]
async fn nothing_hidden_still_withholds_the_finish_hint_when_the_gate_is_on() {
    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens")
        .with_settings(Arc::new(hiding_settings()));
    let repositories = Repositories::over(backend);

    let first = signed_event(&[1u8; 32], 1, vec![], "first", NOW_SECS);
    let second = signed_event(&[2u8; 32], 1, vec![], "second", NOW_SECS);
    let first_record = EventRecord::from_event(&first);
    let second_record = EventRecord::from_event(&second);
    repositories
        .events
        .create(&first_record)
        .await
        .expect("the event stores");
    repositories
        .events
        .create(&second_record)
        .await
        .expect("the event stores");

    let fixture = Fixture::new(hiding_settings());
    let (mut context, mut receiver) = socket(&fixture);
    context.stores = Arc::new(Stores::from(&repositories));

    let read = subscribe::begin(limited_kind_one_read(), &Arc::new(context))
        .expect("the subscription is registered");
    tokio::time::timeout(Duration::from_secs(1), read)
        .await
        .expect("the read reaches its EOSE");

    let delivered = frames(&mut receiver);

    assert_eq!(delivered.len(), 3, "both rows are served: {delivered:?}");
    assert!(
        delivered
            .iter()
            .take(2)
            .all(|frame| frame.starts_with(r#"["EVENT","s1","#)),
        "{delivered:?}"
    );
    assert_eq!(
        delivered[2], r#"["EOSE","s1"]"#,
        "the gate on withholds the hint even when nothing was hidden"
    );
}
