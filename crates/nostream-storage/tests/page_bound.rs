//! The page contract `EventRepository::find_by_filters` states, over the real backend.
//!
//! A caller that must know whether a page was truncated compares the rows it received against
//! `min(limit, page_bound())`. That is sound only while the backend fills its page and never
//! exceeds it, in both directions — a backend that yields fewer rows than that while more exist
//! makes a false NIP-67 `finish` reach the wire, and one that yields more suppresses a hint it
//! could have proved.

#![cfg(feature = "lmdb")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::{fixture, settings_from_fixture};
use nostream_core::{Event, EventId, Filter, Kind, Pubkey, Signature};
use nostream_storage::repositories::{EventRecord, EventRepository, collect_records};
use nostream_storage::{LmdbBackend, MAX_PAGE_ROWS};

/// A store on a temporary directory with the fixture's settings gates.
async fn open_store() -> (tempfile::TempDir, LmdbBackend) {
    let fixture = fixture();
    let directory = tempfile::tempdir().expect("tempdir");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens")
        .with_settings(Arc::new(settings_from_fixture(&fixture)));

    (directory, backend)
}

/// A signed kind-1 note by the key `secret`, at `created_at`.
fn note(secret: u8, created_at: i64) -> EventRecord {
    let mut event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at,
        kind: Kind(1),
        tags: Vec::new(),
        content: format!("{secret}-{created_at}"),
        sig: Signature::from_byte_array([0; 64]),
    };
    nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
    EventRecord::from_event(&event)
}

/// LMDB declares `MAX_PAGE_ROWS`, fills a page that asks for exactly that, and never exceeds it.
#[tokio::test]
async fn lmdb_declares_and_fills_the_page_bound() {
    let (_directory, backend) = open_store().await;
    assert_eq!(backend.page_bound(), MAX_PAGE_ROWS);

    let records: Vec<EventRecord> = (1..=MAX_PAGE_ROWS as i64 + 1)
        .map(|step| note(11, step))
        .collect();
    backend
        .create_many(&records)
        .await
        .expect("the store creates");

    let stored = filter(Kind(1));

    let full = collect_records(
        backend
            .find_by_filters(&[Filter {
                limit: Some(MAX_PAGE_ROWS + 1),
                ..stored.clone()
            }])
            .await
            .expect("a read"),
    )
    .await
    .expect("a read drains");
    assert_eq!(
        full.len() as u64,
        MAX_PAGE_ROWS,
        "a page asking for more than the bound gets the bound, not more"
    );

    let short = collect_records(
        backend
            .find_by_filters(&[Filter {
                limit: Some(3),
                ..stored
            }])
            .await
            .expect("a read"),
    )
    .await
    .expect("a read drains");
    assert_eq!(short.len(), 3, "a page asking for less is filled");
}

/// The filter the cases read through.
fn filter(kind: Kind) -> Filter {
    Filter {
        kinds: Some(vec![kind]),
        ..Filter::default()
    }
}

#[test]
fn the_default_page_rows_doc_cites_the_direction_decision() {
    let lib = include_str!("../src/lib.rs");
    let after_max = lib
        .split("pub const MAX_PAGE_ROWS")
        .nth(1)
        .expect("MAX_PAGE_ROWS in lib.rs");
    let doc = after_max
        .split("pub const DEFAULT_PAGE_ROWS")
        .next()
        .expect("DEFAULT_PAGE_ROWS doc comment");

    assert!(
        !doc.contains("lmdb/events.rs:"),
        "DEFAULT_PAGE_ROWS doc must cite a symbol rather than a line number: {doc}"
    );
    assert!(
        doc.contains("branch") && doc.contains("descending"),
        "DEFAULT_PAGE_ROWS doc must cite `branch` and `descending`: {doc}"
    );

    let events = include_str!("../src/lmdb/events.rs");
    let branch_body = events
        .split("\nfn branch(")
        .nth(1)
        .and_then(|rest| rest.split("\n///").next())
        .expect("fn branch in lmdb/events.rs");
    assert!(
        branch_body.contains("let descending = filter.limit.is_some();"),
        "`branch` must hold the `descending` direction decision"
    );
}

/// The `MAX_PAGE_ROWS` comment names the refusal by symbol, not by a line of another crate's
/// file: a line number drifts as soon as that file changes, and this one had (#1309).
#[test]
fn the_max_page_rows_doc_cites_the_refusal_by_symbol() {
    let source = include_str!("../src/lib.rs");
    let end = source
        .find("pub const MAX_PAGE_ROWS")
        .expect("lib.rs declares MAX_PAGE_ROWS");
    let doc = source[..end]
        .lines()
        .rev()
        .take_while(|line| line.trim_start().starts_with("///"))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(!doc.is_empty(), "MAX_PAGE_ROWS has a doc comment");
    assert!(
        !doc.contains("subscribe.rs:"),
        "the MAX_PAGE_ROWS doc cites subscribe.rs by line:\n{doc}"
    );
    assert!(
        doc.contains("can_subscribe"),
        "the MAX_PAGE_ROWS doc does not name the refusal:\n{doc}"
    );
}
