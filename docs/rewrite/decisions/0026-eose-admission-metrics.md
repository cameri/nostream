# ADR 0026: The EOSE duration sample counts an admitted frame, not a sent one

- **Status:** accepted (job 059, issues #1283, #1093, #1382)
- **Deciders:** the rewrite team, on this job's spec
- **Date:** 2026-12-07

## Context

ADR 0021, decision 4 recorded the EOSE histogram's sample site as "recorded immediately before
the EOSE frame is queued" (`0021-prometheus-metrics.md:137-139`), and decision 3 set its HELP line
to "Time from REQ received to EOSE sent" (`0021-prometheus-metrics.md:93-99`). Both describe a
population the code no longer matches once #1283 is fixed: the sample ran before
`FrameSink::send` decided admission, so a refused EOSE — one that never reached the connection's
queue — still counted as sent, while the HELP line claimed the histogram counted sent frames.

`FrameSink::send` returned nothing today, so none of its six drop arms — closed socket, the
latched and re-checked `QueueFull` arms, the queue-bound refusal, the budget refusal and the
receiver-gone arm — was observable at the sample site. The fix is to make admission reportable and
sample only the frames that were admitted.

## Decisions

### D1 — `send` reports admission with a plain `bool`

`FrameSink::send`'s signature becomes `pub fn send(&self, message: &RelayMessage) -> bool`,
returning `true` exactly when the frame reached the connection's queue and `false` on every drop
arm: the closed-socket arm, both `QueueFull` arms (latched and the CAS-loop re-check), the
queue-bound refusal, the budget refusal, and the receiver-gone arm, whose return becomes
`sender.send(text).is_ok()`. The return is deliberately **not** `#[must_use]`: the ten
production callers (`handlers/mod.rs`, `handlers/count.rs`, `connection.rs`, `subscribe.rs`,
`relay.rs`) and the `sink.rs` test calls compile unchanged, and only the one caller that needs
the signal — the EOSE sample site — reads it.

**Cost:** a `bool` a caller can ignore, which is the point — the return is a query, not an
obligation, and forcing a `#[must_use]` onto the hot fan-out path (`relay.rs`) would buy a lint
noise where no decision hangs on the answer.

### D2 — the sample moves behind the `true` report

`subscribe.rs` samples only when the EOSE `send` returned `true`: the histogram counts an admitted
EOSE, and a read that ends through a cancellation or the loop's own refusal check still sends no
EOSE and records none — that path is unchanged. The comment at the sample site is rewritten to
state the true rule rather than the pre-fix one.

**Cost:** the sample now includes `send`'s own work. On a frozen clock it is `0` (pinned by
`an_eose_records_one_sample_and_an_abort_records_none`); on the system clock it is microseconds
and still lands in the `0.01` bucket, so no boundary moves.

### D3 — the HELP line names the counted population

`EOSE_DURATION_SECONDS_HELP` becomes "Time from REQ received to EOSE admitted", and both pinning
fixtures re-pin in the same commit: the `ZERO_STATE` block in `nostream-relay/src/metrics.rs` and
the `ZERO_STATE` block in `nostream-admin/tests/prometheus_metrics.rs`. The series name
`nostream_eose_duration_seconds` does not change: renaming a published series is operator churn
nobody asked for.

**Cost:** a scrape dashboard that read the old HELP text sees the new one after this ships; the
series, the buckets and the labels are untouched, so no query breaks.

### D4 — admission is not delivery

A frame admitted and then lost to a write timeout is still counted, and that residual is accepted
rather than threaded through the drain: the histogram measures queue admission, which is the one
decision the sample site can see, and delivery is a transport property the drain would have to
report back out of band. The label's wording ("admitted") is the honesty boundary.

**Cost:** a socket that accepts the frame and then dies before writing it leaves one sample that
overstates delivery. This is the residual ADR 0021's "immediately before the EOSE frame is
queued" always had, now named rather than implied.

## Consequences

ADR 0021, decision 3 (the HELP string) and decision 4 (the sample-site sentence) are superseded by
this record; ADR 0021 itself is left as written, with this record naming the supersession, per the
house pattern (0007 amends 0005, 0016 amends 0014, and the amendment list 0022 collects). The refused-EOSE case
is pinned by `a_refused_eose_records_no_sample` (`nostream-relay/src/handlers/subscribe.rs`), the
admission-report contract by `send_reports_whether_the_frame_was_admitted`
(`nostream-relay/src/sink.rs`), and the HELP fixtures by the two `ZERO_STATE` blocks.
