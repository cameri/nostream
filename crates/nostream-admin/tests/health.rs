//! Health endpoint and dashboard card behaviour (#1334).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::future::pending;
use std::sync::Arc;

use common::{Fixture, TestServer};
use nostream_core::Pubkey;
use nostream_storage::StorageError;
use nostream_storage::repositories::{
    Nip05Verification, Nip05VerificationRepository, StorageFuture,
};

struct FailingNip05Repository;

impl Nip05VerificationRepository for FailingNip05Repository {
    fn find_by_pubkey<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
    ) -> StorageFuture<'a, Option<Nip05Verification>> {
        Box::pin(async {
            Err(StorageError::InvalidArgument {
                message: "injected probe error",
            })
        })
    }

    fn upsert<'a>(&'a self, _verification: &'a Nip05Verification) -> StorageFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    fn find_pending_verifications<'a>(
        &'a self,
        _update_frequency_ms: i64,
        _max_failures: i32,
        _limit: u64,
    ) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn list_verifications<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn delete_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }
}

struct PendingNip05Repository;

impl Nip05VerificationRepository for PendingNip05Repository {
    fn find_by_pubkey<'a>(
        &'a self,
        _pubkey: &'a Pubkey,
    ) -> StorageFuture<'a, Option<Nip05Verification>> {
        Box::pin(pending())
    }

    fn upsert<'a>(&'a self, _verification: &'a Nip05Verification) -> StorageFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    fn find_pending_verifications<'a>(
        &'a self,
        _update_frequency_ms: i64,
        _max_failures: i32,
        _limit: u64,
    ) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn list_verifications<'a>(&'a self, _limit: u64) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn delete_by_pubkey<'a>(&'a self, _pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async { Ok(0) })
    }
}

#[tokio::test]
async fn a_healthy_store_reports_an_ok_status() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let response = server.get_with("/admin/health", &cookie).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let health = response.json();
    assert_eq!(health["status"], "ok", "{health}");
    assert_eq!(health["database"]["ok"], true, "{health}");
    assert!(health.get("redis").is_none(), "{health}");

    let dashboard = server.get_with("/admin", &cookie).await;
    assert_eq!(dashboard.status, 200);
    let html = dashboard.text();
    assert!(
        html.contains(r#"id="metric-redis-card" class="col-6 col-md-3 d-none""#),
        "Redis health card must start hidden when Rust omits health.redis"
    );

    let js = server.get_with("/admin/assets/dashboard.js", &cookie).await;
    assert_eq!(js.status, 200);
    let temp = tempfile::tempdir().expect("tempdir");
    let js_path = temp.path().join("dashboard.js");
    std::fs::write(&js_path, js.text()).expect("write dashboard.js");

    let script = r#"
const fs = require('fs');
const assert = (cond, msg) => { if (!cond) throw new Error(msg); };
class ClassList {
  constructor(initial) { this.set = new Set(initial); }
  add(...cs) { cs.forEach((c) => this.set.add(c)); }
  remove(...cs) { cs.forEach((c) => this.set.delete(c)); }
  toggle(c, force) {
    if (force === undefined) {
      if (this.set.has(c)) { this.set.delete(c); return false; }
      this.set.add(c); return true;
    }
    if (force) { this.set.add(c); return true; }
    this.set.delete(c); return false;
  }
  contains(c) { return this.set.has(c); }
}
class El {
  constructor(id, classes = []) {
    this.id = id;
    this.children = [];
    this.textContent = '';
    this.innerHTML = '';
    this.dataset = {};
    this.classList = new ClassList(classes);
    this.listeners = {};
  }
  addEventListener(ev, fn) { (this.listeners[ev] ||= []).push(fn); }
  setAttribute() {}
  querySelector() { return null; }
  replaceChildren(...nodes) { this.children = nodes; this.textContent = nodes.map((n) => n.textContent).join(''); }
  appendChild(node) { this.children.push(node); this.textContent += node.textContent; }
}
const redisCard = new El('metric-redis-card', ['col-6', 'col-md-3', 'd-none']);
const healthCards = [
  new El('sys-card', ['col-6', 'col-md-4']),
  new El('prom-card', ['col-6', 'col-md-4']),
  new El('db-card', ['col-6', 'col-md-4']),
  redisCard,
];
const elements = new Map([
  ['metric-redis-card', redisCard],
  ['metric-status', new El('metric-status')],
  ['metric-prometheus', new El('metric-prometheus')],
  ['metric-database', new El('metric-database')],
  ['metric-redis', new El('metric-redis')],
]);
global.window = { __ADMIN_OPS__: null, addEventListener() {} };
global.fetch = async () => ({ ok: false, status: 401, json: async () => ({}) });
global.EventSource = class { constructor(u) { this.url = u; } addEventListener() {} close() {} };
global.setInterval = () => 0;
global.clearInterval = () => {};
global.document = {
  body: new El('body'),
  getElementById(id) {
    if (!elements.has(id)) elements.set(id, new El(id));
    return elements.get(id);
  },
  querySelectorAll(sel) { return sel === '[data-health-card]' ? healthCards : []; },
  addEventListener() {},
  createElement(tag) { return new El(tag); },
  createTextNode(text) { return { textContent: String(text) }; },
};
let src = fs.readFileSync(process.argv[1], 'utf8');
src = src.replace(
  '    updateSystemAlert(snapshot)\n  }',
  '    updateSystemAlert(snapshot)\n  }\n  global.__updateSnapshot = updateSnapshot;',
);
eval(src);
global.__updateSnapshot({
  timestamp: Date.now(),
  status: 'ok',
  prometheus: { available: false },
  health: { database: { ok: true } },
  metrics: {},
});
assert(redisCard.classList.contains('d-none'), 'Rust snapshot must keep Redis card hidden');
assert(healthCards[0].classList.contains('col-md-4'), 'Rust snapshot must use 3-column layout');

global.__updateSnapshot({
  timestamp: Date.now(),
  status: 'degraded',
  prometheus: { available: true },
  health: { database: { ok: true }, redis: { ok: false } },
  metrics: {},
});
assert(!redisCard.classList.contains('d-none'), 'TS snapshot with health.redis must show Redis card');
assert(healthCards[0].classList.contains('col-md-3'), 'TS snapshot must use 4-column layout');
assert(elements.get('metric-redis').textContent.includes('[FAULT]'), 'TS Redis fault must paint [FAULT]');
assert(elements.get('metric-redis').classList.contains('status-down'), 'TS Redis fault must set status-down');
"#;

    let output = std::process::Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&js_path)
        .output()
        .expect("run node health harness");
    assert!(
        output.status.success(),
        "node health harness failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn a_failing_store_probe_reports_a_degraded_status() {
    let fixture = Fixture {
        nip05: Some(Arc::new(FailingNip05Repository)),
        ..Fixture::default()
    };
    let server = TestServer::start_with(fixture).await;
    let cookie = server.login().await;

    let response = server.get_with("/admin/health", &cookie).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let health = response.json();
    assert_eq!(health["database"]["ok"], false, "{health}");
    assert_eq!(health["status"], "degraded", "{health}");
}

#[tokio::test]
async fn a_timed_out_store_probe_reports_a_degraded_status() {
    let fixture = Fixture {
        nip05: Some(Arc::new(PendingNip05Repository)),
        ..Fixture::default()
    };
    let server = TestServer::start_with(fixture).await;
    let cookie = server.login().await;

    let response = server.get_with("/admin/health", &cookie).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let health = response.json();
    assert_eq!(health["database"]["ok"], false, "{health}");
    assert_eq!(health["status"], "degraded", "{health}");
}
