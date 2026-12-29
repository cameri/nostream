//! The NIP-05 record set the console pages through, and the re-verification that rewrites one
//! row whatever its outcome.
//!
//! | case | what it proves |
//! |---|---|
//! | `the_console_lists_the_stored_records` | a stored record is a listed row, newest check first |
//! | `a_mismatched_reverification_unverifies_the_record` | a definitive failure unverifies the saved row instead of leaving it verified |
//! | `an_errored_reverification_keeps_the_verified_row` | a transient failure keeps the previous verification and only counts the failure |
//! | `out_of_range_clock_mismatch_invalidates_the_row` | an unrepresentable clock still unverifies a mismatch, keeping stored timestamps, including a mid-fetch clock change |
//! | `out_of_range_clock_invalid_invalidates_the_row` | an unrepresentable clock still unverifies an invalid document |
//! | `out_of_range_clock_verified_and_error_keep_the_row` | an unrepresentable verified or transient result leaves the row unchanged |
//! | `out_of_range_clock_mismatch_saturates_the_failure_count` | the unrepresentable invalidation saturates at `i32::MAX` |
//! | `an_in_range_clock_reverification_stamps_the_row` | a representable clock, including zero, verifies and stamps the row |

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use common::{Fixture, NOW_MS, TestServer};
use nostream_core::Pubkey;
use nostream_core::clock::TestClock;
use nostream_core::error::CoreError;
use nostream_core::nip05::{FetchOutcome, Nip05Fetch};
use nostream_storage::repositories::Nip05Verification;
use nostream_storage::testing::InMemoryNip05Repository;

/// Where a scripted fetch finds the server's clock so it can move it mid-request.
type ClockSlot = Arc<Mutex<Option<Arc<TestClock>>>>;

/// A fetch seam with one scripted answer, so a verification outcome is chosen by the case.
/// When `move_clock_to` is set, the fetch moves the server's clock as it answers, modelling a
/// clock that becomes unrepresentable while the fetch is in flight.
struct ScriptedFetch {
    status: u16,
    body: String,
    move_clock_to: Option<(ClockSlot, u64)>,
}

impl Nip05Fetch for ScriptedFetch {
    fn get<'a>(
        &'a self,
        _url: &'a str,
        _timeout_ms: u64,
        _max_bytes: usize,
        _max_redirects: usize,
    ) -> Pin<Box<dyn Future<Output = Result<FetchOutcome, CoreError>> + Send + 'a>> {
        if let Some((slot, to)) = &self.move_clock_to
            && let Some(clock) = slot.lock().expect("the clock slot").as_ref()
        {
            clock.set(*to);
        }
        let outcome = FetchOutcome {
            status: self.status,
            body: self.body.clone().into_bytes(),
        };
        Box::pin(async move { Ok(outcome) })
    }
}

fn at(now_ms: u64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp_millis(i64::try_from(now_ms).unwrap()).expect("a timestamp")
}

fn record(
    pubkey: &str,
    nip05: &str,
    is_verified: bool,
    last_checked_at: DateTime<Utc>,
) -> Nip05Verification {
    Nip05Verification {
        pubkey: pubkey.parse::<Pubkey>().expect("a pubkey"),
        nip05: nip05.to_owned(),
        domain: nip05.split('@').nth(1).expect("a domain").to_owned(),
        is_verified,
        last_verified_at: is_verified.then_some(last_checked_at),
        last_checked_at,
        failure_count: 0,
        created_at: last_checked_at,
        updated_at: last_checked_at,
    }
}

async fn seed(server: &TestServer, verification: &Nip05Verification) {
    server
        .state
        .stores()
        .nip05
        .upsert(verification)
        .await
        .expect("the record is stored");
}

async fn stored(server: &TestServer, pubkey: &Pubkey) -> Nip05Verification {
    server
        .state
        .stores()
        .nip05
        .find_by_pubkey(pubkey)
        .await
        .expect("the record store")
        .expect("the record")
}

fn verified_seed(pubkey: &str) -> Nip05Verification {
    record(pubkey, "bob@example.com", true, at(NOW_MS))
}

async fn assert_out_of_range_invalidation(
    server: &TestServer,
    cookie: &str,
    seeded: &Nip05Verification,
    expected_failure_count: i32,
) {
    let response = server
        .send_json(
            "POST",
            &format!("/admin/ops/nip05-verifications/{}/reverify", seeded.pubkey),
            cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(response.status, 502, "{}", response.text());
    assert_eq!(
        response.json(),
        serde_json::json!({ "error": "Re-verification failed" })
    );

    let saved = stored(server, &seeded.pubkey).await;
    assert!(
        !saved.is_verified,
        "a definitive failure unverifies the row"
    );
    assert_eq!(
        saved.last_verified_at, None,
        "the last verification is cleared"
    );
    assert_eq!(
        saved.failure_count, expected_failure_count,
        "the failure count is incremented, saturating at the boundary"
    );
    assert_eq!(
        saved.last_checked_at,
        at(NOW_MS),
        "the stored check time is kept rather than replaced by an epoch or fabricated instant"
    );
    assert_eq!(
        saved.updated_at,
        at(NOW_MS),
        "the stored update time is kept"
    );
    assert_eq!(
        saved.created_at, seeded.created_at,
        "the creation time is kept"
    );
    assert!(
        nostream_admin::utils::nip05::is_stale(&saved, 604_800_000, NOW_MS),
        "the invalidated row is stale at ordinary time"
    );
}

#[tokio::test]
async fn the_console_lists_the_stored_records() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let now = at(NOW_MS);
    let bob = "02".repeat(32);
    let carol = "03".repeat(32);
    let dave = "04".repeat(32);

    let records = [
        record(&bob, "bob@example.com", true, now),
        record(
            &carol,
            "carol@example.org",
            true,
            now - Duration::seconds(60),
        ),
        record(
            &dave,
            "dave@example.net",
            false,
            DateTime::from_timestamp_millis(-1).expect("one millisecond before the epoch"),
        ),
    ];
    for verification in &records {
        seed(&server, verification).await;
    }

    let response = server
        .get_with("/admin/ops/nip05-verifications", &cookie)
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    let rows = body["verifications"]
        .as_array()
        .expect("a verifications list");
    let listed: Vec<String> = rows
        .iter()
        .map(|row| row["pubkey"].as_str().expect("a pubkey").to_owned())
        .collect();
    assert_eq!(
        listed,
        vec![bob.clone(), carol.clone(), dave.clone()],
        "every stored record is listed, newest check first: {}",
        response.text()
    );
    assert_eq!(rows[0]["lastVerifiedAt"], "2023-11-14T22:13:20.000Z");
    assert_eq!(rows[2]["lastCheckedAt"], "1969-12-31T23:59:59.999Z");
    assert_eq!(
        rows[2].get("lastVerifiedAt"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        body["pagination"]["total"], 3,
        "the page's total is the record set, not the maintenance queue"
    );
}

#[tokio::test]
async fn a_mismatched_reverification_unverifies_the_record() {
    let pubkey = "02".repeat(32);
    let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
    fixture.fetch = Some(Arc::new(ScriptedFetch {
        status: 200,
        body: format!(r#"{{"names":{{"bob":"{}"}}}}"#, "03".repeat(32)),
        move_clock_to: None,
    }));
    let server = TestServer::start_with(fixture).await;
    let cookie = server.login().await;
    let seeded = record(&pubkey, "bob@example.com", true, at(NOW_MS));
    seed(&server, &seeded).await;

    let response = server
        .send_json(
            "POST",
            &format!("/admin/ops/nip05-verifications/{pubkey}/reverify"),
            &cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(response.status, 502, "{}", response.text());
    assert_eq!(response.json()["error"], "Re-verification failed");

    let saved = stored(&server, &seeded.pubkey).await;
    assert!(
        !saved.is_verified,
        "a mismatch is definitive: the stored row is no longer verified"
    );
    assert_eq!(
        saved.last_verified_at, None,
        "a mismatch clears the last verification"
    );
    assert_eq!(
        saved.failure_count, 1,
        "the failure is counted on the saved row"
    );
    assert_eq!(
        saved.last_checked_at,
        at(NOW_MS),
        "the check time moves with the outcome"
    );
}

#[tokio::test]
async fn out_of_range_clock_mismatch_invalidates_the_row() {
    let pubkey = "02".repeat(32);
    let mismatch_body = format!(r#"{{"names":{{"bob":"{}"}}}}"#, "03".repeat(32));

    // Unrepresentable from the start.
    let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
    fixture.now_ms = u64::MAX;
    fixture.nip05 = Some(InMemoryNip05Repository::new());
    fixture.fetch = Some(Arc::new(ScriptedFetch {
        status: 200,
        body: mismatch_body.clone(),
        move_clock_to: None,
    }));
    let server = TestServer::start_with(fixture).await;
    let cookie = server.login().await;
    let seeded = verified_seed(&pubkey);
    seed(&server, &seeded).await;
    assert_out_of_range_invalidation(&server, &cookie, &seeded, 1).await;

    // Representable at request start, unrepresentable while the fetch is in flight.
    let clock_slot: ClockSlot = Arc::new(Mutex::new(None));
    let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
    fixture.now_ms = NOW_MS;
    fixture.nip05 = Some(InMemoryNip05Repository::new());
    fixture.fetch = Some(Arc::new(ScriptedFetch {
        status: 200,
        body: mismatch_body,
        move_clock_to: Some((Arc::clone(&clock_slot), u64::MAX)),
    }));
    let server = TestServer::start_with(fixture).await;
    *clock_slot.lock().expect("the clock slot") = Some(server.clock.clone());
    let cookie = server.login().await;
    let seeded = verified_seed(&pubkey);
    seed(&server, &seeded).await;
    assert_out_of_range_invalidation(&server, &cookie, &seeded, 1).await;
}

#[tokio::test]
async fn out_of_range_clock_invalid_invalidates_the_row() {
    let pubkey = "02".repeat(32);
    let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
    fixture.now_ms = u64::MAX;
    fixture.nip05 = Some(InMemoryNip05Repository::new());
    fixture.fetch = Some(Arc::new(ScriptedFetch {
        status: 200,
        body: r#"{"names":{"bob":123}}"#.to_owned(),
        move_clock_to: None,
    }));
    let server = TestServer::start_with(fixture).await;
    let cookie = server.login().await;
    let seeded = verified_seed(&pubkey);
    seed(&server, &seeded).await;

    assert_out_of_range_invalidation(&server, &cookie, &seeded, 1).await;
}

#[tokio::test]
async fn out_of_range_clock_verified_and_error_keep_the_row() {
    let pubkey = "03".repeat(32);
    let matching_body = format!(r#"{{"names":{{"bob":"{}"}}}}"#, pubkey);
    for (status, body, label) in [
        (200, matching_body, "verified"),
        (500, String::new(), "error"),
    ] {
        let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
        fixture.now_ms = u64::MAX;
        fixture.nip05 = Some(InMemoryNip05Repository::new());
        fixture.fetch = Some(Arc::new(ScriptedFetch {
            status,
            body,
            move_clock_to: None,
        }));
        let server = TestServer::start_with(fixture).await;
        let cookie = server.login().await;
        let seeded = verified_seed(&pubkey);
        seed(&server, &seeded).await;

        let response = server
            .send_json(
                "POST",
                &format!("/admin/ops/nip05-verifications/{pubkey}/reverify"),
                &cookie,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(response.status, 502, "{label}: {}", response.text());
        assert_eq!(
            response.json(),
            serde_json::json!({ "error": "Re-verification failed" })
        );
        let saved = stored(&server, &seeded.pubkey).await;
        assert_eq!(
            &saved, &seeded,
            "{label}: an out-of-range result that cannot be stamped leaves the row unchanged"
        );
    }
}

#[tokio::test]
async fn out_of_range_clock_mismatch_saturates_the_failure_count() {
    let pubkey = "02".repeat(32);
    let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
    fixture.now_ms = u64::MAX;
    fixture.nip05 = Some(InMemoryNip05Repository::new());
    fixture.fetch = Some(Arc::new(ScriptedFetch {
        status: 200,
        body: format!(r#"{{"names":{{"bob":"{}"}}}}"#, "03".repeat(32)),
        move_clock_to: None,
    }));
    let server = TestServer::start_with(fixture).await;
    let cookie = server.login().await;
    let mut seeded = verified_seed(&pubkey);
    seeded.failure_count = i32::MAX;
    seed(&server, &seeded).await;

    assert_out_of_range_invalidation(&server, &cookie, &seeded, i32::MAX).await;
}

#[tokio::test]
async fn an_in_range_clock_reverification_stamps_the_row() {
    let pubkey = "03".repeat(32);
    for now_ms in [NOW_MS, 0] {
        let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
        fixture.now_ms = now_ms;
        fixture.nip05 = Some(InMemoryNip05Repository::new());
        fixture.fetch = Some(Arc::new(ScriptedFetch {
            status: 200,
            body: format!(r#"{{"names":{{"bob":"{}"}}}}"#, "03".repeat(32)),
            move_clock_to: None,
        }));
        let server = TestServer::start_with(fixture).await;
        let cookie = server.login().await;
        let seeded = record(&pubkey, "bob@example.com", true, at(NOW_MS));
        seed(&server, &seeded).await;

        let response = server
            .send_json(
                "POST",
                &format!("/admin/ops/nip05-verifications/{pubkey}/reverify"),
                &cookie,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(response.status, 200, "now_ms={now_ms}: {}", response.text());
        let verification = &response.json()["verification"];
        assert_eq!(verification["isVerified"], true);
        assert_eq!(verification["failureCount"], 0);
        assert_eq!(verification["stale"], false);
        let stamped = at(now_ms).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        assert_eq!(
            verification["lastVerifiedAt"].as_str(),
            Some(stamped.as_str())
        );

        let saved = stored(&server, &seeded.pubkey).await;
        assert!(saved.is_verified);
        assert_eq!(saved.last_verified_at, Some(at(now_ms)));
        assert_eq!(saved.last_checked_at, at(now_ms));
        assert_eq!(saved.updated_at, at(now_ms));
        assert_eq!(saved.failure_count, 0);
    }
}

#[tokio::test]
async fn an_errored_reverification_keeps_the_verified_row() {
    let pubkey = "02".repeat(32);
    let mut fixture = Fixture::default().with("nip05.mode", serde_json::json!("enabled"));
    fixture.fetch = Some(Arc::new(ScriptedFetch {
        status: 500,
        body: String::new(),
        move_clock_to: None,
    }));
    let server = TestServer::start_with(fixture).await;
    let cookie = server.login().await;
    let verified_at = at(NOW_MS);
    let seeded = record(&pubkey, "bob@example.com", true, verified_at);
    seed(&server, &seeded).await;

    let response = server
        .send_json(
            "POST",
            &format!("/admin/ops/nip05-verifications/{pubkey}/reverify"),
            &cookie,
            serde_json::json!({}),
        )
        .await;
    assert_eq!(response.status, 502, "{}", response.text());

    let saved = stored(&server, &seeded.pubkey).await;
    assert!(
        saved.is_verified,
        "a transient error keeps a verified author verified"
    );
    assert_eq!(
        saved.last_verified_at,
        Some(verified_at),
        "the last verification is untouched by a transient error"
    );
    assert_eq!(
        saved.failure_count, 1,
        "the failure is counted so the backoff can see it"
    );
}
