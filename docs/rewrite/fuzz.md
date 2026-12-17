# Fuzzing the six untrusted-input parsers

`fuzz/` is a cargo-fuzz crate of its own that builds one libFuzzer target per parser it covers.
It is a development tool: nothing in the daemon, the services or the test suite builds it, and
no campaign runs in CI. Both peer-reachable parsers added after the first four are covered now:
`nip44::validate_payload` (from `strategies/gift_wrap.rs:82`), as the `gift_wrap` target, and
`expiration::get_event_expiration` (from `strategies/mod.rs:174`, and through
`handlers/event.rs:67`), as the `expiration` target.

| target | parser | entry point |
|---|---|---|
| `client_frame` | NIP-01 client frame | `nostream_core::messages::decode` (`crates/nostream-core/src/messages.rs:383`) |
| `filter` | REQ/COUNT filter | `nostream_core::filter::validate_filter` (`crates/nostream-core/src/filter.rs:251`) |
| `settings` | settings loader | `nostream_config::load` (`crates/nostream-config/src/load.rs:390`) |
| `nip11` | NIP-11 identity and document | `nostream_relay::nip11::parse_relay_pubkey` and `nostream_relay::nip11::document` (`crates/nostream-relay/src/nip11.rs:198`, `:106`) |
| `gift_wrap` | kind-1059 gift-wrap content | `nostream_core::nip44::validate_payload` (`crates/nostream-core/src/nip44.rs:185`) |
| `expiration` | NIP-40 expiration tag | `nostream_core::expiration::get_event_expiration` (`crates/nostream-core/src/expiration.rs:23`) |

The six are fed what their production callers hand them: `client_frame` a whole websocket text
frame, `filter` one JSON filter document — a single REQ element, not a frame, so a whole frame
is refused by the non-object arm — `settings` the bytes of an operator's settings file, `nip11`
the string an operator writes into `info.pubkey`/`info.self` plus, from the same bytes, a
settings document for the `document` panic harness, `gift_wrap` the `content` string of a
kind-1059 event, and `expiration` the event's tags as a JSON array of string arrays (bytes that
are not one become a single `["expiration", <bytes>]` tag). Nothing here is a copy of a parser:
each target path-depends on the workspace crate that owns it (`fuzz/Cargo.toml`), so a change
under `crates/` is what a campaign exercises.

## Environment

Every `cargo fuzz` command on this host runs with the rustup proxies first on `PATH`, the
rustup home that holds the nightly, and no `CARGO_TARGET_DIR`:

```
export PATH=/home/node/.cargo/bin:$PATH
export RUSTUP_HOME=/home/node/.cargo/rustup
unset CARGO_TARGET_DIR
```

- `/home/node/.cargo/bin` holds the `cargo`/`rustc` proxies: they are what read the
  `rust-toolchain.toml` of the directory a command starts in. Putting the pinned stable
  toolchain's own `bin` directory first instead makes `cargo fuzz build` fail with "the option
  `Z` is only accepted on the nightly compiler".
- `RUSTUP_HOME` must be exported. Unset, rustup resolves the profile home, which holds only the
  repository pin, and reports that `nightly-2026-08-21` is not installed.
- `CARGO_TARGET_DIR` must be unset. With it set, the target executables land under
  `$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/` instead of `fuzz/target`, and the paths
  below are wrong.

`cargo install` puts `cargo-fuzz` in `$CARGO_HOME/bin` (`~/.cargo/bin` by default), which has to
be on `PATH` as well.

## Install the tool

Once per machine:

```
cargo install cargo-fuzz --version 0.13.2 --locked
```

The tool is cargo-fuzz 0.13.2, the version these runs were taken with; `cargo fuzz --version`
prints it. Recon could not install it and the red team's probes ran a throwaway copy, so the
campaigns recorded in #1286's `build.md` are the tool's first real use in this repository.

## Why every command runs from `fuzz/`, and never names a version

`cd fuzz` first, always. rustup resolves a toolchain pin from the working directory, so
`fuzz/rust-toolchain.toml` is what selects the nightly, and a command started at the repository
root never sees it.

The crate carries its own pin because cargo-fuzz always emits `-Zsanitizer=address`, and the
repository pin (`rust-toolchain.toml` → `1.99.1`) is a stable rustc that rejects `-Z` and has
no `-Csanitizer` at all. The channel is `nightly-2026-08-21`; it is named here once, in
`fuzz/rust-toolchain.toml`. No command passes a toolchain name or `+toolchain` — the
repository's rule is that the pin file is the one place a toolchain moves.

## Seeds

`fuzz/seeds/<target>/` holds the hand-written inputs each target starts from, and each is a
case the crate's own tests already use (the target's doc comment names the invariant). The
generated corpus is not committed: `fuzz/corpus/` is ignored, and the runbook's commands copy
the seeds into it, one directory per target:

```
cd fuzz
for t in client_frame filter settings nip11 gift_wrap expiration; do
  mkdir -p corpus/$t
  cp -n seeds/$t/* corpus/$t/
done
```

`fuzz/Cargo.toml`, `fuzz/Cargo.lock`, `fuzz/rust-toolchain.toml` and `fuzz/seeds/**` are
committed; `fuzz/target/`, `fuzz/corpus/` and `fuzz/artifacts/` are ignored.

## Build

From `fuzz/`, with the environment above:

```
cargo fuzz build client_frame
cargo fuzz build filter
cargo fuzz build settings
cargo fuzz build nip11
cargo fuzz build gift_wrap
cargo fuzz build expiration
```

`cargo fuzz list` prints exactly those six names. The binaries land under
`fuzz/target/x86_64-unknown-linux-gnu/release/`. A cold build compiles the whole dependency
graph — 2 m 01 s for `client_frame` on this host — and each later target links in seconds.

### The lock

`fuzz/Cargo.lock` is a second resolution of the same crates: 243 packages against the
workspace's 355, measured at `5befa039` on 2026-12-09, with newer patches on roughly sixty
shared crates. Refresh it in the same change that moves the root `Cargo.lock`, so a campaign's
finding speaks about the graph the relay ships rather than the one this crate happens to
resolve. Re-measure both counts after any lock change: versions move, and the counts may not.

## Dependencies and advisories

The crate's one external dependency that the root workspace does not also carry is
`libfuzzer-sys`, pinned exactly — `=0.4.13` at `fuzz/Cargo.toml:15`. The `=` is deliberate: a
bump is a new operator decision, not a routine refresh, and Dependabot will not propose a
version through an exact requirement.

cargo-deny grades it **NCSA**: OSI-approved and permissive, but not one of the 13 expressions
the root graph already carries. The operator accepted the crate on 2026-12-09 (#1290) on these
grounds:

- it is the standard `cargo-fuzz` harness adapter, not application code;
- it is build-time only: its build script compiles and links libFuzzer, and no target calls into
  it at runtime in a shipped binary;
- nothing ships from `fuzz/`: the package is `publish = false` (`fuzz/Cargo.toml:4`), it is its
  own workspace (`:12`), and every target is `test = false` (`:22-48`).

Socket's score of 47 for the crate is a provider rating, not a diagnosis; the grounds above are
the review.

The acceptance is enforced by a scoped exception in `deny.toml`, not by a global allow:
`{ allow = ["NCSA"], crate = "libfuzzer-sys" }` under `[[licenses.exceptions]]`. A global entry
would let NCSA enter through any future crate; the exception names the one crate that holds it.
The reason string in `deny.toml` and this paragraph must say the same thing — two different
reasons read as two policies.

`fuzz/Cargo.lock` is audited by a **second** invocation, because `[workspace]` at
`fuzz/Cargo.toml:12` makes this a separate workspace the root run never sees:

```
cargo deny --locked --config deny.toml --manifest-path fuzz/Cargo.toml check all
```

That second invocation is #1290's second ask: without it, the only crate whose licence needed
an operator decision is also the one crate no audit reads.

### The smoke run recorded for this change

cargo-fuzz is not installed in the containers/factory-builder image, and installing it is out
of scope for the change that added the `gift_wrap` and `expiration` targets, so no `cargo fuzz`
command was executed here. The recorded run builds the binaries and runs each one directly,
from `fuzz/`:

```
cd fuzz && cargo build --locked
/target/debug/gift_wrap seeds/gift_wrap -runs=2000 -max_len=524288 -timeout=10 -rss_limit_mb=2048
/target/debug/expiration seeds/expiration -runs=2000 -max_len=524288 -timeout=10 -rss_limit_mb=2048
```

Both runs exited 0 and printed:

```
Done 2000 runs in 0 second(s)
Done 2000 runs in 0 second(s)
```

That is a smoke test, not a campaign: each run executes its committed seeds and then a couple
of thousand mutations for well under a second. The binaries come from `cargo build`, not from
cargo-fuzz, so they carry no sanitizer or coverage instrumentation — libFuzzer prints
`WARNING: no interesting inputs were found so far. Is the code instrumented for coverage?` and
mutates without feedback. The run proves each committed seed executes and every assertion in
the target holds; it does not explore. The `cargo fuzz run` commands below remain the procedure
on a host that has the tool, and the long campaign stays gated as described below.

## Run a short campaign

From `fuzz/`, after the seeds are copied:

```
cargo fuzz run client_frame corpus/client_frame -- -max_total_time=60 -max_len=524288 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run filter corpus/filter -- -max_total_time=60 -max_len=524288 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run settings corpus/settings -- -max_total_time=60 -max_len=524288 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run nip11 corpus/nip11 -- -max_total_time=60 -max_len=524288 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run gift_wrap corpus/gift_wrap -- -max_total_time=60 -max_len=524288 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run expiration corpus/expiration -- -max_total_time=60 -max_len=524288 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
```

The flags are the bounds, enforced by libFuzzer rather than by a timer in the harness:

- `-max_len=524288` is the payload bound the shipped configuration sets:
  `resources/default-settings.yaml:219` ships `network.maxPayloadSize: 524288`, and
  `nostream_relay::transport::max_payload_size` returns it
  (`crates/nostream-relay/src/transport.rs:50-56`). The bound is configured, not constant:
  `DEFAULT_MAX_PAYLOAD` = 131 072 applies only when that key is absent (`transport.rs:28`),
  which is why a command copied from the constant — `-max_len=131072` — fuzzed a quarter of
  the range the shipped file admits. Raising `maxPayloadSize` must move this flag with it;
- `-timeout=10` and `-rss_limit_mb=2048` turn a hang or an unbounded allocation into a finding
  instead of a run that is merely slow. Both are coupled to the payload bound: at
  `-max_len=524288` the measured peak RSS was `settings` 495 MB, `nip11` 405 MB, `filter` 86 MB
  and `client_frame` 49 MB, so raising `network.maxPayloadSize` must raise `-rss_limit_mb` and
  `-timeout` with it.

A clean run exits 0, prints a `Done <N> runs in <S> second(s)` line and leaves an empty
`fuzz/artifacts/<target>/`. A finding is a **file** in that directory, not the directory
itself: `cargo fuzz run` creates the empty directory on a clean run.

### What 60 s is, and is not

It is a smoke test: every committed seed is executed, then the mutator explores for a minute.
It is not a campaign. libFuzzer grows its input length limit from the seeds, so a 60 s run
reaches a few KiB of input — measured 87 to 4190 over the four targets measured in #1286 —
nowhere near the configured 512 KiB `-max_len` bound. The flag bounds the run; the smoke test
does not approach it.

The `INITED cov:`/`ft:` figures on the first line are recorded for trend, not as a guard: a
stub body (`let _ = data.len();`) already measures `INITED cov: 14`, so a figure above zero
proves nothing on its own. What proves the parser is reached is the target body itself (the
job's criteria grep for the call), and a figure near the stub baseline is the signal that the
call was optimised away or gated off.

### A wide pass, when the size bound matters

The short campaign never approaches `-max_len`: libFuzzer's length controller grows inputs a
little at a time from the seeds' size, which is why the runs above ended with `lim` under 4 KiB
while the bound is 512 KiB. Inputs near the bound are exercised only with the controller off:
`-len_control=0` lets the mutator jump straight for `-max_len`-sized inputs instead of crawling
up to them.

```
cargo fuzz run client_frame corpus/client_frame -- -max_total_time=60 -max_len=524288 -len_control=0 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run filter corpus/filter -- -max_total_time=60 -max_len=524288 -len_control=0 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run settings corpus/settings -- -max_total_time=60 -max_len=524288 -len_control=0 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run nip11 corpus/nip11 -- -max_total_time=60 -max_len=524288 -len_control=0 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run gift_wrap corpus/gift_wrap -- -max_total_time=60 -max_len=524288 -len_control=0 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
cargo fuzz run expiration corpus/expiration -- -max_total_time=60 -max_len=524288 -len_control=0 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1
```

Every target reached `lim: 524288` within the minute on this host: `client_frame` 1 549 209
runs, `filter` 2 053 925, `settings` 7 210, `nip11` 24 538; no artifacts, and libFuzzer printed
`slowest_unit_time_sec: 0` for the four targets measured in #1286. The cost is the parser's:
`settings` and `nip11` parse a document of up to the bound on every execution, so they complete
thousands of runs where the frame targets do millions, and the peak-RSS coupling above is
unchanged: memory scales with the bound. All four targets measured in #1286 are worth running —
none is slow enough to be left out — but a wide pass is still a smoke test of the size range,
not an exploration of it; exhaustive work at 512 KiB belongs to the gated long campaign.

## What a finding means

An artifact file under `fuzz/artifacts/<target>/` is a crashing or hanging input. It is never
committed. Either the parser is fixed in the same change with the input added as a regression
case (and then the artifact becomes part of the explanation in the PR), or the input's bytes,
its sha256 and the issue filed for it are recorded and the artifact attached to that issue.

A finding above the configured payload bound (`network.maxPayloadSize`, 512 KiB in the shipped
file) is not production-reachable: the transport refuses a larger frame before any parser sees
it. It is still a bug worth fixing, but it cannot be a denial of service against the relay.

`settings` and `nip11` feed documents of up to the 512 KiB bound to `serde_yaml`, which parses
through `unsafe-libyaml` (RUSTSEC-2024-0449: unmaintained, no upstream fix, already in the root
lock). A finding inside that stack cannot be patched by a version bump, so the remedy may have
to be a bound in our caller — a size or nesting-depth pre-check before the document reaches the
parser.

## The longer campaign (written, not run)

The 24-hour campaign is deliberately not started here: this sandbox has no spare cores for it,
and the host that does — `tauceti` — is the subject of [`factory-logistics.md`](factory-logistics.md), which has not been
agreed with its owner. The gate is that runbook and the operator's word, in that order. Nothing
in this document starts it.

When the gate opens, the procedure is the short campaign with the budget raised and the corpus
kept: the same six commands, `-max_total_time` replaced by a wall-clock budget the host can
afford (start with `-max_total_time=86400`), run one target at a time, each in its own
`screen`/`systemd` unit, with `fuzz/artifacts` watched for files. The corpus directories
accumulate across runs, so copy them back into the tree only as `fuzz/seeds/` additions that a
review has seen; `fuzz/corpus/` stays ignored.

## CI: a format gate and a compile check

`rust-checks` runs two steps over the crate, after its existing checks:

```
cargo fmt --manifest-path fuzz/Cargo.toml --check
cd fuzz && cargo check --locked
```

The crate is its own workspace, so the job's own `cargo fmt --all --check` cannot see it —
naming the manifest is what brings `fuzz/` under the same pinned rustfmt the workspace uses.
The second step compiles it under the crate's own pin. Neither runs a campaign: that costs
minutes per target and is nondeterministic, which is not what a PR gate is for. The steps exist
so the crate cannot rot between campaigns — a parser or dependency change that breaks it, or a
file that stops being formatted, fails the PR that made it instead of surfacing at the next
campaign.

The same change adds `fuzz/**` to the `rust` path filter, so a PR that touches only the fuzz
crate runs the Rust jobs (it previously ran none). The cost is stated: a `fuzz/**`-only PR now
triggers `rust-checks` and, because `kani-proofs` and `windows-cli-check` gate on the same
`rust` filter, both of those too; `rust-checks` installs `nightly-2026-08-21` on any run —
including PRs that change `crates/**`.

A separate workflow, `.github/workflows/audit.yml`, audits the dependency tree with cargo-deny
against `deny.toml`. It runs two commands, both `--locked`:

```
cargo deny --locked --config deny.toml check all
cargo deny --locked --config deny.toml --manifest-path fuzz/Cargo.toml check all
```

The second one is the reason this crate is covered at all: `fuzz/` is its own workspace, so the
root invocation does not see `fuzz/Cargo.lock`. The audit is not a campaign — it runs no
fuzzing, touches no corpus, and costs seconds — it fails on a vulnerability advisory, on an
unsound or unmaintained crate that has no `ignore` entry, on a licence outside the policy, on a
source outside crates.io, or on a yanked release. `deny.toml` sets `yanked = "deny"`,
`unmaintained = "all"` and `unsound = "all"` so the check sees the whole dependency graph
rather than only a workspace member's direct dependencies; the three accepted crates
(`chrono`, `bincode`, `unsafe-libyaml`) each carry a reason and a `2027-03-01` expiry, and
`rustix`'s advisory is fixed by its 1.1.6 lock bump rather than accepted. Duplicate crate
versions remain warnings (`multiple-versions = "warn"`), not failures.

## The two premises this replaced

1. **The NIP-11 generator is not reachable from a socket.** `nostream_relay::nip11::document`
   has one non-test caller, the MCP server's `status_payload`
   (`crates/nostream-mcp/src/server.rs:1045`), and that server is served over stdio only
   (`crates/nostreamd/src/mcp_stdio.rs:109`); the module's own docs say the HTTP surface is
   shut. Its input is a typed `Settings`. So the NIP-11 target is not a byte parser: it fuzzes
   the one string the module parses — `info.pubkey`/`info.self` through `parse_relay_pubkey` —
   and uses the same bytes as a settings document for a panic harness over `document`.
2. **`cargo fuzz build` cannot succeed on the repository's pinned toolchain.** cargo-fuzz emits
   `-Zsanitizer`, the pin is a stable, and the stable rejects `-Z`. Hence the crate's own
   `nightly-2026-08-21` pin, which changes nothing outside `fuzz/`.

## The six targets, one line each

- `client_frame`: `decode` never panics; an accepted REQ/COUNT carries a subscription id of
  1..=256 UTF-16 code units and 1..=10 filters.
- `filter`: `validate_filter` never panics; an accepted filter's `ids`/`authors` are 4..=64
  lowercase-hex characters and its tag keys are `#` plus one ASCII letter; a refusal carries at
  least one issue.
- `settings`: `load` returns `Ok` and never reports issues without having substituted the
  defaults; a document the loader cannot parse, or one that is neither null nor a mapping, must
  come back with `used_defaults = true` — the liveness check that a harness planting the file
  where `load` does not read it cannot pass. The document is planted in a 0700 directory the
  harness creates per execution and removes when the execution ends, so a killed campaign can
  leave at most one such directory (and its input) in `TMPDIR`.
- `nip11`: `parse_relay_pubkey` accepts only 64 hex characters or an `npub1…` form (and the key
  round-trips), refuses everything else, and errors only on a malformed `npub`; `document`
  never panics or fails to serialise, and its advertised `min_pow_difficulty` lies within
  `[floorBits, ceilingBits]` when adaptive proof-of-work is enabled.
- `gift_wrap`: `validate_payload` never panics; an accepted kind-1059 `content` is a base64
  payload of `132..=5_726_623_156` characters, a four-character multiple, in the standard
  alphabet with at most two trailing `=`, whose decoded length (the character length less the
  padding, `len / 4 * 3`) is `99..=4_294_967_367` and whose decoded first byte is `2`; a
  refusal is one of the validator's five reasons; and encrypting, validating and decrypting the
  target's own input returns that input unchanged.
- `expiration`: `get_event_expiration` never panics; an accepted value is in
  `1..=2_147_483_647` and decided by the first `expiration` tag alone; when that tag's value is
  a decimal (an optional `+` and ASCII digits, trimmed as `Number()` trims) the parser must
  answer exactly that number in range and `None` outside it; the eight committed seeds answer
  their recorded values (`column-max` is `2_147_483_647`, `first-wins` is `100`, `hex` is `16`;
  a clamped or rewritten value fails); `None` never expires.
