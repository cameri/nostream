//! The worker model: the runtime thread count, respawn, the drain deadline and registration.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use nostream_config::settings::{Dvm, DvmWorker};
use nostream_core::lifecycle::ShutdownState;
use nostream_core::random::SystemRandom;
use nostream_core::relay_key::RelayKeySource;
use nostream_services::ServiceContext;
use nostream_services::error::ServicesError;
use nostream_services::scheduler::{
    Supervisor, WorkerSpec, resolve_worker_count, supervisor_drain_deadline,
};
use nostream_services::testing;
use tokio::sync::broadcast;

fn context(settings: nostream_config::Settings) -> ServiceContext {
    let (hub, _receiver) = broadcast::channel(16);
    let client = testing::RecordingHttpClient::new();
    let http: Arc<dyn nostream_services::HttpClient> = client;

    ServiceContext {
        settings: Arc::new(settings),
        clock: testing::clock(1_700_000_000_000),
        random: Arc::new(SystemRandom),
        keys: Arc::new(RelayKeySource::from_values(None, None)),
        stores: Arc::new(nostream_services::unavailable::stores()),
        hub,
        http,
        fetch: testing::FakeNip05Fetch::new(),
        config_dir: std::path::PathBuf::from("/tmp"),
    }
}

#[test]
fn worker_count_follows_the_environment_then_the_settings_then_the_cpus() {
    let cpus = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1);

    assert_eq!(resolve_worker_count(Some("2"), 0), 2);
    assert_eq!(resolve_worker_count(None, 2), 2);
    assert_eq!(resolve_worker_count(None, 0), cpus);
    assert_eq!(resolve_worker_count(Some("abc"), 0), cpus);
    assert_eq!(resolve_worker_count(Some("0"), 0), cpus);
    assert_eq!(resolve_worker_count(Some("-1"), 0), cpus);
    assert_eq!(resolve_worker_count(Some("abc"), 2), 2);
}

#[tokio::test]
async fn respawn_restarts_a_failed_worker_and_not_a_clean_one() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let shutdown = ShutdownState::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let clean_runs = Arc::new(AtomicUsize::new(0));

    let failing_runs = Arc::clone(&runs);
    let clean_for_loop = Arc::clone(&clean_runs);

    let mut supervisor = Supervisor::new(shutdown.clone())
        .with_restart_delay(Duration::from_millis(20))
        .with_drain_deadline(Duration::from_secs(2));

    supervisor.register(WorkerSpec::new(
        "failing",
        Box::new(move |_shutdown| {
            let runs = Arc::clone(&failing_runs);
            Box::pin(async move {
                let attempt = runs.fetch_add(1, Ordering::SeqCst) + 1;

                if attempt < 3 {
                    Err(ServicesError::Configuration("synthetic failure".to_owned()))
                } else {
                    Ok(())
                }
            })
        }),
    ));
    supervisor.register(WorkerSpec::new(
        "clean",
        Box::new(move |_shutdown| {
            let runs = Arc::clone(&clean_for_loop);
            Box::pin(async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        }),
    ));

    let task = tokio::spawn(supervisor.run());

    let deadline = Instant::now() + Duration::from_secs(3);
    while runs.load(Ordering::SeqCst) < 3 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    assert!(
        runs.load(Ordering::SeqCst) >= 2,
        "the failing worker ran again, got {}",
        runs.load(Ordering::SeqCst)
    );

    tokio::time::sleep(Duration::from_millis(50)).await;
    shutdown.begin_draining();

    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the supervisor stops")
        .expect("join")
        .expect("the supervisor returns Ok");

    assert_eq!(
        clean_runs.load(Ordering::SeqCst),
        1,
        "a worker that returned Ok is not restarted"
    );

    let logs = String::from_utf8(
        buffer
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone(),
    )
    .unwrap_or_default();
    assert!(
        logs.contains("worker failed; restarting after the restart delay"),
        "the restart is logged, got: {logs}"
    );
    assert!(
        logs.contains("worker=\"failing\"") && logs.contains("attempt=1"),
        "the log names the worker and the attempt, got: {logs}"
    );
}

/// A panic is not an `Err` from the worker: it surfaces as `JoinError`, which carries only the
/// task id. Without the id-to-worker mapping the worker stays dead while the daemon serves.
#[tokio::test]
async fn a_panicked_worker_is_restarted() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let shutdown = ShutdownState::new();
    let runs = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&runs);

    let mut supervisor = Supervisor::new(shutdown.clone())
        .with_restart_delay(Duration::from_millis(20))
        .with_drain_deadline(Duration::from_secs(2));

    supervisor.register(WorkerSpec::new(
        "panicking",
        Box::new(move |shutdown| {
            let runs = Arc::clone(&counter);
            Box::pin(async move {
                let attempt = runs.fetch_add(1, Ordering::SeqCst) + 1;

                if attempt == 1 {
                    panic!("synthetic panic");
                }

                shutdown.wait_for_drain().await;
                Ok(())
            })
        }),
    ));

    let task = tokio::spawn(supervisor.run());

    let deadline = Instant::now() + Duration::from_secs(3);
    while runs.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    assert!(
        runs.load(Ordering::SeqCst) >= 2,
        "the panicked worker ran again, got {}",
        runs.load(Ordering::SeqCst)
    );

    shutdown.begin_draining();

    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the supervisor stops")
        .expect("join")
        .expect("the supervisor returns Ok");

    let logs = String::from_utf8(
        buffer
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone(),
    )
    .unwrap_or_default();
    assert!(
        logs.contains("worker panicked; restarting after the restart delay"),
        "the panic is reported as a restart, got: {logs}"
    );
    assert!(
        logs.contains("worker=\"panicking\"") && logs.contains("attempt=1"),
        "the log names the worker and the attempt, got: {logs}"
    );
}

#[derive(Clone, Default)]
struct Buffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend_from_slice(bytes);

        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
    type Writer = Buffer;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn the_drain_deadline_aborts_a_worker_that_ignores_it() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    struct MarkDrop(Arc<AtomicBool>);

    impl Drop for MarkDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let shutdown = ShutdownState::new();
    let mut supervisor = Supervisor::new(shutdown.clone())
        .with_restart_delay(Duration::from_millis(10))
        .with_drain_deadline(Duration::from_millis(150));
    let dropped = Arc::new(AtomicBool::new(false));
    let waiter_saw_dropped = Arc::new(AtomicBool::new(false));
    let worker_dropped = Arc::clone(&dropped);
    let cleanup_dropped = Arc::clone(&dropped);
    let cleanup_saw_dropped = Arc::clone(&waiter_saw_dropped);

    supervisor.register(
        WorkerSpec::new(
            "stubborn",
            Box::new(move |_shutdown| {
                let dropped = Arc::clone(&worker_dropped);
                Box::pin(async move {
                    let _guard = MarkDrop(dropped);
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    Ok(())
                })
            }),
        )
        .with_cleanup_waiter(Box::new(move || {
            let dropped = Arc::clone(&cleanup_dropped);
            let saw_dropped = Arc::clone(&cleanup_saw_dropped);
            Box::pin(async move {
                saw_dropped.store(dropped.load(Ordering::SeqCst), Ordering::SeqCst);
            })
        })),
    );

    let task = tokio::spawn(supervisor.run());
    tokio::time::sleep(Duration::from_millis(30)).await;

    let started = Instant::now();
    shutdown.begin_draining();

    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the deadline ends the supervisor")
        .expect("join")
        .expect("the supervisor returns Ok");

    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "the supervisor waited for the deadline, took {:?}",
        started.elapsed()
    );

    let logs = String::from_utf8(
        buffer
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone(),
    )
    .unwrap_or_default();

    assert!(
        logs.contains("terminating workers after the drain deadline"),
        "the deadline warning is logged, got: {logs}"
    );
    assert!(
        waiter_saw_dropped.load(Ordering::SeqCst),
        "the cleanup waiter runs after the aborted worker future has been dropped"
    );
}

/// A worker that uses the full drain deadline leaves no fresh window for its cleanup.
#[tokio::test]
async fn the_drain_bounds_a_stalled_cleanup_waiter() {
    let shutdown = ShutdownState::new();
    let mut supervisor =
        Supervisor::new(shutdown.clone()).with_drain_deadline(Duration::from_millis(500));
    let ran = Arc::new(AtomicBool::new(false));
    let cleanup_ran = Arc::clone(&ran);
    supervisor.register(
        WorkerSpec::new(
            "stalled-cleanup",
            Box::new(|_shutdown| {
                Box::pin(async move {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    Ok(())
                })
            }),
        )
        .with_cleanup_waiter(Box::new(move || {
            let cleanup_ran = Arc::clone(&cleanup_ran);
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                cleanup_ran.store(true, Ordering::SeqCst);
            })
        })),
    );

    let task = tokio::spawn(supervisor.run());
    tokio::time::sleep(Duration::from_millis(20)).await;

    let started = Instant::now();
    shutdown.begin_draining();
    let result = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("the drain deadline ends the supervisor")
        .expect("join");
    assert!(result.is_ok(), "the supervisor returns Ok");
    assert!(
        !ran.load(Ordering::SeqCst),
        "cleanup gets no fresh window after the drain deadline"
    );
    assert!(
        started.elapsed() < Duration::from_millis(800),
        "shutdown stays within the drain deadline, took {:?}",
        started.elapsed()
    );
}

/// One stalled cleanup waiter does not stop another worker's cleanup from running within the
/// same drain deadline.
#[tokio::test]
async fn a_completing_cleanup_waiter_runs_beside_a_stalled_one() {
    let shutdown = ShutdownState::new();
    let mut supervisor =
        Supervisor::new(shutdown.clone()).with_drain_deadline(Duration::from_millis(300));
    let completed = Arc::new(AtomicBool::new(false));
    let completing = Arc::clone(&completed);

    supervisor.register(
        WorkerSpec::new(
            "stalled-cleanup",
            Box::new(|shutdown| {
                Box::pin(async move {
                    shutdown.wait_for_drain().await;
                    Ok(())
                })
            }),
        )
        .with_cleanup_waiter(Box::new(|| Box::pin(std::future::pending()))),
    );
    supervisor.register(
        WorkerSpec::new(
            "completing-cleanup",
            Box::new(|shutdown| {
                Box::pin(async move {
                    shutdown.wait_for_drain().await;
                    Ok(())
                })
            }),
        )
        .with_cleanup_waiter(Box::new(move || {
            let completed = Arc::clone(&completing);
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                completed.store(true, Ordering::SeqCst);
            })
        })),
    );

    let task = tokio::spawn(supervisor.run());
    tokio::time::sleep(Duration::from_millis(20)).await;

    let started = Instant::now();
    shutdown.begin_draining();
    let result = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("the drain deadline ends the supervisor")
        .expect("join");
    assert!(result.is_ok(), "the supervisor returns Ok");
    assert!(
        completed.load(Ordering::SeqCst),
        "the completing cleanup waiter ran within the drain deadline"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(200),
        "the stalled waiter still held the supervisor to the deadline, took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn the_drain_returns_as_soon_as_a_cooperating_worker_ends() {
    let shutdown = ShutdownState::new();
    let mut supervisor =
        Supervisor::new(shutdown.clone()).with_drain_deadline(Duration::from_secs(5));

    supervisor.register(WorkerSpec::new(
        "cooperative",
        Box::new(move |shutdown| {
            Box::pin(async move {
                shutdown.wait_for_drain().await;
                Ok(())
            })
        }),
    ));

    let task = tokio::spawn(supervisor.run());
    tokio::time::sleep(Duration::from_millis(20)).await;

    let started = Instant::now();
    shutdown.begin_draining();

    tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("the supervisor returns as soon as the last worker ends")
        .expect("join")
        .expect("the supervisor returns Ok");

    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_drain_deadline_is_the_websocket_timeout_plus_five_seconds() {
    assert_eq!(
        supervisor_drain_deadline(None),
        Duration::from_millis(35_000)
    );
    assert_eq!(
        supervisor_drain_deadline(Some("0")),
        Duration::from_millis(5_000)
    );
    assert_eq!(
        supervisor_drain_deadline(Some("1000")),
        Duration::from_millis(6_000)
    );
}

#[test]
fn register_one_spec_per_dvm_worker() {
    let mut settings = testing::settings();

    settings.dvm = Some(Dvm {
        workers: Some(Vec::new()),
    });
    assert_eq!(
        nostream_services::workers::dvm_orchestrator::dvm_specs(&context(settings.clone()))
            .expect("specs")
            .len(),
        0
    );

    settings.dvm = None;
    assert_eq!(
        nostream_services::workers::dvm_orchestrator::dvm_specs(&context(settings.clone()))
            .expect("specs")
            .len(),
        0
    );

    settings.dvm = Some(Dvm {
        workers: Some(vec![
            DvmWorker {
                command: "/bin/sh".to_owned(),
                args: Some(vec!["-c".to_owned(), "cat".to_owned()]),
                kinds: None,
                timeout_ms: None,
            },
            DvmWorker {
                command: "/bin/sh".to_owned(),
                args: Some(vec!["-c".to_owned(), "cat".to_owned()]),
                kinds: Some(vec![5000]),
                timeout_ms: Some(1_000),
            },
        ]),
    });
    assert_eq!(
        nostream_services::workers::dvm_orchestrator::dvm_specs(&context(settings))
            .expect("specs")
            .len(),
        2
    );
}
