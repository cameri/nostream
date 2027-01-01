# ADR 0005: Connection concurrency — read ownership, a bounded frame queue, liveness under a blocked write, and inbound dispatch order (jobs 010 and 012)

- **Status:** accepted (job 010 and job 012, Phase 2)
- **Deciders:** the rewrite team, on the evidence in job 010's recon and spec, and job 012's for §"Inbound dispatch order"
- **Date:** 2026-10-24

## Context

One task per socket owns the transport, and four of its concurrent relationships were wrong.
A re-`REQ` replaces the read registered for a subscription id and aborts the old
one, and the old read's own cleanup then removed the *replacement's* cancellation sender,
so a re-subscribed client could go silent without an `EOSE`. A `CLOSE` that landed while
the NIP-43 invite mint was in flight aborted nothing, because the read was registered only
after that mint returned, so the handler streamed a stored read the client had already
closed. And the outbound frame queue was an unbounded channel whose only consumer was the
same select loop that performs the socket write, so a client that stopped reading let the
queue grow without limit while the liveness probe could not run. And the handlers themselves
were spawned whole into that task's `JoinSet`, so two frames read in order could run in either
order (§"Inbound dispatch order").

Each fix had more than one plausible shape. This ADR records the shape chosen, the shape
rejected, and why — the code shows the first and cannot show the second.

## Read ownership — a connection-wide generation, not a token

The in-flight table records an owner with each entry: one mutex over a connection-wide
`next_generation: u64` and a map from subscription id to `(generation, watch::Sender)`.
`begin_read` hands back a handle carrying its id, its generation and the receiver;
`end_read` takes the handle by value and removes the entry only while the stored
generation still matches, so a replaced read's last act is a no-op and the replacement
keeps its sender. `abort_read`, `read_in_flight` and `close` keep their present
signatures and behaviour.

The generation is a counter and not a per-read token. Identity comparison is available —
`watch::Sender::same_channel` and `watch::Receiver::same_channel` — so an entry holding the
sender could end a read by comparing the returning read's handle against it. What rejects
that route is cost, not impossibility: `watch::channel(false)` allocates its shared state
once per read either way, and identity would add a *second* watch handle to every entry (the
sender, plus a receiver the entry never awaits), while the generation adds one `u64` beside
the one handle the table already holds. The generation is also the value a returning read can
still carry after its own handle has been replaced, and the value that names the owner in the
table; the rule is tested through behaviour
(`crates/nostream-relay/tests/connection.rs:208-231`), not by value. It
fits the locking the file already has: `impl Connection` contains no `.await`, so no lock is
ever held across a suspension point, and the counter is read and written inside the same
`insert` that replaces the previous sender. No second lock, no allocation outside the guard,
and no new state for a caller to keep.

The counter is connection-wide and never reset, rather than derived per id from the
previous entry. `abort_read` removes an entry for a read that is still winding down, so a
per-id "previous + 1" would restart at one and hand a fresh read the same number as the
aborted one — the defect again, one call later. Wrapping is unreachable (2^64 reads on one
socket) and is written with `wrapping_add` rather than a panic, because a panic there
would be a panic in the accept path.

The alternative shape — a guard owning the entry and releasing it on `Drop` — was
rejected as larger for the same property: it changes the call sites and the lifetime of
the cancel signal, and gives nothing the generation does not, since a read already has
exactly one point where it ends.

## The outbound frame queue — a byte bound and a disconnect, not a pause

`FrameSink` counts the bytes it has admitted and drops a frame that would exceed its
bound, unless the queue is empty, so one frame larger than the whole bound still reaches the
client instead of closing every client on a large event. A dropped frame sets an overflow
flag and the senders that set it each log one warning carrying the bound and the current
depth (one line per racing sender, not one per connection); once the flag is set every later
send is dropped without queueing. The draining side releases a frame's bytes when its write
completes. The default bound is 8 MiB, which is above any single outbound frame and a few
hundred times below the 405 MiB an unbounded queue reached when 200 000 frames were queued
with nothing draining.

The full-queue policy is **disconnect**: the connection loop closes the client with 1013 and
the fixed reason `slow consumer: outbound frame queue full` once its socket accepts bytes
again — a client whose socket never does is ended by `write_timeout` instead, with no close
frame — and then falls through to the existing cleanup.

What the client experiences at that point is a truncation, not a clean stop: the frames already
written to its socket still arrive, in order, and then the close; frames the sink had admitted
and this run never wrote are frames it will never read, and nothing in the stream marks where
the cut fell — no `EOSE`, no count, only the close frame. Draining is not the alternative for
the client this bound exists for — one that has stopped reading — because draining means writing
to a socket that is not taking bytes, which is the condition that produced the overflow; the
relay would be waiting on precisely the client it has already failed to serve. That is the trade
the policy makes: some frames one client will never read, in exchange for a relay that keeps
serving everyone else.

Three alternatives lost:

- **Pause the producer** (a bounded channel and a permit the sender waits for). It is a
  self-deadlock here: `FrameSink::send` is synchronous and `dispatch_live` — which sends to
  every matching subscription — is called from the very loop that drains the queue, so a
  permit wait on that path waits on the task that would release it. Working around it
  needs a second write path, which ADR 0004 forbids: one function turns a frame into
  outbound bytes. And it would not fix liveness on its own; the same write timeout below
  would still be needed, so it is more change for the same answer.
- **Silent break** (the shape the liveness path uses for a missed pong). The client cannot
  tell a slow link from a relay that forgot it, and a test cannot tell a policy from a
  crash. A close frame with a code and a reason is observable to both.
- **A reader task and a writer task per socket.** A larger restructuring of the connection
  loop and the drain for the same liveness bound the write timeout gives for a fraction of
  the diff; it also moves the send half of the socket out of the task that owns the
  connection's state, which every handler's sink would have to follow.

The bound and the timeout are `RelayConfig` fields and not settings. The capture has no
counterpart for either — it queues every frame without a limit
(`src/adapters/web-socket-adapter.ts:191-196`; its pipeline never pushes back,
`src/utils/stream.ts:11-18`) and its heartbeat is a process-wide interval — so a settings
key would be an operator-facing surface mirroring nothing. `RelayConfig` is where this branch
already keeps the knobs the capture fixes in code — with the tests setting the cadences they
need — and these two port-only policies, which every test so far runs at their defaults.

**Reversed for the two bounds, by #989.** The reason above does not hold for
`frame_memory_budget_bytes` and `max_connections_per_ip`: mirroring nothing in the capture is an
argument against porting a *captured* key, and these two are not captured knobs. They are the
port's own denial-of-service bounds, and a bound an operator cannot set in production is a policy
constant wearing a config field's name — the state #989 was filed against. Both are now settings
(`network.frameMemoryBudgetBytes` and `limits.connection.maxConnectionsPerIp`), interpreted in one
place — `from_settings` is the only answer the relay runs with, so the compiled default and the
document cannot disagree:
"pub fn from_settings(settings: &Settings) -> Self {"
(`crates/nostream-relay/src/relay.rs:144`), from leaves the document carries:
"pub frame_memory_budget_bytes: Option<u64>," (`crates/nostream-config/src/settings.rs:71`). The
write timeout and the per-socket queue bound stay
`RelayConfig`-only, as this section decided; ADR 0008 carries what a zero means for the two that
moved.

## Liveness under a blocked write — every write carries a timeout

The write happens inside the select arm, so while it is pending the same task cannot poll
the liveness tick, the next inbound frame, the live-event ring or the drain flag. A
blocked write therefore starves the probe that exists to notice a dead client; an
inbound-only probe cannot help, because a client that stops reading is exactly a client
whose socket accepts nothing.

Every write the connection task performs — a queued frame, the pong reply, the liveness
ping, each `CLOSED` frame and the close frame in the drain — is wrapped in
`tokio::time::timeout(config.write_timeout, ..)`, and a write that elapses ends the
connection. The decision is that a write unable to complete within `write_timeout` is
itself evidence that the client is not reading, so waiting for the liveness arm would only
delay the same outcome. The default is 30 s against the capture's 120 s liveness interval:
shorter, so the write path ends a stuck client before a missed pong could, and long enough
for a large frame on a slow link. Because no write the connection task performs can hold it
longer than that timeout — and the drain's own writes are further bounded by `drain_timeout`
from the serve loop — the tick can be delayed by at most 30 s, which is the interval's own
order of magnitude rather than the unbounded stall it was.

The overflow flag is read at the top of every loop iteration. No `await` sits between a
write returning and that check, so a flag a producer set while the loop was parked is acted
on as soon as the write completes.

## The invite emit stays unguarded

The read is registered before the invite mint's only `await`, and its cancellation is
checked before the stored read opens, so a `CLOSE` ends the subscription with no stored
event and no `EOSE`. Since §"Inbound dispatch order" below, that `CLOSE` cannot be handled
ahead of its own `REQ` either: a handler's prefix runs on the connection loop before the next
frame is read, which is what closed cameri/nostream#958. The invite `EVENT` is nonetheless
still emitted for that closed subscription. That is deliberate parity, not an oversight: the
capture emits the invite event unguarded
(`src/handlers/subscribe-message-handler.ts:111`) and attaches its abort signal only to the
stored read (`:230`), while it sets the abortable subscription id as the handler's first
statement (`:53`). The TypeScript tree wins where the two trees disagree absent a decision
record, so the fix must not reach for the emit; the exposure it leaves is one stray
`EVENT`, which is the capture's own.

## Inbound dispatch order — a prefix on the loop, not a serialized handler

An inbound frame's handler was spawned whole into the per-socket `JoinSet`, so two frames
read in order ran in whichever order the scheduler picked: a `CLOSE` could be handled ahead
of its own `REQ` and find nothing to abort, and a restricted `REQ` could be refused before
the `AUTH` that preceded it had been handled. Both were measured through a real socket —
30/30 runs at one worker for the `REQ`/`CLOSE` pair, 10/10 at two for `AUTH`/`REQ` — and
neither was visible to the suite, because `#[tokio::test]` defaults to the one runtime flavour
in which a spawned handler cannot overtake the task that spawned it.

The decision is the capture's own division of a message: its **ordering-sensitive prefix**
runs before the next frame is read, and its continuations stay concurrent.
`handlers::begin` runs each prefix on the connection loop and returns the continuation for
the `JoinSet`. The prefixes are `subscribe` (everything through `begin_read`, so the
subscription and its read exist before a following `CLOSE` is looked at), `unsubscribe` (the
whole handler) and `auth` (the whole handler, which has no `await`).

`AUTH` is the one prefix that is deliberately **stronger** than the capture rather than parity
with it. The capture's `AuthMessageHandler.handleMessage` awaits `isEventIdValid`
(`src/handlers/auth-message-handler.ts:30`) and `isEventSignatureValid` (`:35`) before it
records the session in `addAuthenticatedPubkey` (`:65`), and the listener awaits the whole
handler, so a `REQ` pipelined behind an `AUTH` can be judged against a session that has not
been recorded yet and be refused as needing authentication. Rust verifies and records on the
loop (`handlers::auth::handle` is synchronous), so the session exists by the time the next
frame is read. The difference is one-sided — a pipelined `REQ` the capture may refuse, this
relay serves — and it is what a client reads NIP-42 as promising, so it is taken rather than
reproduced. The cost is real and named: the read path waits for two signature checks it could
have overlapped, once per `AUTH` frame rather than per connection.

`EVENT` and `COUNT` keep their whole body as one spawned future: neither writes
per-connection state a later frame looks up, so nothing they do before their first `await` has
to be ordered. The one shared table they touch is relay-wide: the event limiter, keyed on the
event's author and window. Two pipelined `EVENT`s from one author therefore record their hits
in whichever order their tasks are polled, so which of the two is refused is not fixed by
arrival order — parity, because the socket fires
each `'message'` listener without awaiting it (`src/adapters/web-socket-adapter.ts:79`, `:198`)
and the handler is awaited inside that listener (`:229`), so its hits are unordered too.

Two shapes were rejected. **Serializing whole handlers** — an ordered queue drained in the
loop — would run a `REQ`'s invite mint to completion before a `CLOSE` already in the buffer
is looked at, which the capture permits and `tests/handlers.rs` asserts, and it would put
every database write in front of the socket's whole read path. **An ordering token per
connection** — a per-id "closed at sequence N" consulted by `begin_read` — needs the second
structure in `InFlightReads` this record argues against in §"Read ownership", must be bounded
or evicted, needs a rule for what an "older" `REQ` means under a re-`REQ`, and orders
`AUTH` before a restricted `REQ` only with a second, unrelated rule.

What this does not decide: it is a guarantee about prefixes, not about handler execution.
Continuations interleave as before, so a `CLOSE` during a gated invite mint still aborts the
read and the invite `EVENT` is still emitted. The cost accepted is that the prefixes run on the
loop task: `REQ`'s `normalise_subscription` and `can_subscribe`, bounded by
`transport::max_payload_size` and, where configured, `max_filters` / `max_filter_values`, and
`AUTH`'s whole `nip42::authenticate`. Measured for this branch on the 4-vCPU development box:
`AUTH` 34.3 µs per message (a 32.2–32.5 µs signature verify plus a 1.28 µs id hash), `REQ`
0.72–0.76 µs (0.11 µs normalisation plus 0.61–0.65 µs of subscription-table work, measured
separately), `CLOSE` 0.053 µs. The capture does the same work on its socket's thread, but it
pays in awaited chunks that let other sockets interleave, where a prefix does not yield at all;
what the port buys is blast radius — one socket's read path rather than 1.57–1.85 ms/op of the
capture's only thread. The cost inside that radius is real: the loop is occupied for those
34 µs, and a client that pipelines `AUTH` is capped at roughly 29 000 per second.

## Not decided here — the port's `CLOSE` semantics

Whether a plain `CLOSE` aborts a stored read was out of scope for this record; it is decided
in `0007-close-aborts-read.md`.

## Amended by #1671 — NIP-77 session publication and snapshot freshness

The capture's NIP-77 handlers run in its single event loop, authorize in `getRejection` at
`NEG-OPEN` (`src/handlers/neg-open-message-handler.ts`), and recheck restricted-read authority
on every `NEG-MSG` before reconciling (`src/handlers/neg-msg-message-handler.ts:36-42`). The
Rust session table runs over spawned tasks on a multi-threaded runtime, so the deliberate
parity deviations are recorded here for Gate 2:

- **Live authorization at publication.** In addition to the capture's checks, Rust rechecks
  NIP-42 restricted-read authority after `NEG-OPEN`'s async PostgreSQL read and evaluates the
  authorization callback under the session-state lock immediately before queuing either the
  `NEG-OPEN` or `NEG-MSG` reply. Without those publication-time checks an AUTH that expires
  while a worker builds/reconciles, or between the capture's check and enqueue, could leak
  event ids. This is stricter than the capture and does not change the wire frames.
- **Pending reservation cancellation and expiry.** `NegentropySessions::touch` deletes a pending
  reservation when `NEG-MSG` arrives before its `NEG-OPEN` read finishes, unlike
  `src/utils/negentropy-sessions.ts::touch`, so the stale read cannot activate a cancelled
  session and send a late reply. A live `NegentropySession` also carries each item's
  `expires_at` and rebuilds its sealed set before a round when an item expired; the capture
  seals `(created_at, id)` once and never rechecks NIP-40, which would let later rounds disclose
  an event whose deadline passed.
- **Ownership and reply ordering.** All token checks and the synchronous `FrameSink::send` run
  under the session-state lock, since the multi-threaded runtime has no capture event loop to
  serialize them. The sink's refusal result is reported as `PublishOutcome::Refused` instead of
  `Published`, but handlers do not send a different frame for that case.
- **Drain stops session producers first (#1691).** At the start of `drain_connection`, before
  any direct socket write, `NegentropySessions::begin_drain` snapshots the live session ids in
  open order and removes every entry under the state lock, aborting idle timers and cancelling
  pending openings/rounds. A timeout, late `NEG-OPEN` activation or `NEG-MSG` reply therefore
  cannot queue into the sink the draining loop has stopped reading; the captured ids receive
  their terminal `NEG-ERR` frames directly in order before the 1001 close.

Snapshot staleness after a later deletion or moderation action is addressed by #1690 below;
this amendment covers the concurrency, pending-reservation and NIP-40 expiry differences above.

## Amended by #1689 — NIP-77 reconciliation read budget

The capture caps NIP-77 reads per socket (`nip77.maxSessionsPerConnection`) and rows per
session (`maxEventsPerSession`), but every socket's opening read still runs on the PostgreSQL
reader pool shared with `REQ` and `COUNT`. It also starts its idle timer only after activation,
so a pending read or a saturated reader pool can hold relay work independently of live
sessions.

The port adds a process-wide `ReconciliationBudget` to `Relay` and carries it on every
`HandlerContext`. The relay's `RelayConfig` carries the port-only bounds — `2` concurrent
reconciliation reads by default, leaving one of PostgreSQL's default three primary connections
for writes, and a `30_000 ms` deadline covering both the permit wait and the database read —
and `nostreamd` reads optional `NIP77_MAX_CONCURRENT_READS` and
`NIP77_MAX_READ_DURATION_MS` environment overrides at its composition boundary. They are not
keys in the shared settings document: a rollback to a binary whose schema predates them would
otherwise reject the saved settings and substitute defaults, and the TypeScript settings writer
does not validate them (#1689 review). Because #1690 routes NIP-77 reads to PostgreSQL's
primary pool, `Relay::new` also caps the effective read budget at one below the primary pool's
configured connection count, leaving one connection for event and moderation writes; an
override above that headroom is clamped with a warning, and a single-connection primary pool
admits no concurrent reconciliation reads: NIP-11 then omits NIP-77, and `NEG-OPEN` is refused
immediately instead of waiting for the read deadline. A waiting request answers
`blocked: too many reconciliation reads in progress`; a request whose database work passes the
deadline answers `error: reconciliation read timed out`. The opening read holds its permit until
the backend's connection cleanup settles: PostgreSQL acquires a pooled connection explicitly,
applies the row cap in SQL, returns the connection to the pool on completion, and closes it on
cancellation before the permit is released. LMDB snapshot revalidation runs its candidate scan
on the blocking pool and returns a settled future that awaits that task, so cancelling or
timing out the round still holds the permit until the blocking transaction finishes (#1721). A
closed, replaced, drained, timed-out or socket-aborted read cancels its repository stream and
hands the permit to a cleanup task that awaits that settlement without delaying the client's
timeout frame. These are port-only protections and failure strings: the capture has no
aggregate read budget, no opening-read deadline and no pending-reservation cancellation.

## Amended by #1690 — NIP-77 snapshot visibility revalidation

The capture's `NEG-MSG` handler uses the sealed snapshot opened at `NEG-OPEN` without
rechecking soft deletion or NIP-56 moderation. Rust now performs a bounded, budgeted
**candidate-membership check** for the sealed snapshot's IDs before every `NEG-MSG`: the storage
layer applies the same filter, liveness and moderation predicates to those candidate IDs only
(PostgreSQL binds the ID list in SQL; LMDB checks each candidate through its matcher). It does
not reload the whole filter set, so new matching events arriving after opening — even with
timestamps older than the snapshot — cannot displace or drop a still-visible snapshot ID. Both
the NIP-77 opening read and the visibility check use PostgreSQL's primary/master pool on this
port, never a configured read replica, because deletion and actionable-moderation commits land
on the primary and replica lag must not preserve a stale ID in a reply. The session keeps the
visible candidates and rebuilds its sealed set when deletion, moderation or expiry removed any
item. This adds a second port-only deviation for Gate 2: the check is asynchronous, so
`neg_msg` admits at most one in-flight round per session (an overlapping `NEG-MSG` is rejected
with `blocked: a reconciliation round is already in progress` and closes the session), touches
the session, restarts its idle timer and performs its synchronous authorization check in the
connection-loop prefix, then runs the visibility refresh and reconciliation as a continuation.
The candidate IDs are copied from the session only after that round acquires a read permit, so
waiting rounds do not each retain a duplicate candidate vector while the shared budget is
saturated. The round slot is released under the session-state lock before a successful reply is
queued (and the old guard disarmed), or by the guard when the continuation exits or is
cancelled, so a client that sends its next `NEG-MSG` as soon as it reads the reply cannot race
the previous continuation's cleanup into a false overlap rejection. Session removal, close,
replacement, timeout and drain cancel the read through the session's cancellation channel. If the refresh cannot complete (budget saturation, read timeout, storage
error), the session fails closed with a terminal `NEG-ERR` instead of using the stale snapshot;
new events added after opening do not join the existing snapshot.
