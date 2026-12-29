//! Fixed-clock storage behaviour: the LMDB backend reads one injected `Clock` per repository
//! call, so expiry, retention, invite, outbox and written-timestamp boundaries move with it.
//!
//! The Postgres arm of the same boundaries is `postgres_expiry_boundaries_follow_the_injected_clock`
//! in `tests/parity.rs`, which is `#[ignore]`d like the repository's other database-backed tests.

#![cfg(feature = "lmdb")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use chrono::{DateTime, Utc};
use nostream_core::{
    Clock, Event, EventId, Filter, Kind, Pubkey, Signature, SystemClock, TestClock,
};
use nostream_storage::LmdbBackend;
use nostream_storage::repositories::{
    CreateInviteCodeOptions, DvmJobRepository, EventRecord, EventRepository, EventRetentionOptions,
    FieldUpdate, InviteCodeRepository, Invoice, InvoicePurpose, InvoiceRepository, InvoiceStatus,
    InvoiceUnit, NewReport, Nip05Verification, Nip05VerificationRepository,
    NotificationOutboxRepository, OutboxStatus, PeeringPaymentRepository, ReportRepository,
    ReportType, collect_records, collect_scan,
};

const NOW_SECS: i64 = 1_700_000_000;
const NOW_MS: u64 = 1_700_000_000_123;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).expect("a whole second")
}

fn at_millis(millis: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(millis).expect("a millisecond instant")
}

async fn store_with(clock: Arc<TestClock>) -> (tempfile::TempDir, LmdbBackend) {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens")
        .with_clock(clock);
    (directory, backend)
}

fn note(secret: u8, created_at: i64, content: &str) -> EventRecord {
    let mut event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at,
        kind: Kind(1),
        tags: Vec::new(),
        content: content.to_owned(),
        sig: Signature::from_byte_array([0; 64]),
    };
    nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
    EventRecord::from_event(&event)
}

fn retention(max_days: Option<i64>) -> EventRetentionOptions {
    EventRetentionOptions {
        max_days,
        kind_whitelist: None,
        pubkey_whitelist: None,
    }
}

/// C1: `with_clock` injects the clock, and a backend built without it answers from `SystemClock`.
#[tokio::test]
async fn backend_clock_injection_controls_expiry_and_defaults_to_system_clock() {
    let clock = Arc::new(TestClock::new(1_700_000_000_000));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let expired = note(1, NOW_SECS - 100, "expired").with_expires_at(NOW_SECS);
    let live = note(2, NOW_SECS - 100, "live").with_expires_at(NOW_SECS + 1);
    EventRepository::create_many(&backend, &[expired, live])
        .await
        .expect("the rows store");
    assert_eq!(
        EventRepository::count_by_filters(&backend, &[Filter::default()])
            .await
            .unwrap(),
        1,
        "expires_at == now_secs is expired at the injected instant"
    );

    let directory = tempfile::tempdir().expect("a temporary directory");
    let default_backend = LmdbBackend::open(directory.path())
        .await
        .expect("the store opens");
    let wall = SystemClock.now_secs();
    let wall_expired = note(3, wall - 100, "wall expired").with_expires_at(wall - 60);
    let wall_live = note(4, wall - 100, "wall live").with_expires_at(wall + 60);
    EventRepository::create_many(&default_backend, &[wall_expired, wall_live])
        .await
        .expect("the rows store");
    assert_eq!(
        EventRepository::count_by_filters(&default_backend, &[Filter::default()])
            .await
            .unwrap(),
        1,
        "without with_clock the backend uses SystemClock"
    );
}

/// C2: the expiry predicate follows the clock, while `find_by_filters` keeps its live=false page.
#[tokio::test]
async fn lmdb_expiry_boundaries_follow_the_injected_clock_and_preserve_find_by_filters() {
    let clock = Arc::new(TestClock::new(1_700_000_000_000));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let rows = [
        note(1, NOW_SECS, "minus one").with_expires_at(NOW_SECS - 1),
        note(2, NOW_SECS, "at now").with_expires_at(NOW_SECS),
        note(3, NOW_SECS, "plus one").with_expires_at(NOW_SECS + 1),
        note(4, NOW_SECS, "no expiry"),
    ];
    EventRepository::create_many(&backend, &rows)
        .await
        .expect("the rows store");

    assert_eq!(
        EventRepository::count_by_filters(&backend, &[Filter::default()])
            .await
            .unwrap(),
        2,
        "only expires_at > now_secs (and no expiry) are live"
    );
    let live = collect_scan(
        EventRepository::scan_live(&backend, None, 100)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(live.len(), 2, "scan_live applies the same <= predicate");
    let all = collect_records(
        EventRepository::find_by_filters(&backend, &[Filter::default()])
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(all.len(), 4, "find_by_filters still withholds nothing");

    clock.advance(1000);
    assert_eq!(
        EventRepository::count_by_filters(&backend, &[Filter::default()])
            .await
            .unwrap(),
        1,
        "after advancing one second only the no-expiry row is live"
    );
}

/// C3: purge uses strict `<` for expiry and retention, and zero/absent max_days touches nothing.
#[tokio::test]
async fn lmdb_retention_boundaries_follow_the_injected_clock() {
    let clock = Arc::new(TestClock::new(1_700_000_000_000));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let expired = note(1, NOW_SECS, "expired").with_expires_at(NOW_SECS - 1);
    let at_now = note(2, NOW_SECS, "at now").with_expires_at(NOW_SECS);
    let after_now = note(3, NOW_SECS, "after now").with_expires_at(NOW_SECS + 1);
    let at_limit = note(4, NOW_SECS - 86_400, "at retention limit");
    let past_limit = note(5, NOW_SECS - 86_401, "past retention limit");
    let rows = [
        expired.clone(),
        at_now.clone(),
        after_now.clone(),
        at_limit.clone(),
        past_limit.clone(),
    ];
    EventRepository::create_many(&backend, &rows)
        .await
        .expect("the rows store");

    for max_days in [Some(0), None] {
        let counts = EventRepository::delete_expired_and_retained(&backend, &retention(max_days))
            .await
            .unwrap();
        assert_eq!(
            (counts.deleted, counts.expired, counts.retained),
            (0, 0, 0),
            "max_days {max_days:?} touches nothing"
        );
    }
    let still_there = collect_records(
        EventRepository::find_by_filters(&backend, &[Filter::default()])
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(still_there.len(), 5, "the zero passes removed nothing");

    let counts = EventRepository::delete_expired_and_retained(&backend, &retention(Some(1)))
        .await
        .unwrap();
    assert_eq!(
        (counts.deleted, counts.expired, counts.retained),
        (0, 1, 1),
        "expires_at < now is expired and created_at < limit is retained"
    );
    for survivor in [&at_now, &after_now, &at_limit] {
        assert!(
            EventRepository::find_stored(&backend, &survivor.event.id)
                .await
                .unwrap()
                .is_some(),
            "the boundary rows survive"
        );
    }
    for removed in [&expired, &past_limit] {
        assert!(
            EventRepository::find_stored(&backend, &removed.event.id)
                .await
                .unwrap()
                .is_none(),
            "the below-boundary rows are deleted"
        );
    }
}

/// C4: invite claim, active-list and expiry delete all read the injected instant.
#[tokio::test]
async fn lmdb_invite_boundaries_follow_the_injected_clock() {
    let clock = Arc::new(TestClock::new(1_700_000_000_000));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let pubkey = Pubkey::from_byte_array([5; 32]);
    let options = |expires_at| CreateInviteCodeOptions {
        expires_at: Some(expires_at),
        remaining_uses: FieldUpdate::Set(5),
        created_by: None,
    };
    InviteCodeRepository::create(&backend, "at-now", &options(at(NOW_SECS)))
        .await
        .unwrap();
    InviteCodeRepository::create(&backend, "after-now", &options(at(NOW_SECS + 1)))
        .await
        .unwrap();

    assert!(
        !InviteCodeRepository::claim_code(&backend, "at-now", &pubkey)
            .await
            .unwrap(),
        "expires_at == now is already expired"
    );
    assert!(
        InviteCodeRepository::claim_code(&backend, "after-now", &pubkey)
            .await
            .unwrap(),
        "expires_at == now + 1 is active"
    );
    let active = InviteCodeRepository::find_active_codes(&backend, 10)
        .await
        .unwrap();
    assert_eq!(
        active
            .iter()
            .map(|code| code.code.as_str())
            .collect::<Vec<_>>(),
        vec!["after-now"],
        "find_active_codes excludes the code expiring at now"
    );
    assert_eq!(
        InviteCodeRepository::delete_expired_codes(&backend)
            .await
            .unwrap(),
        1,
        "only the code expiring at now is deleted"
    );
    assert!(
        InviteCodeRepository::find_by_code(&backend, "at-now")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        InviteCodeRepository::find_by_code(&backend, "after-now")
            .await
            .unwrap()
            .is_some()
    );

    clock.advance(1000);
    assert!(
        !InviteCodeRepository::claim_code(&backend, "after-now", &pubkey)
            .await
            .unwrap(),
        "after advancing one second the second code is expired too"
    );
    assert_eq!(
        InviteCodeRepository::delete_expired_codes(&backend)
            .await
            .unwrap(),
        1
    );
    assert!(
        InviteCodeRepository::find_by_code(&backend, "after-now")
            .await
            .unwrap()
            .is_none()
    );
}

/// C5: every stored timestamp is derived from the injected clock through `micros`.
#[tokio::test]
async fn lmdb_written_timestamps_come_from_the_injected_clock() {
    let clock = Arc::new(TestClock::new(NOW_MS));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let expected = at_millis(NOW_MS as i64);
    assert_eq!(
        expected.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "2023-11-14T22:13:20.123Z"
    );

    let record = note(1, NOW_SECS, "stamped");
    EventRepository::create(&backend, &record)
        .await
        .expect("the event stores");
    let stored = EventRepository::find_stored(&backend, &record.event.id)
        .await
        .unwrap()
        .expect("the event reads back");
    assert_eq!(stored.first_seen, Some(expected));

    let report = ReportRepository::create(
        &backend,
        &NewReport {
            event_id: EventId::from_byte_array([70; 32]),
            reporter_pubkey: Pubkey::from_byte_array([71; 32]),
            reported_pubkey: None,
            reported_event_id: None,
            report_type: ReportType::Spam,
            weight: 1.0,
            actionable: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(report.created_at, expected);

    let job_id = EventId::from_byte_array([72; 32]);
    let requester = Pubkey::from_byte_array([73; 32]);
    let job = DvmJobRepository::create(&backend, &job_id, &requester, Kind(5000))
        .await
        .unwrap();
    assert_eq!(job.created_at, expected);
    assert_eq!(job.updated_at, expected);

    let peer = Pubkey::from_byte_array([74; 32]);
    PeeringPaymentRepository::ensure_row(&backend, &peer)
        .await
        .unwrap();
    let payment = PeeringPaymentRepository::find_by_peer(&backend, &peer)
        .await
        .unwrap()
        .expect("the payment row exists");
    assert_eq!(payment.created_at, expected);
    assert_eq!(payment.updated_at, expected);
    let mut changed = payment.clone();
    changed.last_error = Some("pending".to_owned());
    let saved = PeeringPaymentRepository::save(&backend, &changed)
        .await
        .unwrap();
    assert_eq!(saved.updated_at, expected);
    assert_eq!(saved.created_at, expected);

    let verification_pubkey = Pubkey::from_byte_array([75; 32]);
    let verification = Nip05Verification {
        pubkey: verification_pubkey,
        nip05: "_@example.test".to_owned(),
        domain: "example.test".to_owned(),
        is_verified: false,
        last_verified_at: None,
        last_checked_at: at(1_600_000_000),
        failure_count: 0,
        created_at: at(1_500_000_000),
        updated_at: at(1_500_000_000),
    };
    Nip05VerificationRepository::upsert(&backend, &verification)
        .await
        .unwrap();
    let stored_verification =
        Nip05VerificationRepository::find_by_pubkey(&backend, &verification_pubkey)
            .await
            .unwrap()
            .expect("the verification row exists");
    assert_eq!(stored_verification.created_at, expected);
    assert_eq!(stored_verification.updated_at, expected);
}

/// C5: outbox timestamps, inclusive availability, backoff and the processing lease boundary.
#[tokio::test]
async fn lmdb_outbox_claim_backoff_and_lease_boundaries_follow_the_injected_clock() {
    let clock = Arc::new(TestClock::new(NOW_MS));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let expected = at_millis(NOW_MS as i64);

    let message = NotificationOutboxRepository::enqueue(
        &backend,
        "note.created",
        &serde_json::json!({ "id": "clock" }),
    )
    .await
    .unwrap();
    assert_eq!(message.created_at, expected);
    assert_eq!(message.available_at, expected);
    assert_eq!(message.updated_at, expected);
    assert_eq!(message.status, OutboxStatus::Pending);

    let claimed = NotificationOutboxRepository::claim_batch(&backend, 10)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, message.id);
    assert_eq!(claimed[0].updated_at, expected);

    NotificationOutboxRepository::mark_failed(&backend, &message.id, "boom", 1, 5, 1000)
        .await
        .unwrap();
    assert!(
        NotificationOutboxRepository::claim_batch(&backend, 10)
            .await
            .unwrap()
            .is_empty(),
        "a retry scheduled one second ahead is not claimable at the old instant"
    );
    clock.advance(999);
    assert!(
        NotificationOutboxRepository::claim_batch(&backend, 10)
            .await
            .unwrap()
            .is_empty(),
        "999 ms is still before available_at"
    );
    clock.advance(1);
    let due_at = at_millis((NOW_MS + 1000) as i64);
    let due = NotificationOutboxRepository::claim_batch(&backend, 10)
        .await
        .unwrap();
    assert_eq!(due.len(), 1, "available_at <= now at exactly +1000 ms");
    assert_eq!(due[0].available_at, due_at);
    assert_eq!(due[0].updated_at, due_at);

    clock.advance(300_000);
    assert!(
        NotificationOutboxRepository::claim_batch(&backend, 10)
            .await
            .unwrap()
            .is_empty(),
        "updated_at == now - lease is not reclaimed (strict <)"
    );
    clock.advance(1);
    let reclaimed = NotificationOutboxRepository::claim_batch(&backend, 10)
        .await
        .unwrap();
    assert_eq!(
        reclaimed.len(),
        1,
        "one millisecond past the lease reclaims it"
    );
    assert_eq!(
        reclaimed[0].updated_at,
        at_millis((NOW_MS + 1000 + 300_001) as i64)
    );
}

/// C5: `find_pending_verifications` excludes equal/at-cutoff failures and its cutoff moves.
#[tokio::test]
async fn lmdb_nip05_pending_cutoff_moves_with_the_injected_clock() {
    let clock = Arc::new(TestClock::new(NOW_MS));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let cutoff_ms = NOW_MS as i64 - 1000;
    let row = |secret: u8, last_checked_at: DateTime<Utc>, failure_count: i32| Nip05Verification {
        pubkey: Pubkey::from_byte_array([secret; 32]),
        nip05: format!("_@example{secret}.test"),
        domain: format!("example{secret}.test"),
        is_verified: true,
        last_verified_at: Some(last_checked_at),
        last_checked_at,
        failure_count,
        created_at: last_checked_at,
        updated_at: last_checked_at,
    };
    let at_cutoff = row(1, at_millis(cutoff_ms), 0);
    let before_cutoff = row(2, at_millis(cutoff_ms - 1), 0);
    let failing = row(3, at_millis(cutoff_ms - 2), 5);
    for verification in [&at_cutoff, &before_cutoff, &failing] {
        Nip05VerificationRepository::upsert(&backend, verification)
            .await
            .unwrap();
    }

    let pending = Nip05VerificationRepository::find_pending_verifications(&backend, 1000, 5, 10)
        .await
        .unwrap();
    assert_eq!(
        pending.iter().map(|row| row.pubkey).collect::<Vec<_>>(),
        vec![before_cutoff.pubkey],
        "last_checked_at == cutoff and failure_count == max are excluded"
    );

    clock.advance(1000);
    let moved = Nip05VerificationRepository::find_pending_verifications(&backend, 1000, 5, 10)
        .await
        .unwrap();
    assert_eq!(
        moved.iter().map(|row| row.pubkey).collect::<Vec<_>>(),
        vec![before_cutoff.pubkey, at_cutoff.pubkey],
        "the cutoff follows the clock and still excludes the failing row"
    );
}

/// NIP-05 invalidation keeps the stored timestamps while an ordinary upsert still stamps
/// `updated_at` from the backend clock.
#[tokio::test]
async fn lmdb_nip05_preserving_updated_at_keeps_invalidation_timestamps() {
    let clock = Arc::new(TestClock::new(NOW_MS));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let expected = at_millis(NOW_MS as i64);
    let pubkey = Pubkey::from_byte_array([76; 32]);
    let verification = Nip05Verification {
        pubkey,
        nip05: "_@example.test".to_owned(),
        domain: "example.test".to_owned(),
        is_verified: true,
        last_verified_at: Some(expected),
        last_checked_at: expected,
        failure_count: 0,
        created_at: expected,
        updated_at: expected,
    };
    Nip05VerificationRepository::upsert(&backend, &verification)
        .await
        .unwrap();

    clock.advance(60_000);
    let mut invalidated = Nip05VerificationRepository::find_by_pubkey(&backend, &pubkey)
        .await
        .unwrap()
        .expect("the verification row exists");
    invalidated.is_verified = false;
    invalidated.last_verified_at = None;
    invalidated.failure_count = 1;
    Nip05VerificationRepository::upsert_preserving_updated_at(&backend, &invalidated)
        .await
        .unwrap();
    let stored = Nip05VerificationRepository::find_by_pubkey(&backend, &pubkey)
        .await
        .unwrap()
        .expect("the invalidated row exists");
    assert!(!stored.is_verified);
    assert_eq!(stored.last_verified_at, None);
    assert_eq!(stored.failure_count, 1);
    assert_eq!(
        stored.last_checked_at, expected,
        "the stored check time is kept"
    );
    assert_eq!(
        stored.updated_at, expected,
        "the stored update time is kept despite the moved backend clock"
    );

    let mut renewed = stored.clone();
    renewed.is_verified = true;
    renewed.last_verified_at = Some(at_millis((NOW_MS + 60_000) as i64));
    Nip05VerificationRepository::upsert(&backend, &renewed)
        .await
        .unwrap();
    let renewed = Nip05VerificationRepository::find_by_pubkey(&backend, &pubkey)
        .await
        .unwrap()
        .expect("the renewed row exists");
    assert_eq!(
        renewed.updated_at,
        at_millis((NOW_MS + 60_000) as i64),
        "an ordinary upsert still stamps updated_at from the backend clock"
    );
}

/// C5: an invoice upsert stamps `updated_at` from the clock and keeps the caller's `created_at`.
#[tokio::test]
async fn lmdb_invoice_upsert_stamps_updated_at_from_the_injected_clock() {
    let clock = Arc::new(TestClock::new(NOW_MS));
    let (_directory, backend) = store_with(Arc::clone(&clock)).await;
    let expected = at_millis(NOW_MS as i64);
    let caller_created_at = at(1_600_000_000);
    let invoice = Invoice {
        id: "invoice-clock".to_owned(),
        pubkey: Pubkey::from_byte_array([9; 32]),
        bolt11: "lnbc1".to_owned(),
        amount_requested: 1_000,
        amount_paid: None,
        unit: InvoiceUnit::Sats,
        status: InvoiceStatus::Pending,
        purpose: InvoicePurpose::Admission,
        term_amount_msats: None,
        term_period_seconds: None,
        description: "clock".to_owned(),
        confirmed_at: None,
        expires_at: None,
        updated_at: caller_created_at,
        created_at: caller_created_at,
        verify_url: None,
    };
    InvoiceRepository::upsert(&backend, &invoice).await.unwrap();
    let stored = InvoiceRepository::find_by_id(&backend, "invoice-clock")
        .await
        .unwrap()
        .expect("the invoice row exists");
    assert_eq!(stored.updated_at, expected);
    assert_eq!(stored.created_at, caller_created_at);
}
