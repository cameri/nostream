//! The DVM orchestrator: a child process, the job's status trail, the reply and the timeout.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use nostream_config::settings::{Dvm, DvmWorker};
use nostream_core::Kind;
use nostream_core::PublishedEvent;
use nostream_core::lifecycle::ShutdownState;
use nostream_core::relay_key::RelayKeySource;
use nostream_services::testing;
use nostream_services::unavailable::ServiceStores;
use nostream_services::workers::dvm_orchestrator::{
    DEFAULT_JOB_TIMEOUT_MS, DEFAULT_POLL_INTERVAL_MS, DISPATCH_BATCH_SIZE, DvmOrchestrator,
    DvmWorkerConfig, dvm_specs,
};
use nostream_storage::repositories::{DvmJob, DvmJobStatus, DvmJobUpdate, FieldUpdate};
use tokio::sync::broadcast;

const SECRET: [u8; 32] = [1; 32];

fn job_for(event: &nostream_core::Event) -> DvmJob {
    let now = chrono::Utc::now();

    DvmJob {
        id: event.id,
        requester_pubkey: event.pubkey,
        kind: event.kind,
        worker_index: None,
        status: DvmJobStatus::Submitted,
        result_event_id: None,
        error: None,
        picked_up_at: None,
        completed_at: None,
        created_at: now,
        updated_at: now,
    }
}

fn worker(args: Vec<&str>, timeout_ms: u64) -> DvmWorkerConfig {
    DvmWorkerConfig {
        index: 0,
        command: "sh".to_owned(),
        args: args.into_iter().map(str::to_owned).collect(),
        kinds: None,
        timeout: Duration::from_millis(timeout_ms),
    }
}

struct Fixture {
    orchestrator: Arc<DvmOrchestrator>,
    hub: broadcast::Sender<Arc<PublishedEvent>>,
    events: Arc<testing::InMemoryEventRepository>,
    jobs: Arc<testing::InMemoryDvmJobRepository>,
    settings: Arc<nostream_config::Settings>,
}

fn build(config: DvmWorkerConfig, with_key: bool) -> Fixture {
    let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");

    build_with(
        vec![request.clone()],
        vec![job_for(&request)],
        config,
        with_key,
    )
}

fn build_with(
    requests: Vec<nostream_core::Event>,
    seeded: Vec<DvmJob>,
    config: DvmWorkerConfig,
    with_key: bool,
) -> Fixture {
    build_all(requests, seeded, config, with_key, None)
}

/// [`build_with`] with the orchestrator's write bound overridden.
fn build_all(
    requests: Vec<nostream_core::Event>,
    seeded: Vec<DvmJob>,
    config: DvmWorkerConfig,
    with_key: bool,
    write_timeout: Option<Duration>,
) -> Fixture {
    let events = testing::InMemoryEventRepository::with_events(requests);
    let jobs = testing::InMemoryDvmJobRepository::new();
    jobs.set_jobs(seeded);
    let stores = Arc::new(ServiceStores {
        events: Arc::clone(&events) as Arc<dyn nostream_storage::repositories::EventRepository>,
        users: testing::InMemoryUserRepository::new(),
        invoices: testing::InMemoryInvoiceRepository::new(),
        nip05: testing::InMemoryNip05Repository::new(),
        dvm_jobs: Arc::clone(&jobs) as Arc<dyn nostream_storage::repositories::DvmJobRepository>,
        notification_outbox: testing::InMemoryOutboxRepository::new(),
        notification_delivery_log: testing::InMemoryDeliveryLogRepository::new(),
        reports: testing::InMemoryReportRepository::new(),
    });
    let (hub, _receiver) = broadcast::channel(16);
    let mut settings = testing::settings();
    settings.dvm = Some(Dvm {
        workers: Some(vec![DvmWorker {
            command: config.command.clone(),
            args: Some(config.args.clone()),
            kinds: None,
            timeout_ms: None,
        }]),
    });
    let settings = Arc::new(settings);
    let keys = if with_key {
        RelayKeySource::from_values(Some("01".repeat(32)), None)
    } else {
        RelayKeySource::from_values(None, None)
    };
    let mut orchestrator = DvmOrchestrator::new(
        Arc::clone(&settings),
        stores,
        Arc::new(keys),
        testing::clock(1_700_000_000_000),
        hub.clone(),
        config,
        Duration::from_millis(25),
    );

    if let Some(write_timeout) = write_timeout {
        orchestrator = orchestrator.with_write_timeout(write_timeout);
    }

    let orchestrator = Arc::new(orchestrator);

    Fixture {
        orchestrator,
        hub,
        events,
        jobs,
        settings,
    }
}

async fn await_result(
    receiver: &mut broadcast::Receiver<Arc<PublishedEvent>>,
    kind: Kind,
) -> nostream_core::Event {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = receiver.recv().await.expect("a live hub").event().clone();
            if event.kind == kind {
                return event;
            }
        }
    })
    .await
    .expect("the result arrives")
}

#[tokio::test]
async fn a_job_is_dispatched_to_the_child_and_its_reply_is_published() {
    let fixture = build(worker(vec!["-c", "cat"], 5_000), true);
    let mut receiver = fixture.hub.subscribe();
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let result = await_result(&mut receiver, Kind(6100)).await;

    assert_eq!(fixture.orchestrator.command(), "sh");
    assert_eq!(
        result.content, "request",
        "cat echoes the request's content"
    );
    assert_eq!(result.tags[0][0], "e");
    assert_eq!(result.tags[1][0], "p");
    let expected_pubkey = RelayKeySource::from_values(Some("01".repeat(32)), None)
        .resolve(&fixture.settings.info.relay_url)
        .expect("the relay key")
        .public_key;
    assert_eq!(result.pubkey, expected_pubkey);

    let updates = fixture.jobs.updates();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].status, DvmJobStatus::Completed);
    assert!(matches!(
        updates[0].result_event_id,
        nostream_storage::repositories::FieldUpdate::Set(_)
    ));
    assert_eq!(
        fixture.jobs.assigned(),
        vec![(result.tags[0][1].parse().expect("the request id"), 0)]
    );
    assert_eq!(fixture.events.creates().len(), 1);
    assert_eq!(fixture.jobs.pending_calls()[0].0, DISPATCH_BATCH_SIZE);

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[tokio::test]
async fn a_job_that_outlives_its_timeout_is_timed_out_and_the_worker_killed() {
    let fixture = build(worker(vec!["-c", "sleep 60"], 50), true);
    let mut receiver = fixture.hub.subscribe();
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let updates = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let updates = fixture.jobs.updates();
            if !updates.is_empty() {
                return updates;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the timeout fires");

    assert_eq!(updates[0].status, DvmJobStatus::TimedOut);
    assert_eq!(
        updates[0].error,
        nostream_storage::repositories::FieldUpdate::Set("worker timeout".to_owned())
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(200), receiver.recv())
            .await
            .is_err(),
        "a timed-out job publishes no result"
    );

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

/// Whether a process with this pid is still there (a reaped child no longer is).
fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill runs")
        .success()
}

#[tokio::test]
async fn a_worker_that_closed_stdout_is_still_killed_on_timeout() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let pid_file = directory.path().join("pid");
    // Close stdout, then record the pid, then sleep in the same process: the orchestrator sees
    // the stream end while the child lives on, and the job's timeout must still kill it. The
    // pid is written after stdout closes, so a pid on disk means the kill below can only reach
    // the child through the post-stdout path.
    let script = format!(
        "exec >&-; echo $$ > '{}.tmp' && mv '{0}.tmp' '{0}'; exec sleep 60",
        pid_file.display()
    );
    // The job timeout is generous on purpose: the pid must be observed *before* it fires, and
    // writing it is subject to process spawn on a loaded runner. At 500 ms a child that took
    // 600 ms to start failed the test with the fix in place (measured), so the window here is
    // the spawn latency's, not the kill's — the kill is still what the assertions below test.
    let fixture = build(worker(vec!["-c", &script], 3_000), true);
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    // Written by rename, so it is never read half-written; awaited inside the job timeout.
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(pid) = std::fs::read_to_string(&pid_file) {
                return pid.trim().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the child closed stdout and wrote its pid");
    assert!(alive(&pid), "the child is running before its timeout");

    let updates = await_updates(&fixture, 1).await;
    assert_eq!(updates[0].status, DvmJobStatus::TimedOut);

    let killed = tokio::time::timeout(Duration::from_secs(5), async {
        while alive(&pid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    assert!(
        killed.is_ok(),
        "the timed-out worker (pid {pid}) is still running after its kill request"
    );

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[tokio::test]
async fn a_result_that_cannot_be_signed_fails_the_job() {
    let fixture = build(worker(vec!["-c", "cat"], 5_000), false);
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let updates = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let updates = fixture.jobs.updates();
            if !updates.is_empty() {
                return updates;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the failure is recorded");

    assert_eq!(updates[0].status, DvmJobStatus::Failed);
    match &updates[0].error {
        nostream_storage::repositories::FieldUpdate::Set(message) => {
            assert!(
                message.starts_with("unable to publish result:"),
                "{message}"
            );
        }
        other => panic!("expected an error, got {other:?}"),
    }

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

/// A child that stays alive and stops reading fills its pipe. The write must be bounded, or the
/// loop that reads timeouts and the drain is parked and no job ever reaches a terminal state.
#[tokio::test]
async fn a_child_that_stops_reading_cannot_park_the_dispatch_loop() {
    // Larger than a pipe buffer, so `write_all` cannot complete against a child that never
    // reads stdin.
    let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), &"x".repeat(512 * 1024));
    let job = job_for(&request);
    let fixture = build_all(
        vec![request],
        vec![job],
        worker(vec!["-c", "sleep 60"], 60_000),
        true,
        Some(Duration::from_millis(200)),
    );
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let updates = await_updates(&fixture, 1).await;

    assert_eq!(updates[0].status, DvmJobStatus::Failed);
    match &updates[0].error {
        FieldUpdate::Set(message) => assert!(
            message.contains("unable to send job to worker process"),
            "{message}"
        ),
        other => panic!("expected an error, got {other:?}"),
    }

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[test]
fn one_spec_per_configured_worker_and_none_without_configuration() {
    let mut settings = testing::settings();
    settings.dvm = None;
    let context = nostream_services::testing::context(settings.clone());
    assert!(dvm_specs(&context).expect("no workers").is_empty());

    settings.dvm = Some(Dvm { workers: None });
    let context = nostream_services::testing::context(settings.clone());
    assert!(dvm_specs(&context).expect("no workers").is_empty());

    settings.dvm = Some(Dvm {
        workers: Some(vec![
            DvmWorker {
                command: "sh".to_owned(),
                args: Some(vec!["-c".to_owned(), "cat".to_owned()]),
                kinds: Some(vec![5100]),
                timeout_ms: Some(100),
            },
            DvmWorker {
                command: "sh".to_owned(),
                args: None,
                kinds: None,
                timeout_ms: None,
            },
        ]),
    });
    let context = nostream_services::testing::context(settings);
    assert_eq!(dvm_specs(&context).expect("two workers").len(), 2);
    assert_eq!(
        DvmWorkerConfig::from_settings(
            1,
            &DvmWorker {
                command: "sh".to_owned(),
                args: None,
                kinds: None,
                timeout_ms: None,
            }
        )
        .timeout,
        Duration::from_millis(60_000)
    );
}

/// Waits for `count` status updates, then returns them.
async fn await_updates(fixture: &Fixture, count: usize) -> Vec<DvmJobUpdate> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let updates = fixture.jobs.updates();
            if updates.len() >= count {
                return updates;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the updates arrive")
}

#[tokio::test]
async fn a_picked_up_job_does_not_starve_the_submitted_one_behind_it() {
    let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
    let mut picked_up = job_for(&request);
    picked_up.id = nostream_core::EventId::from_byte_array([9; 32]);
    picked_up.status = DvmJobStatus::PickedUp;
    let submitted = job_for(&request);

    let directory = tempfile::tempdir().expect("tempdir");
    let record = directory.path().join("request.json");
    let mut config = worker(
        vec![
            "-c",
            &format!(
                "while read line; do printf '%s\\n' \"$line\" >> '{}'; printf '%s\\n' \"$line\"; done",
                record.display()
            ),
        ],
        5_000,
    );
    config.kinds = Some(vec![Kind(5100)]);

    let fixture = build_with(
        vec![request.clone()],
        vec![picked_up, submitted.clone()],
        config,
        true,
    );
    let mut receiver = fixture.hub.subscribe();
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let result = await_result(&mut receiver, Kind(6100)).await;
    assert_eq!(result.tags[0][1], submitted.id.to_string());
    assert_eq!(
        fixture.jobs.assigned(),
        vec![(submitted.id, 0)],
        "assign_worker skips the picked-up job at the head"
    );
    let updates = await_updates(&fixture, 1).await;
    assert_eq!(
        updates[0].id, submitted.id,
        "the submitted job is the one dispatched, not the picked-up one at the head"
    );
    assert_eq!(
        fixture.jobs.pending_calls()[0],
        (DISPATCH_BATCH_SIZE, Some(vec![Kind(5100)])),
        "the batch and the configured kinds reach the repository"
    );

    let sent: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&record)
            .expect("the child recorded the line")
            .trim(),
    )
    .expect("the request is JSON");
    assert_eq!(sent["id"], serde_json::json!(request.id.to_string()));
    assert_eq!(sent["kind"], serde_json::json!(5100));
    assert_eq!(
        sent["pubkey"],
        serde_json::json!(request.pubkey.to_string())
    );
    assert_eq!(sent["tags"], serde_json::json!(request.tags));
    assert_eq!(sent["content"], serde_json::json!("request"));
    assert_eq!(
        sent.as_object().expect("an object").len(),
        5,
        "the request is exactly id, kind, pubkey, tags and content"
    );

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[tokio::test]
async fn ten_picked_up_jobs_do_not_starve_the_submitted_one_behind_them() {
    let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
    let mut seeded = Vec::new();
    for byte in 1..=10u8 {
        let mut picked_up = job_for(&request);
        picked_up.id = nostream_core::EventId::from_byte_array([byte; 32]);
        picked_up.status = DvmJobStatus::PickedUp;
        picked_up.worker_index = Some(0);
        picked_up.picked_up_at = Some(chrono::Utc::now());
        seeded.push(picked_up);
    }
    let submitted = job_for(&request);
    seeded.push(submitted.clone());

    let directory = tempfile::tempdir().expect("tempdir");
    let record = directory.path().join("request.json");
    let mut config = worker(
        vec![
            "-c",
            &format!(
                "while IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; printf '%s\\n' \"$line\"; done",
                record.display()
            ),
        ],
        5_000,
    );
    config.kinds = Some(vec![Kind(5100)]);

    let fixture = build_with(vec![request.clone()], seeded, config, true);
    let mut receiver = fixture.hub.subscribe();
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let result = await_result(&mut receiver, Kind(6100)).await;
    assert_eq!(result.tags[0][1], submitted.id.to_string());
    assert_eq!(
        fixture.jobs.assigned(),
        vec![(submitted.id, 0)],
        "only the submitted job behind the ten picked-up rows is assigned"
    );
    let calls = fixture.jobs.pending_calls();
    assert_eq!(
        calls[0],
        (DISPATCH_BATCH_SIZE, Some(vec![Kind(5100)])),
        "the first request keeps the batch size and configured kinds"
    );
    assert!(
        calls.len() >= 2 && calls[1].0 > DISPATCH_BATCH_SIZE,
        "dispatch pages past the ten picked-up rows: {calls:?}"
    );

    let sent: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&record)
            .expect("the child recorded the request")
            .lines()
            .next()
            .expect("one line"),
    )
    .expect("the request is JSON");
    assert_eq!(sent["id"], serde_json::json!(submitted.id.to_string()));

    let updates = await_updates(&fixture, 1).await;
    assert_eq!(updates[0].id, submitted.id);
    assert_eq!(updates[0].status, DvmJobStatus::Completed);

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[tokio::test]
async fn a_missing_source_event_fails_the_job() {
    let request = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "request");
    let fixture = build_with(
        Vec::new(),
        vec![job_for(&request)],
        worker(vec!["-c", "cat"], 5_000),
        true,
    );
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let updates = await_updates(&fixture, 1).await;

    assert_eq!(updates[0].status, DvmJobStatus::Failed);
    assert_eq!(
        updates[0].error,
        FieldUpdate::Set("source event not found".to_owned())
    );

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[tokio::test]
async fn a_reply_for_an_untracked_job_changes_nothing() {
    let unknown = "ab".repeat(32);
    let script =
        format!("printf '%s\\n' '{{\"id\":\"{unknown}\",\"content\":\"nope\"}}'; sleep 60");
    let fixture = build_with(
        Vec::new(),
        Vec::new(),
        worker(vec!["-c", &script], 5_000),
        true,
    );
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    tokio::time::sleep(Duration::from_millis(300)).await;

    assert!(fixture.jobs.updates().is_empty(), "no job changed");
    assert!(fixture.jobs.assigned().is_empty(), "no job was assigned");
    assert!(fixture.events.creates().is_empty(), "nothing was published");

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[tokio::test]
async fn a_worker_that_exits_fails_every_in_flight_job() {
    let fixture = build(worker(vec!["-c", "read line; exit 3"], 5_000), true);
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    let updates = await_updates(&fixture, 1).await;

    assert_eq!(updates[0].status, DvmJobStatus::Failed);
    assert_eq!(
        updates[0].error,
        FieldUpdate::Set("worker exited (code=3, signal=null)".to_owned())
    );

    shutdown.begin_draining();
    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
}

#[tokio::test]
async fn shutdown_fails_in_flight_jobs_before_the_child_goes() {
    let fixture = build(worker(vec!["-c", "sleep 60"], 5_000), true);
    let shutdown = ShutdownState::new();
    let running = tokio::spawn(Arc::clone(&fixture.orchestrator).run(shutdown.clone()));

    tokio::time::timeout(Duration::from_secs(10), async {
        while fixture.jobs.assigned().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the job is dispatched");

    shutdown.begin_draining();

    let updates = await_updates(&fixture, 1).await;
    assert_eq!(updates[0].status, DvmJobStatus::Failed);
    assert_eq!(
        updates[0].error,
        FieldUpdate::Set("worker shutting down".to_owned())
    );

    let result = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("the run loop ends")
        .expect("join");
    assert!(result.is_ok(), "a drain is not an error");
}

#[test]
fn the_capture_poll_interval_and_job_timeout_are_the_defaults() {
    assert_eq!(DEFAULT_POLL_INTERVAL_MS, 2_000);
    assert_eq!(DEFAULT_JOB_TIMEOUT_MS, 60_000);
    assert_eq!(DISPATCH_BATCH_SIZE, 10);
}

/// How long a dispatch, result or status update may take in the factory tests.
const DISPATCH_WAIT: Duration = Duration::from_secs(10);

/// How long a killed child may take to disappear.
const CHILD_WAIT: Duration = Duration::from_secs(5);

async fn await_until(wait: Duration, what: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(wait, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect(what);
}

fn factory_settings(args: Vec<String>) -> nostream_config::Settings {
    let mut settings = testing::settings();
    settings.dvm = Some(Dvm {
        workers: Some(vec![DvmWorker {
            command: "sh".to_owned(),
            args: Some(args),
            kinds: None,
            timeout_ms: None,
        }]),
    });
    settings
}

fn factory_context(
    settings: nostream_config::Settings,
    events: Arc<testing::InMemoryEventRepository>,
    jobs: Arc<testing::InMemoryDvmJobRepository>,
) -> nostream_services::ServiceContext {
    let (hub, _receiver) = broadcast::channel(16);
    let http: Arc<dyn nostream_services::HttpClient> = testing::RecordingHttpClient::new();

    nostream_services::ServiceContext {
        settings: Arc::new(settings),
        clock: testing::clock(1_700_000_000_000),
        random: Arc::new(nostream_core::random::SystemRandom),
        keys: Arc::new(RelayKeySource::from_values(Some("01".repeat(32)), None)),
        stores: Arc::new(ServiceStores {
            events: Arc::clone(&events) as Arc<dyn nostream_storage::repositories::EventRepository>,
            users: testing::InMemoryUserRepository::new(),
            invoices: testing::InMemoryInvoiceRepository::new(),
            nip05: testing::InMemoryNip05Repository::new(),
            dvm_jobs: Arc::clone(&jobs)
                as Arc<dyn nostream_storage::repositories::DvmJobRepository>,
            notification_outbox: testing::InMemoryOutboxRepository::new(),
            notification_delivery_log: testing::InMemoryDeliveryLogRepository::new(),
            reports: testing::InMemoryReportRepository::new(),
        }),
        hub,
        http,
        fetch: testing::FakeNip05Fetch::new(),
        config_dir: std::path::PathBuf::from("/tmp"),
    }
}

#[tokio::test]
async fn a_second_run_of_the_dvm_spec_factory_starts_a_new_worker_and_dispatches() {
    let directory = tempfile::tempdir().expect("tempdir");
    let record = directory.path().join("requests.jsonl");
    let script = format!(
        "while IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; done",
        record.display()
    );
    let first = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "first");
    let second = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "second");
    let job_one = job_for(&first);
    let job_two = job_for(&second);
    let events = testing::InMemoryEventRepository::with_events(vec![first, second]);
    let jobs = testing::InMemoryDvmJobRepository::new();
    jobs.set_jobs(vec![job_one.clone()]);
    let context = factory_context(
        factory_settings(vec!["-c".to_owned(), script]),
        Arc::clone(&events),
        Arc::clone(&jobs),
    );
    let spec = dvm_specs(&context)
        .expect("the dvm spec")
        .into_iter()
        .next()
        .expect("one configured worker");

    let first_shutdown = ShutdownState::new();
    let first_run = tokio::spawn((spec.run)(first_shutdown.clone()));
    await_until(DISPATCH_WAIT, "the first run dispatches job 1", || {
        jobs.assigned()
            .iter()
            .any(|(id, index)| *id == job_one.id && *index == 0)
    })
    .await;

    first_shutdown.begin_draining();
    let first_result = tokio::time::timeout(CHILD_WAIT, first_run)
        .await
        .expect("the first run drains")
        .expect("the first run joins");
    assert!(first_result.is_ok(), "a drain is not an error");

    jobs.set_jobs(vec![job_two.clone()]);
    let second_shutdown = ShutdownState::new();
    let second_run = tokio::spawn((spec.run)(second_shutdown.clone()));
    await_until(
        DISPATCH_WAIT,
        "the second factory run dispatches job 2",
        || {
            jobs.assigned()
                .iter()
                .any(|(id, index)| *id == job_two.id && *index == 0)
        },
    )
    .await;
    assert_eq!(
        jobs.jobs()
            .into_iter()
            .find(|job| job.id == job_two.id)
            .expect("job 2")
            .status,
        DvmJobStatus::PickedUp
    );
    let record_path = record.clone();
    let expected = job_two.id.to_string();
    await_until(
        DISPATCH_WAIT,
        "the second run's child receives job 2",
        || {
            std::fs::read_to_string(&record_path)
                .map(|content| content.contains(&expected))
                .unwrap_or(false)
        },
    )
    .await;

    second_shutdown.begin_draining();
    let second_result = tokio::time::timeout(CHILD_WAIT, second_run)
        .await
        .expect("the second run drains")
        .expect("the second run joins");
    assert!(second_result.is_ok(), "a drain is not an error");
}

#[tokio::test]
async fn a_dropped_dvm_run_kills_its_child_and_fails_its_in_flight_jobs() {
    let directory = tempfile::tempdir().expect("tempdir");
    let pid_file = directory.path().join("pid");
    let record = directory.path().join("requests.jsonl");
    let script = format!(
        "echo $$ > '{0}.tmp' && mv '{0}.tmp' '{0}'; while IFS= read -r line; do printf '%s\\n' \"$line\" >> '{1}'; done",
        pid_file.display(),
        record.display()
    );
    let first = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "first");
    let second = testing::signed_event(&SECRET, Kind(5100), Vec::new(), "second");
    let job_one = job_for(&first);
    let job_two = job_for(&second);
    let events = testing::InMemoryEventRepository::with_events(vec![first, second]);
    let jobs = testing::InMemoryDvmJobRepository::new();
    jobs.set_jobs(vec![job_one.clone()]);
    let context = factory_context(
        factory_settings(vec!["-c".to_owned(), script]),
        Arc::clone(&events),
        Arc::clone(&jobs),
    );
    let spec = dvm_specs(&context)
        .expect("the dvm spec")
        .into_iter()
        .next()
        .expect("one configured worker");

    let shutdown = ShutdownState::new();
    let run = tokio::spawn((spec.run)(shutdown));
    let job_one_text = job_one.id.to_string();
    await_until(
        DISPATCH_WAIT,
        "the run reads the child's pid and dispatches job 1",
        || {
            std::fs::read_to_string(&pid_file).is_ok()
                && jobs.assigned().iter().any(|(id, _)| *id == job_one.id)
                && std::fs::read_to_string(&record)
                    .map(|content| content.contains(&job_one_text))
                    .unwrap_or(false)
        },
    )
    .await;
    let old_pid = std::fs::read_to_string(&pid_file)
        .expect("the child wrote its pid")
        .trim()
        .to_owned();
    assert!(
        alive(&old_pid),
        "the child is alive before the run is dropped"
    );

    run.abort();
    let joined = tokio::time::timeout(CHILD_WAIT, run)
        .await
        .expect("the aborted run ends");
    assert!(joined.expect_err("aborted").is_cancelled());

    await_until(
        CHILD_WAIT,
        "the dropped run kills its child and fails its in-flight job",
        || {
            !alive(&old_pid)
                && jobs
                    .jobs()
                    .into_iter()
                    .any(|job| job.id == job_one.id && job.status == DvmJobStatus::Failed)
        },
    )
    .await;
    let failure = jobs
        .updates()
        .into_iter()
        .find(|update| update.id == job_one.id)
        .expect("the in-flight job failed");
    assert_eq!(failure.status, DvmJobStatus::Failed);
    assert_eq!(
        failure.error,
        FieldUpdate::Set("worker shutting down".to_owned())
    );

    jobs.set_jobs(vec![job_two.clone()]);
    let second_shutdown = ShutdownState::new();
    let second_run = tokio::spawn((spec.run)(second_shutdown.clone()));
    await_until(
        DISPATCH_WAIT,
        "the next factory run dispatches a seeded job",
        || {
            jobs.assigned()
                .iter()
                .any(|(id, index)| *id == job_two.id && *index == 0)
        },
    )
    .await;
    let new_pid = tokio::time::timeout(DISPATCH_WAIT, async {
        loop {
            if let Ok(pid) = std::fs::read_to_string(&pid_file) {
                let pid = pid.trim().to_owned();
                if !pid.is_empty() && pid != old_pid {
                    return pid;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the next run starts a new child");
    assert!(alive(&new_pid), "the new child is alive");
    assert!(
        std::fs::read_to_string(&record)
            .expect("the child recorded the request")
            .contains(&job_two.id.to_string()),
        "the new child received the seeded job"
    );

    second_shutdown.begin_draining();
    let second_result = tokio::time::timeout(CHILD_WAIT, second_run)
        .await
        .expect("the second run drains")
        .expect("the second run joins");
    assert!(second_result.is_ok(), "a drain is not an error");
}
