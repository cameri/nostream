//! The unified in-memory doubles' contract, one test per divergence row (#1512).
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use nostream_core::{Event, EventId, Filter, Kind, Pubkey, Signature};
use nostream_relay::testing::{
    InMemoryDvmJobRepository, InMemoryEventRepository, InMemoryNip05Repository,
    InMemoryUserRepository, UpsertFailure,
};
use nostream_storage::repositories::{
    DvmJobRepository, DvmJobStatus, DvmJobUpdate, EventCleanCriteria, EventPurgeCounts,
    EventRecord, EventRepository, EventRetentionOptions, FieldUpdate, Nip05Verification,
    Nip05VerificationRepository, User, UserPatch, UserRepository, collect_records,
};

fn author(byte: u8) -> Pubkey {
    Pubkey::from_byte_array([byte; 32])
}

fn event(
    id: u8,
    author_byte: u8,
    created_at: i64,
    kind: Kind,
    tags: Vec<Vec<String>>,
    content: &str,
) -> Event {
    Event {
        id: EventId::from_byte_array([id; 32]),
        pubkey: author(author_byte),
        created_at,
        kind,
        tags,
        content: content.to_owned(),
        sig: Signature::from_byte_array([0; 64]),
    }
}

fn record(event: &Event) -> EventRecord {
    EventRecord::from_event(event)
}

async fn rows(repository: &InMemoryEventRepository, filters: &[Filter]) -> Vec<Event> {
    collect_records(repository.find_by_filters(filters).await.unwrap())
        .await
        .unwrap()
        .into_iter()
        .map(|record| record.event)
        .collect()
}

#[tokio::test]
async fn events_returns_stored_records_in_insertion_order() {
    let repository = InMemoryEventRepository::new();
    let first = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "first");
    let second = event(2, 1, 50, Kind::TEXT_NOTE, Vec::new(), "second");

    repository.create(&record(&first)).await.unwrap();
    repository.create(&record(&second)).await.unwrap();

    assert_eq!(repository.events(), vec![first, second]);
}

#[tokio::test]
async fn create_on_a_duplicate_returns_zero_and_keeps_one_row() {
    let repository = InMemoryEventRepository::new();
    let stored = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "once");

    assert_eq!(repository.create(&record(&stored)).await.unwrap(), 1);
    assert_eq!(repository.create(&record(&stored)).await.unwrap(), 0);
    assert_eq!(repository.events().len(), 1);
    assert_eq!(repository.creates().len(), 1);
}

#[tokio::test]
async fn create_records_the_accepted_event() {
    let repository = InMemoryEventRepository::new();
    let stored = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "accepted");

    repository.create(&record(&stored)).await.unwrap();

    assert_eq!(repository.creates(), vec![record(&stored)]);
}

#[tokio::test]
async fn upsert_replaces_a_replaceable_slot_and_rejects_an_older_created_at() {
    let repository = InMemoryEventRepository::new();
    let newer = event(2, 1, 200, Kind::METADATA, Vec::new(), "newer");
    let older = event(1, 1, 100, Kind::METADATA, Vec::new(), "older");

    assert_eq!(repository.upsert(&record(&newer)).await.unwrap(), 1);
    assert_eq!(repository.upsert(&record(&older)).await.unwrap(), 0);

    assert_eq!(repository.events(), vec![newer]);
}

#[tokio::test]
async fn upsert_many_persists_distinct_replacements_and_records_the_call() {
    let repository = InMemoryEventRepository::new();
    let older = event(
        1,
        1,
        100,
        Kind(30_001),
        vec![vec!["d".to_owned(), "a".to_owned()]],
        "older",
    );
    let newer = event(
        2,
        1,
        200,
        Kind(30_001),
        vec![vec!["d".to_owned(), "a".to_owned()]],
        "newer",
    );
    let sibling = event(
        3,
        1,
        150,
        Kind(30_001),
        vec![vec!["d".to_owned(), "b".to_owned()]],
        "other",
    );
    let dedup = |value: &str| vec![serde_json::Value::String(value.to_owned())];
    let batch = [
        record(&older).with_deduplication(dedup("a")),
        record(&newer).with_deduplication(dedup("a")),
        record(&sibling).with_deduplication(dedup("b")),
    ];

    assert_eq!(repository.upsert_many(&batch).await.unwrap(), 2);
    assert_eq!(repository.upsert_many_calls().len(), 1);
    assert_eq!(repository.upsert_many_calls()[0].len(), 3);

    let stored = repository.events();
    assert_eq!(stored.len(), 2);
    assert!(stored.iter().any(|event| event.id == newer.id));
    assert!(stored.iter().any(|event| event.id == sibling.id));
    assert!(!stored.iter().any(|event| event.id == older.id));
}

#[tokio::test]
async fn find_by_filters_uses_the_full_matcher() {
    let repository = InMemoryEventRepository::new();
    let matching = event(
        1,
        1,
        100,
        Kind::TEXT_NOTE,
        vec![vec!["t".to_owned(), "rust".to_owned()]],
        "matching",
    );
    let other_tag = event(
        2,
        1,
        100,
        Kind::TEXT_NOTE,
        vec![vec!["t".to_owned(), "other".to_owned()]],
        "other tag",
    );
    let too_old = event(
        3,
        1,
        50,
        Kind::TEXT_NOTE,
        vec![vec!["t".to_owned(), "rust".to_owned()]],
        "too old",
    );
    repository.create(&record(&matching)).await.unwrap();
    repository.create(&record(&other_tag)).await.unwrap();
    repository.create(&record(&too_old)).await.unwrap();

    let filter = Filter {
        since: Some(80),
        tags: BTreeMap::from([("#t".to_owned(), vec!["rust".to_owned()])]),
        ..Filter::default()
    };

    assert_eq!(rows(&repository, &[filter]).await, vec![matching]);
}

#[tokio::test]
async fn find_by_filters_orders_limited_reads_newest_first_and_unlimited_oldest_first() {
    let repository = InMemoryEventRepository::new();
    let oldest = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "oldest");
    let newest = event(2, 1, 200, Kind::TEXT_NOTE, Vec::new(), "newest");
    repository.create(&record(&oldest)).await.unwrap();
    repository.create(&record(&newest)).await.unwrap();

    let limited = rows(
        &repository,
        &[Filter {
            kinds: Some(vec![Kind::TEXT_NOTE]),
            limit: Some(1),
            ..Filter::default()
        }],
    )
    .await;
    assert_eq!(limited, vec![newest.clone()]);

    let unlimited = rows(
        &repository,
        &[Filter {
            kinds: Some(vec![Kind::TEXT_NOTE]),
            ..Filter::default()
        }],
    )
    .await;
    assert_eq!(unlimited, vec![oldest, newest]);
}

#[tokio::test]
async fn count_by_filters_honours_the_filters() {
    let repository = InMemoryEventRepository::new();
    let note = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "note");
    let metadata = event(2, 1, 100, Kind::METADATA, Vec::new(), "{}");
    repository.create(&record(&note)).await.unwrap();
    repository.create(&record(&metadata)).await.unwrap();

    let count = repository
        .count_by_filters(&[Filter {
            kinds: Some(vec![Kind::TEXT_NOTE]),
            ..Filter::default()
        }])
        .await
        .unwrap();

    assert_eq!(count, 1);
}

#[tokio::test]
async fn delete_by_pubkey_and_ids_counts_soft_deleted_rows() {
    let repository = InMemoryEventRepository::new();
    let note = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "note");
    let vanish = event(2, 1, 100, Kind::REQUEST_TO_VANISH, Vec::new(), "vanish");
    repository.create(&record(&note)).await.unwrap();
    repository.create(&record(&vanish)).await.unwrap();

    let deleted = repository
        .delete_by_pubkey_and_ids(&author(1), &[note.id, vanish.id])
        .await
        .unwrap();

    assert_eq!(deleted, 1);
    assert_eq!(repository.live_events(), vec![vanish.clone()]);
    assert_eq!(
        repository.deletes(),
        vec![(author(1), vec![note.id, vanish.id])]
    );
}

#[tokio::test]
async fn delete_by_pubkey_and_ids_skips_a_deletion_request() {
    let repository = InMemoryEventRepository::new();
    let note = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "note");
    let request = event(2, 1, 100, Kind(5), Vec::new(), "request");
    repository.create(&record(&note)).await.unwrap();
    repository.create(&record(&request)).await.unwrap();

    let deleted = repository
        .delete_by_pubkey_and_ids(&author(1), &[note.id, request.id])
        .await
        .unwrap();

    assert_eq!(deleted, 1);
    assert_eq!(repository.live_events(), vec![request.clone()]);
}

#[tokio::test]
async fn delete_by_addresses_counts_soft_deleted_rows() {
    let repository = InMemoryEventRepository::new();
    let matching = event(
        1,
        1,
        100,
        Kind(30_023),
        vec![vec!["d".to_owned(), "post-1".to_owned()]],
        "matching",
    );
    let too_new = event(
        2,
        1,
        200,
        Kind(30_023),
        vec![vec!["d".to_owned(), "post-1".to_owned()]],
        "too new",
    );
    let other = event(
        3,
        1,
        100,
        Kind(30_023),
        vec![vec!["d".to_owned(), "post-2".to_owned()]],
        "other",
    );
    repository.create(&record(&matching)).await.unwrap();
    repository.create(&record(&too_new)).await.unwrap();
    repository.create(&record(&other)).await.unwrap();

    let deleted = repository
        .delete_by_addresses(&author(1), &[(Kind(30_023), "post-1".to_owned())], 150)
        .await
        .unwrap();

    assert_eq!(deleted, 1);
    assert_eq!(repository.live_events(), vec![too_new, other]);
    assert_eq!(
        repository.address_deletes(),
        vec![(author(1), Kind(30_023), "post-1".to_owned(), 150)]
    );
}

#[tokio::test]
async fn delete_by_pubkey_except_kinds_counts_soft_deleted_rows() {
    let repository = InMemoryEventRepository::new();
    let note = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "note");
    let contact = event(2, 1, 100, Kind::CONTACT_LIST, Vec::new(), "");
    repository.create(&record(&note)).await.unwrap();
    repository.create(&record(&contact)).await.unwrap();

    let deleted = repository
        .delete_by_pubkey_except_kinds(&author(1), &[Kind::CONTACT_LIST])
        .await
        .unwrap();

    assert_eq!(deleted, 1);
    assert_eq!(repository.live_events(), vec![contact]);
    assert_eq!(
        repository.delete_except_kinds_calls(),
        vec![(author(1), vec![Kind::CONTACT_LIST])]
    );
}

#[tokio::test]
async fn event_create_gate_holds_the_create_until_a_permit() {
    const TIMEOUT: Duration = Duration::from_secs(5);

    let repository = InMemoryEventRepository::new();
    let gate = repository.gate_creates();
    let stored = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "held");
    let record = record(&stored);

    let task = {
        let repository = Arc::clone(&repository);
        let record = record.clone();
        tokio::spawn(async move { repository.create(&record).await })
    };

    tokio::time::timeout(TIMEOUT, repository.create_started())
        .await
        .expect("the create starts");
    assert_eq!(repository.creates_started(), 1);
    assert!(repository.events().is_empty());
    assert!(!task.is_finished(), "the gate holds the create");

    gate.add_permits(1);

    assert_eq!(task.await.unwrap().unwrap(), 1);
    assert_eq!(repository.events(), vec![stored]);
    assert_eq!(repository.creates(), vec![record]);
}

#[tokio::test]
async fn event_create_gate_signals_and_counts_every_started_create() {
    const TIMEOUT: Duration = Duration::from_secs(5);

    let repository = InMemoryEventRepository::new();
    let gate = repository.gate_creates();
    let first = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "first");
    let second = event(2, 1, 200, Kind::TEXT_NOTE, Vec::new(), "second");

    let first_task = {
        let repository = Arc::clone(&repository);
        let record = record(&first);
        tokio::spawn(async move { repository.create(&record).await })
    };
    tokio::time::timeout(TIMEOUT, repository.create_started())
        .await
        .expect("the first create starts");
    assert_eq!(repository.creates_started(), 1);

    let second_task = {
        let repository = Arc::clone(&repository);
        let record = record(&second);
        tokio::spawn(async move { repository.create(&record).await })
    };
    tokio::time::timeout(TIMEOUT, repository.create_started())
        .await
        .expect("the second create starts");
    assert_eq!(repository.creates_started(), 2);
    assert!(repository.events().is_empty());

    gate.add_permits(2);

    assert_eq!(first_task.await.unwrap().unwrap(), 1);
    assert_eq!(second_task.await.unwrap().unwrap(), 1);
    assert_eq!(repository.events().len(), 2);

    let ungated = InMemoryEventRepository::new();
    let immediate = event(3, 1, 300, Kind::TEXT_NOTE, Vec::new(), "immediate");
    assert_eq!(ungated.creates_started(), 0);
    assert_eq!(ungated.create(&record(&immediate)).await.unwrap(), 1);
    assert_eq!(ungated.creates_started(), 1);
    assert_eq!(ungated.events(), vec![immediate]);
}

#[tokio::test]
async fn delete_by_criteria_counts_removed_rows() {
    let repository = InMemoryEventRepository::new();
    let old = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "old");
    let fresh = event(2, 1, 300, Kind::TEXT_NOTE, Vec::new(), "fresh");
    repository.create(&record(&old)).await.unwrap();
    repository.create(&record(&fresh)).await.unwrap();

    let criteria = EventCleanCriteria {
        before: Some(200),
        kinds: None,
    };
    assert_eq!(repository.count_by_criteria(&criteria).await.unwrap(), 1);
    assert_eq!(repository.delete_by_criteria(&criteria).await.unwrap(), 1);
    assert_eq!(repository.events(), vec![fresh]);
}

#[tokio::test]
async fn delete_expired_and_retained_answers_counts_and_records_the_call() {
    let repository = InMemoryEventRepository::new();
    let counts = EventPurgeCounts {
        deleted: 2,
        expired: 3,
        retained: 4,
    };
    repository.answers_purge_counts(counts);
    let options = EventRetentionOptions {
        max_days: Some(7),
        ..EventRetentionOptions::default()
    };

    assert_eq!(
        repository
            .delete_expired_and_retained(&options)
            .await
            .unwrap(),
        counts
    );
    assert_eq!(repository.purge_calls(), vec![options]);
}

#[tokio::test]
async fn failure_hooks_inject_errors() {
    let failing_create = InMemoryEventRepository::new();
    failing_create.fail_create(true);
    let row = record(&event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "note"));
    assert!(failing_create.create(&row).await.is_err());

    let failing_upsert = InMemoryEventRepository::new();
    failing_upsert.fail_upsert(UpsertFailure::Unavailable);
    assert!(failing_upsert.upsert(&row).await.is_err());

    let failing_count = InMemoryEventRepository::new();
    failing_count.fail_count();
    assert!(failing_count.count_by_filters(&[]).await.is_err());

    let failing_reads = InMemoryEventRepository::new();
    failing_reads.fail_reads(true);
    let mut stream = failing_reads.find_by_filters(&[]).await.unwrap();
    assert!(stream.next().await.unwrap().is_err());

    let failing_delete = InMemoryEventRepository::new();
    failing_delete.fail_delete();
    assert!(
        failing_delete
            .delete_by_pubkey_and_ids(&author(1), &[row.event.id])
            .await
            .is_err()
    );

    let failing_find = InMemoryEventRepository::new();
    failing_find.fail_find_stored();
    assert!(failing_find.find_stored(&row.event.id).await.is_err());
}

#[tokio::test]
async fn recorders_track_creates_upserts_reads_and_live_rows() {
    let repository = InMemoryEventRepository::new();
    let stored = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "stored");
    repository.create(&record(&stored)).await.unwrap();
    repository
        .upsert(&record(&event(2, 1, 200, Kind::METADATA, Vec::new(), "{}")))
        .await
        .unwrap();
    let _ = rows(&repository, &[]).await;

    assert_eq!(repository.events().len(), 2);
    assert_eq!(repository.live_events().len(), 2);
    assert_eq!(repository.creates().len(), 1);
    assert_eq!(repository.upserts().len(), 1);
    assert_eq!(repository.reads(), 1);
}

#[tokio::test]
async fn declared_page_bound_caps_each_filter_page() {
    let repository = InMemoryEventRepository::new();
    let first = event(1, 1, 100, Kind::TEXT_NOTE, Vec::new(), "first");
    let second = event(2, 1, 200, Kind::TEXT_NOTE, Vec::new(), "second");
    repository.create(&record(&first)).await.unwrap();
    repository.create(&record(&second)).await.unwrap();

    repository.declare_page_bound(1);
    assert_eq!(repository.page_bound(), 1);
    assert_eq!(
        rows(&repository, &[Filter::default()]).await.len(),
        1,
        "a filter page is capped at the declared bound"
    );

    repository.declare_page_bound(0);
    assert_eq!(repository.page_bound(), nostream_storage::MAX_PAGE_ROWS);
    assert_eq!(rows(&repository, &[Filter::default()]).await.len(), 2);
}

#[tokio::test]
async fn user_double_merges_writes_and_records_calls() {
    let repository = InMemoryUserRepository::new();
    let now = Utc::now();
    let first = author(1);
    let second = author(2);
    repository.insert(User {
        pubkey: first,
        is_admitted: true,
        is_vanished: false,
        balance: 0,
        created_at: now,
        updated_at: now,
    });

    let patch = UserPatch {
        pubkey: first,
        is_admitted: FieldUpdate::Absent,
        is_vanished: FieldUpdate::Set(true),
        tos_accepted_at: FieldUpdate::Absent,
    };
    assert_eq!(repository.upsert(&patch).await.unwrap(), 1);
    assert_eq!(repository.upserts(), vec![patch]);
    assert!(repository.is_vanished(&first).await.unwrap());

    repository.admit_user(&second, now).await.unwrap();
    assert_eq!(repository.admitted(), vec![(second, now)]);
    assert_eq!(
        repository.find_admitted_pubkeys(10).await.unwrap(),
        vec![second],
        "the admitted scan drops the vanished row"
    );
    assert_eq!(repository.admitted_queries(), vec![10]);

    repository.set_vanished(&second, true).await.unwrap();
    assert_eq!(repository.vanish_calls(), vec![(second, true)]);

    let failing = InMemoryUserRepository::new();
    failing.fail_reads();
    assert!(failing.find_by_pubkey(&first).await.is_err());
}

#[tokio::test]
async fn dvm_job_double_mutates_rows_and_records_calls() {
    let repository = InMemoryDvmJobRepository::new();
    let id = EventId::from_byte_array([9; 32]);
    let requester = author(1);

    let job = repository
        .create(&id, &requester, Kind(5100))
        .await
        .unwrap();
    assert_eq!(repository.jobs(), vec![job.clone()]);
    assert_eq!(repository.find_by_id(&id).await.unwrap(), Some(job));

    let pending = repository.find_pending_jobs(10, None).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(repository.pending_calls(), vec![(10, None)]);

    assert!(repository.assign_worker(&id, 2).await.unwrap());
    assert_eq!(repository.assigned(), vec![(id, 2)]);

    let result_id = EventId::from_byte_array([10; 32]);
    let update = DvmJobUpdate {
        id,
        status: DvmJobStatus::Completed,
        result_event_id: FieldUpdate::Set(result_id),
        error: FieldUpdate::Absent,
    };
    let updated = repository.update_status(&update).await.unwrap().unwrap();
    assert_eq!(repository.updates(), vec![update]);
    assert_eq!(updated.status, DvmJobStatus::Completed);
    assert_eq!(updated.result_event_id, Some(result_id));

    let failing = InMemoryDvmJobRepository::new();
    failing.fail_writes();
    assert!(failing.create(&id, &requester, Kind(5100)).await.is_err());
}

#[tokio::test]
async fn dvm_job_double_failed_writes_leave_the_job_unchanged() {
    let repository = InMemoryDvmJobRepository::new();
    let id = EventId::from_byte_array([11; 32]);
    let requester = author(1);
    let job = repository
        .create(&id, &requester, Kind(5100))
        .await
        .unwrap();

    repository.fail_writes();

    assert!(repository.assign_worker(&id, 2).await.is_err());
    assert_eq!(repository.find_by_id(&id).await.unwrap(), Some(job.clone()));
    assert!(repository.assigned().is_empty());

    let update = DvmJobUpdate {
        id,
        status: DvmJobStatus::Completed,
        result_event_id: FieldUpdate::Set(EventId::from_byte_array([12; 32])),
        error: FieldUpdate::Absent,
    };
    assert!(repository.update_status(&update).await.is_err());
    assert_eq!(repository.find_by_id(&id).await.unwrap(), Some(job));
    assert!(repository.updates().is_empty());
}

#[tokio::test]
async fn nip05_double_serves_pending_and_stored_rows_and_records_calls() {
    let repository = InMemoryNip05Repository::new();
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let verification = |pubkey: u8, last_checked: i64| Nip05Verification {
        pubkey: author(pubkey),
        nip05: format!("user{pubkey}@example.com"),
        domain: "example.com".to_owned(),
        is_verified: true,
        last_verified_at: Some(now),
        last_checked_at: DateTime::from_timestamp(last_checked, 0).unwrap(),
        failure_count: 0,
        created_at: now,
        updated_at: now,
    };

    let first = verification(1, 1_700_000_000);
    repository.insert(first.clone());
    assert_eq!(
        repository.find_by_pubkey(&first.pubkey).await.unwrap(),
        Some(first.clone())
    );

    repository.set_pending(vec![first.clone()]);
    let pending = repository
        .find_pending_verifications(86_400_000, 20, 1)
        .await
        .unwrap();
    assert_eq!(pending, vec![first.clone()]);
    assert_eq!(repository.pending_calls(), vec![(86_400_000, 20, 1)]);

    let older = verification(2, 1_600_000_000);
    repository.insert(older);
    let mut updated = first.clone();
    updated.failure_count = 1;
    repository.upsert(&updated).await.unwrap();
    assert_eq!(repository.upserts(), vec![updated.clone()]);
    assert_eq!(
        repository.find_by_pubkey(&updated.pubkey).await.unwrap(),
        Some(updated.clone())
    );

    let listed = repository.list_verifications(10).await.unwrap();
    assert_eq!(listed.first().unwrap().pubkey, updated.pubkey);
    assert_eq!(
        repository.delete_by_pubkey(&updated.pubkey).await.unwrap(),
        1
    );
    assert_eq!(
        repository.find_by_pubkey(&updated.pubkey).await.unwrap(),
        None
    );

    let failing = InMemoryNip05Repository::new();
    failing.fail_reads();
    assert!(failing.find_by_pubkey(&updated.pubkey).await.is_err());
}
