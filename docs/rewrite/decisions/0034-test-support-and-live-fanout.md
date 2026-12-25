# ADR 0034: Test support behind a `testing` feature, and one encoding per live fan-out

- **Status:** accepted (job 078, issues #1210 and #1211)
- **Deciders:** the rewrite team, on both issues' requests and this job's spec and recon; the
  scope decision behind D46 — gate the modules, merge no double — is recorded here and on
  #1210 by the PR's comment, not put to the approver again
- **Date:** 2026-12-11

## Context

Two cost defects, one in each direction of the same seam: the test doubles ship inside the
libraries, and the live fan-out pays one serialization per subscription.

**Test support compiled into two libraries.** `crates/nostream-relay/src/testing.rs` (2 297
lines) and `crates/nostream-services/src/testing.rs` (2 000 lines) were unconditional
`pub mod` (`crates/nostream-relay/src/lib.rs:64`, `crates/nostream-services/src/lib.rs:47`),
and each header explained why: the integration tests and `nostreamd`'s tests link the crate as
a dependency, and a `#[cfg(test)]` module is invisible to a dependency. A `--release
--all-features` build of `nostream-relay` therefore carried **117** demangled
`InMemoryEventRepository` lines in `libnostream_relay.rlib`, while the release binary carried
none — the cost was rlib size, compile time and a public surface of test support, not dead
code in the daemon. `pub mod unavailable` sits beside both modules and is a different family:
a store answering `StorageError::NotImplemented`, and the home of `ServiceStores`, which is
production API (`crates/nostream-services/src/context.rs:16`).

The reason the headers gave is exactly what a `[dev-dependencies]` feature satisfies. Two cargo
mechanisms were probed in the builder (job 078's recon): a self dev-dependency with
`features = ["testing"]` makes the integration tests see the module (`p1`, exit 0); without it
they fail `E0433` (`p2`); `[[test]] required-features` **silently skips** the target when the
feature is off (`p3`) — a green run that proved nothing, so it was refused.

**The accept-and-broadcast path.** `handle` received an owned `Event` and passed `&Event` to
the strategy. Every arm that stored a row cloned the event into its record (one
`EventRecord::from_event` clone, or `default.rs`'s inline duplicate) and then built
`Arc::new(event.clone())` to broadcast — 11 sites in 11 files, a twelfth producer in
`nip43_membership.rs`, 12 `event.clone()` occurrences across the strategy files. A receiver
walked every matching subscription on its socket and called `FrameSink::send`, which encoded
with `RelayMessage::to_text` — so one publish was serialized once per matching subscription per
connection: two subscriptions on one socket cost two full event serializations, and C
connections cost C.

## Decisions

| id | record | what |
|---|---|---|
| D45 | this ADR | both test-support modules are behind `#[cfg(any(test, feature = "testing"))]`; three features and five dev-dependency entries make the outside consumers see them; `unavailable` and `ServiceStores` are untouched |
| D46 | this ADR | the two `InMemoryEventRepository` doubles are **not** merged: the gate is a partial fix of #1210, its unification is a follow-up issue, and #1210 stays open until it lands |
| D47 | this ADR | CI asserts the shipping property on a **default-feature** release build: zero fake symbols in the two rlibs and zero `testing` edges in `nostreamd`'s normal and build tree; the existing `--all-features` release build proves neither |
| D48 | this ADR | `handle` wraps the accepted event in one `Arc<Event>` before the strategy runs; `EventStrategy::execute` takes `&Arc<Event>`; ADR 0004's signature section is amended |
| D49 | this ADR | the hub carries `Arc<PublishedEvent>`, whose body is a `OnceLock`-lazy `EncodedEventBody`; live dispatch encodes once and builds one frame per subscription; stored reads keep `FrameSink::send` and `to_text` |
| D50 | this ADR | the oracle is a counting encoder in `nostream-core` behind the same `testing` seam, read by a new `tests/fanout_encoding.rs` (deltas 0 / 1 / 1) and guarded per arm by a directory-scanning test over `src/strategies/` |

### D45 — A `testing` feature, `cfg(any(test, feature = "testing"))`, and six manifests

`nostream-core` declares `testing = []`; `nostream-relay` declares
`testing = ["nostream-core/testing"]`; `nostream-services` declares
`testing = ["nostream-relay/testing"]`. The forwarding is mandatory and not stylistic:
`nostream-services`' testing module is non-`#[cfg(test)]` code that calls two
`nostream_relay::testing` items (`crates/nostream-services/src/testing.rs:44`, `:1969`), so a
gate on relay's module without the forwarding leaves services uncompilable under its own
feature. Relay forwards to core because D50's counter lives there.

Both declarations became `#[cfg(any(test, feature = "testing"))] pub mod testing;` rather than
`#[cfg(feature = "testing")]`, so each crate's own unit tests — `relay/src/handlers/subscribe.rs`,
`relay/src/transport.rs`, `relay/src/testing.rs`'s six tests — keep compiling without the
feature. No `cfg(any(test, …))` form existed in the tree before this; both module headers were
rewritten to state the mechanism instead of "compiled into the library".

The six changed manifests are core, relay, services, admin, cli and nostreamd: the three
features above, and the consumer entries that enable them —

- `nostream-relay` and `nostream-services`: a self `[dev-dependencies]` entry with
  `features = ["testing"]`, for their own `tests/` targets;
- `nostream-admin`: `nostream-relay` gains the feature in `[dev-dependencies]`
  (`tests/rate_limit.rs` uses `FailingLimiter`);
- `nostream-cli`: `nostream-services` gains it (`tests/import_cli.rs`);
- `nostreamd`: the existing `nostream-relay` dev-dependency gains it (three test files).

No crate gains a dependency it did not already have, no `[[test]] required-features` block is
used, and `Cargo.lock` gains only the two self-edges.

`pub mod unavailable` stays ungated in both crates, and `ServiceStores` keeps its re-export
(`crates/nostream-services/src/lib.rs:56`): it is production API and `nostream-mcp`'s tests use
it without a feature.

### D46 — The doubles are not merged, and this is a partial fix of #1210

#1210 asks for "one in-memory implementation". This change does not meet that, and says so in
the issue: the two `InMemoryEventRepository` types
(`crates/nostream-relay/src/testing.rs:167,456` and
`crates/nostream-services/src/testing.rs:327,486`) are two *different* doubles, not two
revisions of one. 15 of the 16 measured behaviours differ; `events()` is the one row that
agrees:

| behaviour | relay fake | services fake |
|---|---|---|
| `create` duplicate id | returns 0, does not write (`:470-475`) | always writes, returns 1 (`:487-500`) |
| `create` recording | not recorded | every record pushed to `creates` (`:489-493`) |
| `upsert` | replaceable semantics: dedup key, `supersedes`, 0 when stored wins (`:490-549`) | calls `create` (`:517-519`) |
| `upsert_many` | writes nothing, records nothing (`:551-555`) | writes, records the call (`:521-535`) |
| `page_bound` / `search_rule` / `empty_tag_rule` | overrides, via the `declare_*` methods (`:559-582`) | trait defaults |
| `find_by_filters` matcher | `Filter::matches` — prefix, since/until, tags, search | local `matches_filter`: exact ids, kinds, authors only (`:462-484`) |
| `find_by_filters` order | insertion order, per-filter limit budget, dedupe | newest-first sort (`:572`), one global `max(limit)` truncation (`:574-576`) |
| `find_by_filters` extras | `unmatched` injection, `Vanished` markers, `fail_reads`, per-item gate | none; a read counter and an owned-permit gate |
| `count_by_filters` | real count, `fail_queries` | always `Ok(0)` (`:590-592`) |
| `find_stored` | `fail_find_stored` flag | plain lookup |
| `delete_by_pubkey_and_ids` | soft-deletes, skips kinds 5 and 62, counts | records, returns `ids.len()`, deletes nothing (`:644-657`) |
| `delete_by_addresses` | soft-deletes by `(kind,d)` and `not_after` | records only |
| `delete_by_pubkey_except_kinds` | soft-deletes and records | returns 0 |
| `delete_expired_and_retained` | `EventPurgeCounts::default()` | records `purge_calls`, answers a configured value |
| `events()` | insertion order (`:327`) | insertion order (`:363`) — **the one row that agrees** |
| extras | `live_events()`, `upserts`/`deletes`/`address_deletes`/`delete_except_kinds_calls` | `creates`, `create_many_calls`, `upsert_many_calls`, `reads`, `purge_calls`, `purge_answer` |

The same split exists for `InMemoryUserRepository`
(`crates/nostream-relay/src/testing.rs:986` vs `crates/nostream-services/src/testing.rs:945`),
`InMemoryDvmJobRepository` (`:1508` vs `:1324`) and
`InMemoryNip05Repository` (`:1198` vs `:1497`); all four pairs are untouched by this change.
In the table above, a relay-column line number is in `crates/nostream-relay/src/testing.rs`
and a services-column one in `crates/nostream-services/src/testing.rs`.

Merging them is a contract change, not a cleanup:
`crates/nostream-services/tests/wot_graph.rs:396` needs newest-first, and
relay's `handlers.rs` and `nip_vectors.rs` assert insertion-order pages with the per-filter
limit budget, so one fake has to keep both behaviours reachable. That is its own spec and its
own oracle, so it is cut as a follow-up issue carrying this table, and **#1210 stays open**
until it lands. The fix this ADR records is partial in those words: the shipping cost is gone,
the drift the issue opens with is not.

### D47 — CI asserts the shipping property on a default-feature release build

CI's release build is `cargo build --workspace --all-features --release`
(`.github/workflows/checks.yml`), and a `testing` feature compiled with `--all-features` puts
the doubles back into the rlibs: that build proves nothing about what ships. The new step
`Release build carries no test doubles`, immediately before the existing `Release build` step
(same job, same contexts for branch protection), therefore builds **default features** —

```
cargo build --locked --release -p nostream-relay -p nostream-services
```

— and then asserts three zeros: `nm -C` finds no `InMemoryEventRepository` symbol in
`libnostream_relay.rlib` or `libnostream_services.rlib`, and
`cargo tree -p nostreamd -e normal,build,features` names no `testing` feature edge. The edge
set is `normal,build,features` and never `-e features`: the latter includes
`[dev-dependencies]` (measured: four `tempfile` lines from `nostreamd`), which is exactly where
the feature is legitimately enabled. The tree assertion passes at the base commit too — no
`testing` feature exists there — so it is a regression guard for a dev-dependency feature
leaking into a normal edge, not a discriminator; the symbol count is the discriminator.

### D48 — One `Arc<Event>` built before the strategy, and the trait takes it

`handle` (`crates/nostream-relay/src/handlers/event.rs`) now builds `let event = Arc::new(event)`
once, after every validation and gate check and immediately before `Strategy.execute`. The
strategy trait's parameter became `event: &'a Arc<Event>`
(`crates/nostream-relay/src/strategies/mod.rs`), which is the smallest signature that hands an
arm the shared value without a clone: `&Event` cannot carry the `Arc`, and passing `Arc<Event>`
by value would clone the pointer per call and leave the handler's copy.

Every arm that writes a row builds it through `event_record(event, context)`, which keeps the
one `EventRecord::from_event` clone (`crates/nostream-storage/src/records.rs:34`);
`default.rs`'s inline record construction — which duplicated the expiry and remote-address
logic — was deleted, and `ephemeral.rs` writes no row and has none to build. ADR 0004's
"A strategy is a type, and its signature is `(event, context)`" section is amended in place.

Because arms now share an `Arc`, the trait's future keeps the same lifetime parameter: `&'a
Arc<Event>` is borrowed alongside `&'a HandlerContext`, and the two sites outside the accept
path that build an event of their own — the membership list and the two stored-read frames in
`handlers/subscribe.rs` — are untouched.

### D49 — The hub carries `Arc<PublishedEvent>`, and the body is lazy

`PublishedEvent` (in `crates/nostream-relay/src/relay.rs`, exported from `lib.rs`) holds the
shared `Arc<Event>` and a `std::sync::OnceLock<EncodedEventBody>`.
`PublishedEvent::body()` encodes on first use, and every receiver that gets the same `Arc`
reads that one body; `PublishedEvent::event()` returns the shared event for the read guard, the
NIP-56 mirror and subscription matching.

The body is **lazy** deliberately: most accepted events match no subscription, and an eager
encode would charge every one of them a serialization the relay does not pay today — a
regression the request did not ask for. `dispatch_live` therefore resolves the matching
subscription ids first, returns before touching the body when there are none, calls `body()`
once, and builds one `["EVENT",<id>,<body>]` frame per subscription in id order through
`FrameSink::send_event`, which reads the socket and the queue latch before framing — so a latched
socket pays one refused check per subscription and no frame. Encodings per publish are 0 with no
match and 1 with any number of matching subscriptions on any number of connections.

Every hub producer constructs one `PublishedEvent`: the strategies' one helper
`broadcast_event`, `nip43_membership`, and the two services producers
(`payments_service.rs`, `dvm_orchestrator.rs`, whose own `event.clone()` stays because the event
is read after the send). `context.broadcast.send` now appears in `broadcast_event` only.

**Stored reads keep `FrameSink::send` and `to_text`.** A stored read is not a fan-out: it is
one frame per row per subscription, decided by the read loop, and ADR 0008's guarantee that a
latched sink returns before `to_text()` depends on `send`'s order — the latch is checked before
the encode, and `send_frame` takes an already-built string. `send` now checks the socket and the
latch and then hands `message.to_text()` to the same admission accounting `send_frame` uses, so
a refused stored read still pays no encoding.

`event_frame` keeps writing the tuple straight into the frame buffer with one
`serde_json::to_writer`; the stored path never materialises a body `String`. The fan-out copies
the shared body into each frame because `Message::Text` takes one contiguous buffer — what the
body shares is the encode, not the buffer. A core unit test pins the two writers to the same
bytes:
`event_frame(&msg) == EncodedEventBody::encode(&msg.event).frame(&msg.subscription_id)` for an
event with escaping in `content` and non-empty `tags`.

### D50 — A counting encoder is the oracle

`nostream_core::messages` gains `EncodedEventBody` (one `serde_json` pass into a presized `String`,
`as_str()`, and `frame(&str) -> String`) and, behind
`#[cfg(any(test, feature = "testing"))]`, a process-wide counter incremented by the one
`encode` and read back by `encoded_event_bodies()`. The counter lives in core and moves in one
place — `EncodedEventBody::encode` — so it counts bodies encoded, whichever path asks for one:
not publishes dispatched and not allocations. `nostream_relay::testing` re-exports the accessor
(behind relay's feature, which forwards core's) for the integration tests.

The live encoder and `event_frame` use the same capacity estimate (#1516). The live body owns
the writer's buffer. The hub already shares it through `Arc<PublishedEvent>`, so converting the
JSON into a second `Arc<str>` would allocate and copy it again. If short tags leave more than
half of the buffer unused, the encoder asks the allocator to release that spare capacity.

Two tests hold it:

- `crates/nostream-relay/tests/fanout_encoding.rs`, one test function in a target of its own
  because the counter is process-wide — a shared binary's other publishing tests would move it.
  It asserts the deltas: 0 with no matching subscription (and no `EVENT` frame), 1 with 2
  frames on one socket holding two overlapping subscriptions, 1 with one frame on each of two
  sockets. A per-subscription or per-connection encode makes the second or third delta 2;
- a `#[cfg(test)]` test in `strategies/mod.rs` that reads every `.rs` file **directly** under
  `src/strategies/` (`std::fs::read_dir`, not `include_str!`) — `mod.rs` excluded by name,
  because it holds the helper and its one hub send, so a new arm file is covered the day it is
  added — and fails if any contains `broadcast.send`, `event.clone()`, `RelayMessage::Event`,
  `EncodedEventBody`, `send_frame` or `to_text`. The walk is not recursive: an arm placed in a
  subdirectory would escape the scan while the count assertion (at least fifteen files) still
  passed. It is the per-arm half of the request's "a test that fails if a strategy serializes its
  own frame".

**Allocation count is replaced, not dropped silently.** The request asks for it; the workspace
denies `unsafe_code` with exactly one audited carve-out
(`crates/nostream-storage/src/backend.rs`, `CLAUDE.md` §Validation), and a
`#[global_allocator]` would need a second. The encode count plus the static clone/broadcast
checks are weaker than an allocation count and stronger than nothing.

## Consequences

- A default-feature build of the two libraries carries no test-support code, and
  `cargo tree -p nostreamd -e normal,build,features` names no `testing` edge. A crate that
  names `nostream_relay::testing` without the feature now fails to compile, which is the
  surface shrink the issue asked for; every in-tree consumer enables it from its
  `[dev-dependencies]`.
- The 21 strategy `…broadcast…` tests, the live fan-out test, the wire-codec and wire-parity
  targets all pass with unchanged frame bytes; `two_overlapping_subscriptions_both_receive_a_live_event`
  still sees `notes` before `wide`.
- One accepted publish costs one `Arc` and one reference-count increment per receiver, one
  `EventRecord` clone, and — only when a subscription matches — one body encode per publish
  rather than one per subscription per connection.
- The doubles' drift is unchanged and visible: #1210 stays open, and the follow-up issue cut
  with D46's table is where the unification lands.
- `EventRecord.event` stays an owned `Event`, so the record's clone remains; making it
  `Arc<Event>` would touch both backends and every reader and is out of this change's scope.
- **Recorded, not changed — the public hub type barrier.** `HandlerContext` is public and its
  `broadcast` field is `broadcast::Sender<Arc<PublishedEvent>>`, so `PublishedEvent` entered the
  crate's public surface as a field type rather than as a constructor API; any change to the
  payload is now a semver-visible change to a struct field. A later job should hand publish
  through a method or a `Publish` handle instead. It is recorded rather than changed because the
  fan-out's shape is what this ADR decides.
- **Recorded — `PublishedEvent`'s placement.** The type lives in `relay.rs` beside `Relay` and
  is exported from `lib.rs`; `nostream-services` names it in three structs. That is deliberate
  for this change (the hub is the relay's), but a module of its own is the obvious next move
  when a second payload shape arrives.

**Amended by #1207**: D45's shared in-memory repository doubles moved to `nostream_storage::testing` and the settings fixtures to `nostream_config::testing`; `nostream_relay::testing` and `nostream_services::testing` remain the test facades. The `PublishedEvent` payload moved to `nostream_core::PublishedEvent`.
