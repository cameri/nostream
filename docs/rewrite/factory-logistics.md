# Factory logistics: where the work runs, how a change travels, and what is parked

This page owns the arrangement the factory runs under: which host does which piece, how work
travels between the hosts, and the worktree and target layout a job uses. The costs and the
thresholds that fire are [`kpis.md`](kpis.md)'s; the fuzz runbook and its commands are
[`fuzz.md`](fuzz.md)'s; running the built binary is [`deploying.md`](deploying.md)'s. Nothing
here restates a figure those pages own.

The 2026-10-20 measurements, the mesh absence recorded on 2026-12-09, the board state and the
docker policy are recorded facts from other sessions that this repository cannot recompute —
the position [`kpis.md`](kpis.md) §9 takes about the factory numbers. A citation proves a line
resolves; it does not prove that a reader can reproduce the measurement.

## Where the work runs

Two hosts, and one of them is reserved rather than used.

**chappie, this host.** Factory orchestration, every review round, the LMDB benchmark rig and
CI-first validation. The benchmark artifact is committed as
`docs/rewrite/benchmarks/lmdb-50k-seed7.json`, and the command that produced it is
`docs/rewrite/kpis.md:151`; the numbers are that page's, not this one's.

**The differential harness is a cutover gate, not a facility.** `docs/rewrite/plan.md:25-26`
states the 48-hour side-by-side run, both relays on the production corpus snapshot, as cutover
gate 2. The parity code in the tree is unit and integration level — for example
`crates/nostream-config/tests/defaults_parity.rs:1` — and no driver starts two relays today.

**The build path today is a BuildKit stage.** This sandbox has no Rust toolchain:
`docs/rewrite/reviews/2026-11-30-relay-storage.md:210` records that there is no Rust toolchain
on this sandbox's PATH and that `scripts/rust.sh` cannot reach a daemon. The working helpers
are `fb-stage` and `fb-build`: `fb-stage` copies a worktree in as a build context, and
`fb-build` compiles it as a BuildKit stage with crate and toolchain cache mounts and no host
bind. `fb-run` is the bind-mount variant, and the deployed policy refuses it. That policy —
labelled containers only, the BuildKit container driver, no `--load`, host binds refused —
lives outside this repository; as recorded 2026-12-06 it is described here and carries no path.
The builder image has no `node`, so `nostream-admin`'s `console_parity` test
(`crates/nostream-admin/tests/console_parity.rs:542` spawns it) cannot run there; that crate's
coverage is measured only on the CI runner.

**Her host** — `tauceti` in the log until the 2026-10-20 rename, `Ada` after it — is reserved
for release-grade builds and the 24-hour fuzz campaign. Neither runs today; both wait on the
gate in the end-to-end proof section below.

## The access path

**Git only.** A job pushes its branch; the other side fetches, runs, commits results to a
branch, pushes, and the first side merges. There is no shared path, no open port and nothing
out of band.

The decision came from a measurement on 2026-10-20T02:42Z, attributed to her: a probe file
written on chappie did not exist on her side, and neither did the directory meant to hold it.
The two hosts mount different host directories at the same path — her `/workspace` is a
virtiofs mount of a macOS directory — so no worktree is shared, whatever the path spells. The
rule that follows is the access path above; the probe is her report, and this repository cannot
re-run it.

The consequence is that a "shared worktree" is **two checkouts of one branch**, one on each
side, each with its own target key. Divergence is resolved by git — one side commits and
pushes, the other fetches and merges — never by copying files across.

## Her runbook section, verbatim (recorded 2026-10-20T02:40Z)

The blockquote below is her runbook section, taken from
[#871](https://github.com/cameri/nostream/issues/871) at 2026-10-20T02:40Z, in her words and
unedited.

> **What may run here.** Build, test and soak of the nostream rewrite, from a worktree: `cargo build --release`, `cargo test`, `cargo fuzz run <target>`, and the soak binary. All of it under the scratch layout below.
>
> **What may not run here.** Docker and compose: this host's authz policy denies `docker exec` and `docker run`, and the daemon you would be talking to also runs the live stack (35 containers, including the gateway and NATS). A compose project started here can disturb names and networks that carry production traffic. Also off-limits: writes outside the scratch tree; binding a port reachable from outside; `~/.flock`, `~/.omp-agent`, `~/.claude`, `~/.ssh`; anything under `/workspace/containers` or the live-stack checkouts except through git; any deploy, migration or restart command.
>
> **Resource caps.** Four vCPU total, shared. Builds: `taskset -c 0-2` (three cores), `nice -n 10`, and `cargo -j 3`. The soak: `taskset -c 3`, `nice -n 19`, `ionice -c3`. Memory: there is no cgroup cap available on this container — `/sys/fs/cgroup` is read-only and the init is herdr, not systemd, so `systemd-run --scope` will fail. The cap must therefore be a watchdog: stop the job if RSS passes 6 GB, and treat 6 GB as the ceiling in the worktree design too. Only 4 GB of swap exists, so a job that grows past RAM thrashes the box and stalls the session.
>
> **Disk.** Budget 120 GB. 350 GB is free. `target/` is the consumer: one target directory per phase, pruned when the phase ends, and no more than two phases' targets on disk at once. Say so if a phase needs more.
>
> **Scratch layout.** Use `/workspace/nostream-worktrees/phase-N/`, not `~/nostream-worktrees/phase-N/`. `/home/agent` is private to this container. `/workspace` is the host's bind mount, so it is the only path that can genuinely be shared. Targets at `/workspace/nostream-target/phase-N/`, logs at `/workspace/.scratch/nostream/phase-N/`.

## Recorded 2026-10-20: her host, as the issue describes it

The issue's own notes about her host, carried as a dated record. None of it has been
re-measured since 2026-10-20, and nothing here says that a Rust change has been built there
since that date.

**Cold build, 2026-10-20T02:43Z.** `taskset -c 0-2 nice -n 10 cargo build --release -j 3` at
`rewrite/main` `6ef609a`, empty target directory, exit 0:

| measure | value |
|---|---|
| wall time | 116.2 s (`cargo`: `Finished release in 1m 55s`) |
| peak RSS, whole process tree summed | 1,329.9 MiB |
| peak single process | 482.3 MiB (one `rustc`) |
| peak concurrent processes | 10 |
| disk delta under the phase-0 target directory | 668,312,712 bytes apparent / 647 MiB on disk |
| load while the box served the session and two routines | 3.08 on 4 vCPU |

**Fuzzing, 2026-10-20.** The issue records that fuzzing was not ready to run, on the ground
that the repository had no `fuzz/` directory and no `fuzz_target` references. That half is
stale: `fuzz/` is committed and documented as its own crate (`docs/rewrite/fuzz.md:3`). What
remains a 2026-10-20 measurement is the toolchain side — the session was uid 1001, `sudo`
refused before prompting, and `apt` could neither refresh its lists nor find a `clang`
package — and none of that has been re-checked.

**Prerequisites, 2026-10-20.** No Rust on that host: no `cargo`, `rustc` or `rustup`; `cc`,
`gcc`, `ld`, `make` and `pkg-config` present; `clang` and `cmake` absent. Fuzzing needs nightly
and clang, and `rustup-init` was fetchable from it.

**Install location, 2026-10-20.** Install into `/workspace`, not the container home, because
the home is on the container layer and a recreate takes the toolchain with it. The toolchain
and its cache directory live under `/workspace` for the same reason.

**Which jobs she takes, 2026-10-20.** The release build and the 24-hour fuzz run. The 72-hour
soak only at lowest priority, and it stays on chappie's side, because a deploy, a factory build
or a console change preempts its cores for minutes at a time.

**What the 2026-10-20 record does not carry.** None of the measurements above has been
re-measured since that date. The issue also records a container id for her host; it is
deliberately not repeated here. Nothing in this repository can tie it to a live container, it
is a non-commit hex token, and a hex run of that shape fails the commit check that this page's
own tools apply to every line, quotations included.

## The worktree protocol

**One worktree per job.** Each factory job gets a worktree of its own, on a branch of its own,
cut from `rewrite/main`: the factory config's integration base is `rewrite/main`
(`.factory/config.json:2`). This supersedes the issue's worktree box of 2026-10-20, which said
one worktree per phase and jobs branching from the phase worktree. Neither is the arrangement
now.

**Per-checkout target keying is intact.** `scripts/rust.sh:60-67` carries the rationale: every
checkout is mounted at the same container path, so one shared target directory would let a
revert in one tree surface as a failed test in another (#906). `scripts/rust.sh:75-76` derives
the key from the checkout's basename and a `cksum` of its full path; `scripts/rust.sh:72`
refuses a relative override with exit 64; `scripts/rust.sh:78` appends the key to the cache
root (`scripts/rust.sh:40`). The full form is `<cache root>/target-<basename>-<cksum>`. The key
is the checkout's path, not its branch name, so two checkouts of one branch get two targets.

**Which build path is live.** `scripts/rust.sh` is still in the tree, unchanged since
`6ef609a4`, and its cargo runs in a container created with host binds
(`scripts/rust.sh:118-128`). Recorded 2026-12-06, every host bind is refused and the sandbox
has no toolchain, so the live compile path is `fb-build`, the BuildKit stage described above.
This page does not claim `scripts/rust.sh` works today: it was not re-run for this page, and
every statement about a given invocation is a record, not a fresh run.

**Where targets live.** Today they live in the build container's cache mounts, keyed per job so
that two jobs never share one and the tree carries no `target/` directory. The fuzz crate is
the exception it documents: its binaries land under
`fuzz/target/x86_64-unknown-linux-gnu/release/` (`docs/rewrite/fuzz.md:102-104`). Her dated
layout stays in the quotation and in the record above.

**How artifacts return.** As committed files under `docs/rewrite/` — `docs/rewrite/benchmarks/`
and `docs/rewrite/reviews/` are the two committed instances — or attached to the phase issue.
Never out of band.

## Cost telemetry

The factory plugin's helper script `factory-spans.ts` — the file lives outside this repository,
so it is named here and never cited as a path — runs per job and writes that job's
`runs.jsonl`. The manager reads the `t: "spans"` lines, sums `spans.sessions[].cost` by agent,
and fills the Actual Cost USD field on the Project 4 item. The record and its sample are
`docs/rewrite/kpis.md:84-86`; what fires is `docs/rewrite/kpis.md:107-114`; the rows naming the
artifact and command behind each reading are `docs/rewrite/kpis.md:151` and
`docs/rewrite/kpis.md:153`; provenance is `docs/rewrite/kpis.md:170-176`. Those records live in
the operator's workspace, so a reader here cannot recompute them.

This page carries none of the figures. The cost numbers, their thresholds and their sample
sizes belong to [`kpis.md`](kpis.md) and are linked there rather than copied.

## Model budget

No per-issue cap and no fleet weekly cap is recorded in this repository, so this page states
none, and the private draft of the policy is not restated. The practice the factory follows is
that heavy review rounds run outside the weekday window in which the most expensive model
routes are blocked. The schedule file that carries those hours lives outside this repository,
so the practice is named here and the hours are not.

## The end-to-end proof (written, not run)

**What it is.** #871's last acceptance item: a trivial factory job — spec, build, review,
approve — lands a Rust change built on her host, reviewed on chappie, with spans recorded and
the board item's Actual Cost filled. It is written down here; it has not been run.

**What blocks it, measured.** At 2026-12-09T14:01Z the mesh listed no `Ada` and no `tauceti`
peer, one minute before the job that wrote this page was cut. The reproducible check for a
later job is one `flock_discover`. Her host's last recorded contact is 2026-10-20T02:40–02:44Z,
the timestamps [#871](https://github.com/cameri/nostream/issues/871) carries. And the
operator's gate stands: touching that host waits on the operator's word that the runbook is
agreed with her, and no such word is on the record. A peer answering is not the gate; the gate
is the runbook and the operator's word, in that order.

**What a later job does.** Re-poll the mesh; record the operator's agreement in the job folder;
build on her host under her caps — `taskset -c 0-2 nice -n 10 cargo build --locked -j 3` into
her target layout, with the 6 GB RSS watchdog — push the branch through the git relay, fetch
and review it on chappie, and record the spans and the board's Actual Cost USD.

**What settles it.** Her `cargo --version`, the target path, wall time and peak RSS against the
watchdog, the reviewed sha, the job's `runs.jsonl` `t: "spans"` line, and the Project 4 item
URL.

**The unknown it tests.** Whether a build on her host appears in *our* spans at all. If a
remote build produces no build session in the job's `runs.jsonl`, "with spans recorded" fails
even when the build succeeds — which is why the mechanism is described as unproven.

**What this must not claim.** That the proof ran; that a Rust change has been built on her host
since 2026-10-20; that `scripts/rust.sh` is the working build path; any per-issue or weekly
cap; a weekly roll-up that exists ([#860](https://github.com/cameri/nostream/issues/860)'s last
cost comment is 2026-10-24); that the fuzz campaign ran, which is parked on the same gate
(`docs/rewrite/fuzz.md:198-203`).

## Checking this file

Both checks run from the repository root. The first resolves every citation and exits 0; the
second must print nothing.

```
python3 scripts/citation-meaning.py docs/rewrite/factory-logistics.md   # exits 0
grep -nE '\$[0-9]' docs/rewrite/factory-logistics.md                    # no output
```

The resolver proves that a cited line exists; it does not read it. Read each `cites:`/`says:`
pair once against the sentence that cites it — that comparison is the one no script makes.
