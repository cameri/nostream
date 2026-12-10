//! The streaming event importer: the JSONL and array readers, the counters and the batch
//! persister's routing.
//!
//! Mirrors `test/unit/services/event-import-service.spec.ts`.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::sync::Arc;

use nostream_core::{Event, Kind, Signature};
use nostream_relay::strategies::delete::{DeletionRefusal, deletion_targets};
use nostream_services::services::event_import_service::{
    EventBatchPersister, EventImportLineError, EventImportService, EventImportStats, ImportOptions,
    LineErrorSink, PersistedBatch, RepositoryEventPersister,
};
use nostream_services::testing::{self, InMemoryEventRepository, RecordingPersister};
use tokio::io::BufReader;

/// The trait-object views the service and the persister take.
fn service(persister: &Arc<RecordingPersister>) -> EventImportService {
    let cloned = Arc::clone(persister);

    EventImportService::new(cloned)
}

fn repository_persister(repository: &Arc<InMemoryEventRepository>) -> RepositoryEventPersister {
    let cloned = Arc::clone(repository);

    RepositoryEventPersister::new(cloned)
}

/// A signed, schema-valid text note.
fn valid_event() -> Event {
    testing::signed_event(&[1; 32], Kind::TEXT_NOTE, vec![], "hello")
}

fn line(event: &Event) -> String {
    serde_json::to_string(event).expect("serialize")
}

fn tagged(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

#[tokio::test]
async fn jsonl_imports_in_default_sized_batches() {
    let persister = RecordingPersister::new();
    let service = service(&persister);
    let serialized = line(&valid_event());
    let input = vec![serialized.as_str(); 2_500].join("\n");

    let stats = service
        .import_jsonl(BufReader::new(input.as_bytes()), &ImportOptions::default())
        .await
        .expect("import");

    assert_eq!(
        stats,
        EventImportStats {
            processed: 2_500,
            inserted: 2_500,
            skipped: 0,
            errors: 0,
            refused_deletions: 0,
        }
    );
    let sizes: Vec<usize> = persister.batches().iter().map(std::vec::Vec::len).collect();
    assert_eq!(sizes, [1_000, 1_000, 500]);
}

#[tokio::test]
async fn a_bad_line_is_counted_and_the_import_continues() {
    let persister = RecordingPersister::new();
    let service = service(&persister);
    let sink = RefCell::new(LineErrorSink::default());
    let mut input = vec!["not json"; 21].join("\n");
    input.push('\n');
    input.push_str(&line(&valid_event()));

    let on_line_error = |error: &EventImportLineError| {
        sink.borrow_mut().record(error);
    };
    let options = ImportOptions {
        batch_size: 1_000,
        on_line_error: Some(&on_line_error),
        on_progress: None,
    };

    let stats = service
        .import_jsonl(BufReader::new(input.as_bytes()), &options)
        .await
        .expect("a bad line does not stop the import");

    assert_eq!(stats.processed, 22);
    assert_eq!(stats.errors, 21);
    assert_eq!(stats.inserted, 1);
    assert_eq!(persister.batches().len(), 1, "the valid line still landed");

    let sink = sink.into_inner();
    assert_eq!(sink.printed.len(), 20, "at most 20 line errors are printed");
    assert_eq!(sink.suppressed, 1);
}

#[tokio::test]
async fn the_array_reader_flushes_before_a_parse_error_surfaces() {
    let persister = RecordingPersister::new();
    let service = service(&persister);
    let input = format!("[{}, nope]", line(&valid_event()));
    let options = ImportOptions {
        batch_size: 1,
        on_line_error: None,
        on_progress: None,
    };

    let error = service
        .import_json_array(input.as_bytes(), &options)
        .await
        .expect_err("a malformed element fails the import");

    assert!(
        error.to_string().starts_with("Invalid JSON array input: "),
        "{error}"
    );
    assert_eq!(
        persister.batches().len(),
        1,
        "the first element was persisted before the second failed to parse"
    );
}

#[tokio::test]
async fn a_non_array_input_is_refused() {
    let persister = RecordingPersister::new();
    let service = service(&persister);

    let error = service
        .import_json_array(&b"{\"a\":1}"[..], &ImportOptions::default())
        .await
        .expect_err("an object is not an array");

    assert_eq!(
        error.to_string(),
        "Invalid JSON array input: expected `[`, found `{`"
    );
}

#[tokio::test]
async fn an_event_larger_than_many_reads_imports_from_an_array() {
    // Long content full of the bytes that could be mistaken for an element's end.
    let content = r#"]}"\,{["#.repeat(40 * 1024);
    let large = testing::signed_event(&[1; 32], Kind::TEXT_NOTE, vec![], &content);
    let small = valid_event();
    let input = format!("[{},{}]", line(&large), line(&small));
    assert!(
        input.len() > 300 * 1024,
        "the element spans many 8 KiB reads"
    );
    let persister = RecordingPersister::new();
    let service = service(&persister);

    let stats = service
        .import_json_array(input.as_bytes(), &ImportOptions::default())
        .await
        .expect("import");

    assert_eq!(
        stats,
        EventImportStats {
            processed: 2,
            inserted: 2,
            skipped: 0,
            errors: 0,
            refused_deletions: 0,
        }
    );
    assert_eq!(persister.batches(), [vec![large, small]]);
}

#[tokio::test]
async fn a_json_array_reports_the_same_counters_as_jsonl() {
    let persister = RecordingPersister::new();
    let service = service(&persister);
    let serialized = line(&valid_event());
    let input = format!("[{}]", vec![serialized.as_str(); 2_500].join(","));

    let stats = service
        .import_json_array(input.as_bytes(), &ImportOptions::default())
        .await
        .expect("import");

    assert_eq!(
        stats,
        EventImportStats {
            processed: 2_500,
            inserted: 2_500,
            skipped: 0,
            errors: 0,
            refused_deletions: 0,
        }
    );
    let sizes: Vec<usize> = persister.batches().iter().map(std::vec::Vec::len).collect();
    assert_eq!(sizes, [1_000, 1_000, 500]);
}

#[tokio::test]
async fn an_impossible_insert_count_fails_the_import() {
    let serialized = line(&valid_event());
    let input = [serialized.as_str(); 4].join("\n");

    for (count, message) in [
        (-1.0, "Invalid insert count (-1) for batch size 2"),
        (1.5, "Invalid insert count (1.5) for batch size 2"),
        (3.0, "Invalid insert count (3) for batch size 2"),
    ] {
        let persister = RecordingPersister::new();
        persister.return_count(count);
        let service = service(&persister);
        let options = ImportOptions {
            batch_size: 2,
            on_line_error: None,
            on_progress: None,
        };

        let error = service
            .import_jsonl(BufReader::new(input.as_bytes()), &options)
            .await
            .expect_err("an impossible count fails the flush");

        assert_eq!(error.to_string(), message);
        assert_eq!(
            persister.batches().len(),
            1,
            "no flush follows a rejected one"
        );
    }
}

async fn persist(persister: &RepositoryEventPersister, events: &[Event]) -> f64 {
    persist_batch(persister, events).await.inserted
}

async fn persist_batch(persister: &RepositoryEventPersister, events: &[Event]) -> PersistedBatch {
    EventBatchPersister::persist(persister, events)
        .await
        .expect("persist")
}

#[tokio::test]
async fn the_persister_routes_ephemeral_delete_and_replaceable_events() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);

    // Ephemeral rows are never written.
    let ephemeral = testing::signed_event(&[2; 32], Kind(20_001), vec![], "ephemeral");
    assert_eq!(
        persist(&persister, std::slice::from_ref(&ephemeral)).await,
        0.0
    );
    assert!(repository.creates().is_empty());
    let written_ids: Vec<String> = repository
        .create_many_calls()
        .into_iter()
        .chain(repository.upsert_many_calls())
        .flatten()
        .map(|record| record.event.id.to_string())
        .collect();
    assert!(
        !written_ids.contains(&ephemeral.id.to_string()),
        "an ephemeral event is never written"
    );

    // A delete flushes what is pending, deletes its 64-hex `e` ids and stores itself.
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let regular = testing::signed_event(&[3; 32], Kind::TEXT_NOTE, vec![], "regular");
    let replaceable = testing::signed_event(&[3; 32], Kind::METADATA, vec![], "{}");
    let deletable = "ab".repeat(32);
    let delete = testing::signed_event(
        &[3; 32],
        Kind::DELETE,
        vec![
            tagged(&["e", &deletable]),
            tagged(&["e", &"AB".repeat(32)]),
            tagged(&["e", "abcd"]),
        ],
        "",
    );

    let inserted = persist(
        &persister,
        &[regular.clone(), replaceable.clone(), delete.clone()],
    )
    .await;

    let create_batches = repository.create_many_calls();
    assert_eq!(create_batches.len(), 2, "the regular row flushes first");
    assert_eq!(create_batches[0].len(), 1);
    assert_eq!(create_batches[0][0].event.id, regular.id);
    assert!(create_batches[1].is_empty(), "nothing regular is left over");

    let upsert_batches = repository.upsert_many_calls();
    assert_eq!(upsert_batches.len(), 2);
    assert_eq!(upsert_batches[0][0].event.id, replaceable.id);

    assert_eq!(
        repository.deletes(),
        [(delete.pubkey, vec![deletable.parse().expect("a 64-hex id")])],
        "only 64 lowercase hex `e` tags are soft-deleted"
    );
    assert_eq!(repository.creates().len(), 1);
    assert_eq!(repository.creates()[0].event.id, delete.id);
    assert_eq!(inserted, 3.0);

    // Replaceable and parameterized-replaceable rows are upserted.
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let metadata = testing::signed_event(&[4; 32], Kind::METADATA, vec![], "{}");
    let parameterized = testing::signed_event(
        &[4; 32],
        Kind(30_001),
        vec![tagged(&["d", "first"]), tagged(&["d", "second"])],
        "",
    );

    persist(&persister, &[metadata.clone(), parameterized.clone()]).await;

    let upserted: Vec<Event> = repository
        .upsert_many_calls()
        .into_iter()
        .flatten()
        .map(|record| record.event)
        .collect();
    assert_eq!(
        upserted.iter().map(|event| event.id).collect::<Vec<_>>(),
        [metadata.id, parameterized.id]
    );
    let records: Vec<_> = repository
        .upsert_many_calls()
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(
        records[1].event_deduplication,
        Some(vec![serde_json::Value::String("first".to_owned())]),
        "the first `d` tag wins"
    );
}

/// The author a deletion test signs with, and the 64-hex pubkey its `a` tags must name.
const DELETER: [u8; 32] = [5; 32];

fn deleter_pubkey() -> String {
    testing::signed_event(&DELETER, Kind::TEXT_NOTE, vec![], "")
        .pubkey
        .to_string()
}

/// The `index`th distinct 64-hex event id an `e` tag can name.
fn nth_id(index: usize) -> String {
    format!("{index:064x}")
}

/// A kind-5 that names an article only by address deletes it by address, as the live relay's
/// delete arm does, and is stored itself. Before #1097 the import applied `e` targets alone, so
/// this request was stored and its article stayed readable.
#[tokio::test]
async fn an_imported_deletion_with_only_a_tags_deletes_by_address() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let address = format!("30023:{}:post-1", deleter_pubkey());
    let delete = testing::signed_event(&DELETER, Kind::DELETE, vec![tagged(&["a", &address])], "");

    let inserted = persist(&persister, std::slice::from_ref(&delete)).await;

    assert_eq!(
        repository.address_deletes(),
        [(
            delete.pubkey,
            vec![(Kind(30_023), "post-1".to_owned())],
            delete.created_at
        )],
        "the address is deleted, bounded by the request's created_at"
    );
    assert!(repository.deletes().is_empty(), "no `e` tags, no id delete");
    assert_eq!(repository.creates().len(), 1);
    assert_eq!(repository.creates()[0].event.id, delete.id);
    assert_eq!(inserted, 1.0);
}

/// A request carrying both shapes deletes through both arms and is stored once.
#[tokio::test]
async fn an_imported_deletion_with_e_and_a_tags_deletes_through_both_arms() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let address = format!("30023:{}:post-1", deleter_pubkey());
    let delete = testing::signed_event(
        &DELETER,
        Kind::DELETE,
        vec![tagged(&["e", &nth_id(1)]), tagged(&["a", &address])],
        "",
    );

    let inserted = persist(&persister, std::slice::from_ref(&delete)).await;

    assert_eq!(
        repository.deletes(),
        [(delete.pubkey, vec![nth_id(1).parse().expect("a 64-hex id")])]
    );
    assert_eq!(
        repository.address_deletes(),
        [(
            delete.pubkey,
            vec![(Kind(30_023), "post-1".to_owned())],
            delete.created_at
        )]
    );
    assert_eq!(repository.creates().len(), 1);
    assert_eq!(inserted, 1.0);
}

/// The import reads an `a` tag by the live arm's rules: another author's address, a
/// non-addressable kind and a malformed value name nothing, and repeats collapse to one.
#[tokio::test]
async fn an_imported_deletion_reads_a_tags_by_the_live_rules() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let own = deleter_pubkey();
    let other = testing::signed_event(&[6; 32], Kind::TEXT_NOTE, vec![], "")
        .pubkey
        .to_string();
    let delete = testing::signed_event(
        &DELETER,
        Kind::DELETE,
        vec![
            tagged(&["a", &format!("30023:{other}:theirs")]),
            tagged(&["a", &format!("0:{own}:")]),
            tagged(&["a", "not-an-address"]),
            tagged(&["a", &format!("30023:{own}:mine")]),
            tagged(&["a", &format!("30023:{own}:mine")]),
        ],
        "",
    );

    persist(&persister, std::slice::from_ref(&delete)).await;

    assert_eq!(
        repository.address_deletes(),
        [(
            delete.pubkey,
            vec![(Kind(30_023), "mine".to_owned())],
            delete.created_at
        )],
        "only the author's own addressable address, once"
    );
}

/// Repeated `e` tags collapse to one id, as they do on the live arm since #1090.
#[tokio::test]
async fn an_imported_deletion_names_each_distinct_event_id_once() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let tags: Vec<Vec<String>> = (0..1_000).map(|_| tagged(&["e", &nth_id(7)])).collect();
    let delete = testing::signed_event(&DELETER, Kind::DELETE, tags, "");

    persist(&persister, std::slice::from_ref(&delete)).await;

    assert_eq!(
        repository.deletes(),
        [(delete.pubkey, vec![nth_id(7).parse().expect("a 64-hex id")])]
    );
}

/// A request the live relay would refuse for naming more than 100 distinct event ids is not
/// applied by the import either: nothing is deleted, the request is not stored, and it is counted
/// as skipped rather than inserted, and reported as refused (#1202). The rows around it still
/// import.
#[tokio::test]
async fn an_imported_deletion_over_the_event_id_cap_is_skipped() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let regular = testing::signed_event(&DELETER, Kind::TEXT_NOTE, vec![], "regular");
    let tags: Vec<Vec<String>> = (0..101)
        .map(|index| tagged(&["e", &nth_id(index)]))
        .collect();
    let delete = testing::signed_event(&DELETER, Kind::DELETE, tags, "");

    let persisted = persist_batch(&persister, &[regular.clone(), delete]).await;

    assert!(repository.deletes().is_empty(), "nothing is deleted");
    assert!(repository.address_deletes().is_empty());
    assert!(repository.creates().is_empty(), "the request is not stored");
    assert_eq!(
        persisted,
        PersistedBatch {
            inserted: 1.0,
            refused_deletions: 1,
        },
        "only the regular row is written, and the request is reported as refused"
    );
}

/// The same for a request naming more than 100 distinct addresses: refused as a whole, so its
/// `e` targets are not applied either.
#[tokio::test]
async fn an_imported_deletion_over_the_address_cap_is_skipped() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let own = deleter_pubkey();
    let mut tags: Vec<Vec<String>> = (0..101)
        .map(|index| tagged(&["a", &format!("30023:{own}:post-{index}")]))
        .collect();
    tags.push(tagged(&["e", &nth_id(1)]));
    let delete = testing::signed_event(&DELETER, Kind::DELETE, tags, "");

    let persisted = persist_batch(&persister, std::slice::from_ref(&delete)).await;

    assert!(repository.deletes().is_empty());
    assert!(repository.address_deletes().is_empty());
    assert!(repository.creates().is_empty());
    assert_eq!(
        persisted,
        PersistedBatch {
            inserted: 0.0,
            refused_deletions: 1,
        }
    );
}

/// The caps are "more than 100": a request naming exactly 100 distinct event ids is applied and
/// stored, and nothing is refused.
#[tokio::test]
async fn an_imported_deletion_at_the_event_id_cap_is_applied() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let tags: Vec<Vec<String>> = (0..100)
        .map(|index| tagged(&["e", &nth_id(index)]))
        .collect();
    let delete = testing::signed_event(&DELETER, Kind::DELETE, tags, "");

    let persisted = persist_batch(&persister, std::slice::from_ref(&delete)).await;

    let deletes = repository.deletes();
    assert_eq!(deletes.len(), 1, "one id delete for the request");
    assert_eq!(deletes[0].0, delete.pubkey);
    assert_eq!(deletes[0].1.len(), 100, "every id is applied");
    assert!(repository.address_deletes().is_empty());
    assert_eq!(repository.creates().len(), 1, "the request is stored");
    assert_eq!(
        persisted,
        PersistedBatch {
            inserted: 1.0,
            refused_deletions: 0,
        }
    );
}

/// The same boundary for addresses: exactly 100 distinct addresses are applied and stored.
#[tokio::test]
async fn an_imported_deletion_at_the_address_cap_is_applied() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let own = deleter_pubkey();
    let tags: Vec<Vec<String>> = (0..100)
        .map(|index| tagged(&["a", &format!("30023:{own}:post-{index}")]))
        .collect();
    let delete = testing::signed_event(&DELETER, Kind::DELETE, tags, "");

    let persisted = persist_batch(&persister, std::slice::from_ref(&delete)).await;

    let address_deletes = repository.address_deletes();
    assert_eq!(
        address_deletes.len(),
        1,
        "one address delete for the request"
    );
    assert_eq!(address_deletes[0].0, delete.pubkey);
    assert_eq!(address_deletes[0].1.len(), 100, "every address is applied");
    assert_eq!(address_deletes[0].2, delete.created_at);
    assert!(repository.deletes().is_empty());
    assert_eq!(repository.creates().len(), 1, "the request is stored");
    assert_eq!(
        persisted,
        PersistedBatch {
            inserted: 1.0,
            refused_deletions: 0,
        }
    );
}

/// A request over both caps is refused once, not once per cap, and by the address cap: that
/// check runs first, so the live arm answers with the address message. Nothing else pinned the
/// order.
#[tokio::test]
async fn an_imported_deletion_over_both_caps_is_refused_once_by_the_address_cap() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let own = deleter_pubkey();
    let mut tags: Vec<Vec<String>> = (0..101)
        .map(|index| tagged(&["a", &format!("30023:{own}:post-{index}")]))
        .collect();
    tags.extend((0..101).map(|index| tagged(&["e", &nth_id(index)])));
    let delete = testing::signed_event(&DELETER, Kind::DELETE, tags, "");

    assert_eq!(
        deletion_targets(&delete),
        Err(DeletionRefusal::TooManyAddresses),
        "the address cap is checked before the event id cap"
    );

    let persisted = persist_batch(&persister, std::slice::from_ref(&delete)).await;

    assert!(repository.deletes().is_empty());
    assert!(repository.address_deletes().is_empty());
    assert!(repository.creates().is_empty());
    assert_eq!(
        persisted,
        PersistedBatch {
            inserted: 0.0,
            refused_deletions: 1,
        }
    );
}

/// The run's summary carries the refusals out of every batch, and each one stays a skipped row
/// too, so processed = inserted + skipped + errors still holds.
#[tokio::test]
async fn a_refused_deletion_is_counted_in_the_run_summary() {
    let repository = InMemoryEventRepository::new();
    let service = EventImportService::new(Arc::new(repository_persister(&repository)));
    let regular = testing::signed_event(&DELETER, Kind::TEXT_NOTE, vec![], "regular");
    let over_cap = |content: &str| {
        let tags: Vec<Vec<String>> = (0..101)
            .map(|index| tagged(&["e", &nth_id(index)]))
            .collect();

        testing::signed_event(&DELETER, Kind::DELETE, tags, content)
    };
    let input = [
        line(&regular),
        line(&over_cap("first")),
        line(&over_cap("second")),
    ]
    .join("\n");
    let options = ImportOptions {
        batch_size: 2,
        on_line_error: None,
        on_progress: None,
    };

    let stats = service
        .import_jsonl(BufReader::new(input.as_bytes()), &options)
        .await
        .expect("a refused deletion is not an import failure");

    assert_eq!(
        stats,
        EventImportStats {
            processed: 3,
            inserted: 1,
            skipped: 2,
            errors: 0,
            refused_deletions: 2,
        },
        "one refusal in each of the two batches"
    );
}

#[tokio::test]
async fn the_persister_enriches_deduplication_and_expiration() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);

    let no_tag = testing::signed_event(&[5; 32], Kind(30_002), vec![], "");
    let empty_tag = testing::signed_event(&[5; 32], Kind(30_003), vec![tagged(&["d", ""])], "");
    let expiring = testing::signed_event(
        &[5; 32],
        Kind::TEXT_NOTE,
        vec![tagged(&["expiration", "1700003600"])],
        "expires",
    );

    persist(&persister, &[no_tag, empty_tag, expiring]).await;

    let batches = repository.upsert_many_calls();
    let upserted = &batches[0];
    assert_eq!(
        upserted[0].event_deduplication,
        Some(vec![serde_json::Value::String(String::new())])
    );
    assert_eq!(
        upserted[1].event_deduplication,
        Some(vec![serde_json::Value::String(String::new())])
    );

    let created: Vec<_> = repository
        .create_many_calls()
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].expires_at, Some(1_700_003_600));
}

#[tokio::test]
async fn validation_rejects_the_id_the_signature_and_an_unknown_key() {
    let persister = RecordingPersister::new();
    let service = service(&persister);

    let mut tampered = valid_event();
    tampered.id = nostream_core::EventId::from_byte_array([0; 32]);

    let mut bad_signature = valid_event();
    let mut bytes = *bad_signature.sig.as_bytes();
    bytes[0] ^= 0xff;
    bad_signature.sig = Signature::from_byte_array(bytes);

    let mut value = serde_json::to_value(valid_event()).expect("to value");
    value
        .as_object_mut()
        .expect("an object")
        .insert("extra".to_owned(), serde_json::Value::Bool(true));
    let unknown_key = serde_json::to_string(&value).expect("serialize");

    let input = [line(&tampered), line(&bad_signature), unknown_key].join("\n");

    let reasons: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let on_line_error =
        |error: &EventImportLineError| reasons.borrow_mut().push(error.reason.clone());
    let options = ImportOptions {
        batch_size: 1_000,
        on_line_error: Some(&on_line_error),
        on_progress: None,
    };

    let stats = service
        .import_jsonl(BufReader::new(input.as_bytes()), &options)
        .await
        .expect("bad events are line errors, not import failures");

    assert_eq!(stats.errors, 3);
    assert_eq!(stats.inserted, 0);
    assert!(
        persister.batches().is_empty(),
        "a rejected event never reaches the persister"
    );

    let reasons = reasons.into_inner();
    assert_eq!(reasons[0], "invalid: event id does not match");
    assert_eq!(reasons[1], "invalid: event signature verification failed");
    assert!(
        reasons[2].contains("unknown field `extra`"),
        "the schema's own message names the unknown key: {}",
        reasons[2]
    );
}

/// An event of `secret`'s with a chosen `created_at`.
fn at(
    secret: &[u8; 32],
    created_at: i64,
    kind: Kind,
    tags: Vec<Vec<String>>,
    content: &str,
) -> Event {
    let mut event = testing::signed_event(secret, kind, tags, content);
    event.created_at = created_at;
    nostream_core::crypto::sign_event(secret, &mut event).expect("sign");

    event
}

/// Postgres refuses to update the same row twice in one `INSERT ... ON CONFLICT DO UPDATE`
/// ("cannot affect row a second time"), so a file carrying two versions of one address must
/// resolve to one winner before the batch write.
#[tokio::test]
async fn two_versions_of_one_address_keep_the_newest_and_import() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);
    let service = EventImportService::new(Arc::new(persister));

    let address = vec![tagged(&["d", "profile"])];
    let older = at(
        &[6; 32],
        1_700_000_000,
        Kind(30_001),
        address.clone(),
        "older",
    );
    let newer = at(
        &[6; 32],
        1_700_000_100,
        Kind(30_001),
        address.clone(),
        "newer",
    );
    let sibling = at(
        &[6; 32],
        1_700_000_050,
        Kind(30_001),
        vec![tagged(&["d", "other"])],
        "other",
    );

    let input = [line(&older), line(&newer), line(&sibling)].join("\n");
    let stats = service
        .import_jsonl(BufReader::new(input.as_bytes()), &ImportOptions::default())
        .await
        .expect("one row per address is a valid batch");

    assert_eq!(stats.processed, 3);
    assert_eq!(stats.inserted, 2, "one row per conflict key");
    assert_eq!(stats.skipped, 1);

    // The batch carries every accepted record; the store keeps one row per conflict key.
    assert_eq!(
        repository.upsert_many_calls()[0].len(),
        3,
        "the caller no longer collapses; the store does"
    );

    let mut upserted: Vec<Event> = repository.events();
    upserted.sort_by_key(|event| event.content.clone());

    assert_eq!(upserted.len(), 2, "the two addresses are two rows");
    assert!(
        upserted.iter().any(|event| event.id == newer.id),
        "the newer version of one address wins"
    );
    assert!(
        !upserted.iter().any(|event| event.id == older.id),
        "the older version is dropped"
    );
}

/// An equal `created_at` is won by the smaller id, as the merge predicate decides.
#[tokio::test]
async fn an_equal_created_at_is_won_by_the_smaller_id() {
    let repository = InMemoryEventRepository::new();
    let persister = repository_persister(&repository);

    let address = vec![tagged(&["d", "profile"])];
    let first = at(
        &[7; 32],
        1_700_000_000,
        Kind(30_001),
        address.clone(),
        "first",
    );
    let second = at(&[7; 32], 1_700_000_000, Kind(30_001), address, "second");
    let (smaller, larger) = if first.id < second.id {
        (first, second)
    } else {
        (second, first)
    };

    assert_eq!(
        persist(&persister, &[larger.clone(), smaller.clone()]).await,
        1.0,
        "one row is written"
    );

    let upserted: Vec<Event> = repository.events();
    assert_eq!(upserted.len(), 1);
    assert_eq!(upserted[0].id, smaller.id);
}

#[tokio::test]
async fn the_array_reader_refuses_a_trailing_comma_and_trailing_content() {
    let serialized = line(&valid_event());

    for (input, expected) in [
        (format!("[{}]", serialized), None),
        (
            format!("[{} , ]", serialized),
            Some("Invalid JSON array input: expected an element after `,`"),
        ),
        (
            format!("[{},,{}]", serialized, serialized),
            Some("Invalid JSON array input: expected an element, found `,`"),
        ),
        (
            format!("[,{}]", serialized),
            Some("Invalid JSON array input: expected value"),
        ),
        (
            format!("[{}]garbage", serialized),
            Some("Invalid JSON array input: unexpected `g` after the closing `]`"),
        ),
    ] {
        let persister = RecordingPersister::new();
        let service = service(&persister);

        match expected {
            None => {
                let stats = service
                    .import_json_array(input.as_bytes(), &ImportOptions::default())
                    .await
                    .unwrap_or_else(|error| panic!("{input} should import: {error}"));
                assert_eq!(stats.processed, 1, "{input}");
            }
            Some(expected) => {
                let error = service
                    .import_json_array(input.as_bytes(), &ImportOptions::default())
                    .await
                    .expect_err("a malformed document is not an import");

                assert!(error.to_string().starts_with(expected), "{input}: {error}");
            }
        }
    }
}

#[tokio::test]
async fn an_empty_array_imports_nothing() {
    let persister = RecordingPersister::new();
    let service = service(&persister);

    let stats = service
        .import_json_array(&b"  [ ]  \n"[..], &ImportOptions::default())
        .await
        .expect("an empty array is a valid document");

    assert_eq!(stats, EventImportStats::default());
    assert!(persister.batches().is_empty());
}
