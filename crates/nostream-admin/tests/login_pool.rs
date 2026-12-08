//! AC1–AC3 — the login verification pool's wait is bounded (ADR 0028, D24–D26): a burst that
//! holds every permit refuses the login that cannot get one at the bound, an honest burst still
//! signs in, and the `ADMIN_PASSWORD` override answers without ever awaiting a permit.
//!
//! The double is a gate rather than a delay: a verifier that merely slept would let the base
//! serve the fifth login too, and a latency assertion could pass there, while a gate leaves the
//! fifth queued forever at the base and reddens the outer guard.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use common::{Fixture, PASSWORD, Response, TestServer};
use nostream_admin::state::{LoginVerification, LoginVerifier};

/// The bound `state.rs` enforces (`LOGIN_VERIFICATION_WAIT`).
const WAIT: Duration = Duration::from_secs(3);

/// Twice the bound: a refusal later than this is a regression, not scheduling noise.
const WAIT_CEILING: Duration = Duration::from_secs(6);

/// The outer guard: a login still unanswered here is the base's unbounded queue.
const GUARD: Duration = Duration::from_secs(10);

/// The permits `MAX_CONCURRENT_LOGIN_VERIFICATIONS` hands out.
const PERMITS: usize = 4;

/// A verifier that blocks every call until the test releases it, and counts the calls it has
/// entered — the pool is saturated exactly while the count is [`PERMITS`].
#[derive(Clone, Default)]
struct Gate {
    inner: Arc<(Mutex<bool>, Condvar)>,
    entered: Arc<AtomicUsize>,
}

impl Gate {
    fn verifier(&self) -> LoginVerifier {
        let gate = self.clone();
        Arc::new(move |_password: &str, _stored: &str| {
            let (lock, released) = &*gate.inner;
            // Counted under the lock, so an observed entry means this verifier holds the gate and
            // is about to park: a `release()` cannot land between the count and the `wait` and let
            // the verifier through without the notification.
            let mut open = lock.lock().unwrap();
            gate.entered.fetch_add(1, Ordering::SeqCst);
            while !*open {
                open = released.wait(open).unwrap();
            }
            // A released verification is a failed one, so its login answers `401`.
            false
        })
    }

    fn release(&self) {
        let (lock, released) = &*self.inner;
        *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        released.notify_all();
    }

    fn entered(&self) -> usize {
        self.entered.load(Ordering::SeqCst)
    }
}

/// Releases the gate however the test leaves scope — including a panic between the first request
/// and the test's own release, where a parked verifier would hang the binary at runtime shutdown.
/// `#[must_use]` because `GateGuard { .. };` would release before any request and silently
/// collapse the saturation the tests assert.
#[must_use]
struct GateGuard {
    gate: Gate,
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        self.gate.release();
    }
}

fn login_body() -> String {
    format!("{{\"password\":\"{PASSWORD}\"}}")
}

/// One hash-path login over the surface.
async fn login(server: &TestServer, body: &str) -> Response {
    server
        .request(
            "POST",
            "/admin/login",
            &[("content-type", "application/json")],
            Some(body.as_bytes()),
        )
        .await
}

/// One hash-path login, timed from the request's start to its answer; a `503` releases the
/// gate, which is how the other four finish.
async fn gated_login(server: &TestServer, gate: &Gate, body: &str) -> (Duration, Response) {
    let started = Instant::now();
    let response = login(server, body).await;
    if response.status == 503 {
        gate.release();
    }
    (started.elapsed(), response)
}

#[tokio::test]
async fn the_fifth_login_is_refused_when_the_pool_is_busy() {
    let gate = Gate::default();
    let _guard = GateGuard { gate: gate.clone() };
    let fixture = Fixture {
        login_verifier: Some(gate.verifier()),
        ..Fixture::default()
    };
    let server = TestServer::start_with(fixture).await;
    let body = login_body();

    let burst = async {
        tokio::join!(
            gated_login(&server, &gate, &body),
            gated_login(&server, &gate, &body),
            gated_login(&server, &gate, &body),
            gated_login(&server, &gate, &body),
            gated_login(&server, &gate, &body),
        )
    };
    let joined = match tokio::time::timeout(GUARD, burst).await {
        Ok(joined) => joined,
        // The guard releases the gate as this panic unwinds, so the blocked verifications
        // return and the runtime can shut down.
        Err(_) => panic!("no login was refused within {GUARD:?}: the pool's wait is unbounded"),
    };
    let responses = [joined.0, joined.1, joined.2, joined.3, joined.4];
    let statuses: Vec<u16> = responses
        .iter()
        .map(|(_, response)| response.status)
        .collect();

    let refused: Vec<&(Duration, Response)> = responses
        .iter()
        .filter(|(_, response)| response.status == 503)
        .collect();
    assert_eq!(refused.len(), 1, "exactly one refusal, got {statuses:?}");
    assert_eq!(
        gate.entered(),
        PERMITS,
        "the refused login reached no verifier"
    );

    let (elapsed, response) = refused[0];
    assert_eq!(response.json()["error"], "Service unavailable");
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert!(*elapsed >= WAIT, "the refusal waits the bound: {elapsed:?}");
    assert!(
        *elapsed < WAIT_CEILING,
        "the refusal stays under the ceiling: {elapsed:?}"
    );

    for (elapsed, response) in &responses {
        if response.status != 503 {
            assert_eq!(
                response.status,
                401,
                "a released verification fails ({elapsed:?}): {}",
                response.text()
            );
        }
    }
}

#[tokio::test]
async fn an_honest_burst_still_signs_in() {
    let fast: LoginVerifier = Arc::new(|_password: &str, _stored: &str| true);
    let fixture = Fixture {
        login_verifier: Some(fast),
        ..Fixture::default()
    };
    let server = TestServer::start_with(fixture).await;
    let body = login_body();

    let (a, b, c, d, e) = tokio::join!(
        login(&server, &body),
        login(&server, &body),
        login(&server, &body),
        login(&server, &body),
        login(&server, &body),
    );

    for (index, response) in [a, b, c, d, e].iter().enumerate() {
        assert_eq!(response.status, 200, "login {index}: {}", response.text());
        assert!(
            response.header("set-cookie").is_some(),
            "login {index} carries its session cookie"
        );
    }
}

#[tokio::test]
async fn the_admin_password_override_skips_the_pool() {
    let gate = Gate::default();
    let _guard = GateGuard { gate: gate.clone() };
    let fixture = Fixture {
        password_override: Some("plain-text".to_owned()),
        login_verifier: Some(gate.verifier()),
        ..Fixture::default()
    };
    let server = TestServer::start_with(fixture).await;

    // Four verifications hold every permit. They reach the pool through `AdminState` directly:
    // with an override configured the HTTP surface never takes the hash path, so no request can
    // be the thing that occupies the pool.
    let mut holding = Vec::new();
    for _ in 0..PERMITS {
        let state = Arc::clone(&server.state);
        holding.push(tokio::spawn(async move {
            state
                .verify_admin_password(PASSWORD.to_owned(), common::PASSWORD_HASH.to_owned())
                .await
        }));
    }
    match tokio::time::timeout(GUARD, async {
        while gate.entered() < PERMITS {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    {
        Ok(()) => {}
        // The guard releases the gate as this panic unwinds, so the blocked verifications
        // return and the runtime can shut down.
        Err(_) => panic!("four verifications did not reach the pool within {GUARD:?}"),
    }

    let started = Instant::now();
    let override_login = server
        .request(
            "POST",
            "/admin/login",
            &[("content-type", "application/json")],
            Some(br#"{"password":"plain-text"}"#),
        )
        .await;
    let elapsed = started.elapsed();
    // The answer was taken while every permit was held; release before asserting so a failed
    // assertion cannot leave four verifications gated.
    gate.release();
    assert_eq!(
        override_login.status,
        200,
        "the override answers while the pool is busy: {}",
        override_login.text()
    );
    assert!(override_login.header("set-cookie").is_some());
    assert!(
        elapsed < WAIT,
        "the override never awaits a permit: {elapsed:?}"
    );

    for held in holding {
        assert_eq!(held.await.unwrap(), LoginVerification::Failed);
    }
}

/// Dropping the guard releases a verifier already parked in `Condvar::wait` — the property that
/// keeps a panic between the first request and the test's own release from hanging the binary at
/// runtime shutdown. The counter is incremented under the gate's lock, so an observed entry is a
/// verifier that is about to park: a `release()` whose `notify_all()` went missing leaves this
/// test red at `GUARD` instead of passing because the verifier had not reached the wait yet.
#[test]
fn dropping_the_guard_releases_a_parked_verification() {
    let gate = Gate::default();
    let guard = GateGuard { gate: gate.clone() };
    let verifier = gate.verifier();
    let (answered, returned) = std::sync::mpsc::channel();
    let parked = std::thread::spawn(move || {
        let _ = answered.send(verifier(PASSWORD, common::PASSWORD_HASH));
    });

    let deadline = Instant::now() + GUARD;
    while gate.entered() == 0 {
        assert!(
            Instant::now() < deadline,
            "the verifier did not enter the gate within {GUARD:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    drop(guard);
    let verified = returned
        .recv_timeout(GUARD)
        .expect("dropping the guard releases the parked verification");
    assert!(!verified, "a released verification fails");
    parked.join().expect("the verifier thread does not panic");
}
