---
---

feat(fuzz): a cargo-fuzz target per untrusted-input parser

The rewrite's four hand-written parsers — the NIP-01 client frame, the REQ/COUNT filter, the
settings loader and the NIP-11 identity/document pair — take bytes from a socket or an
operator's file, and the existing suite only replays cases its author thought of. `fuzz/` is a
cargo-fuzz crate with its own nightly pin (`nightly-2026-08-21`) because cargo-fuzz emits
`-Zsanitizer` and the repository pin is a stable; it path-depends on `nostream-core`,
`nostream-config` and `nostream-relay` rather than copying a parser, so a campaign exercises the
crate that ships. Each of the four targets calls its parser on every input, asserts the
invariant named in its doc comment, and runs from committed seeds drawn from the crates' own
tests. `docs/rewrite/fuzz.md` is the runbook: install, environment, build and run commands, what
a 60 s smoke test does and does not reach, what a finding means, and the longer campaign that is
gated on #871's tauceti runbook and not started here. CI gains `fuzz/**` in the Rust path filter, a
format gate over the crate, and one `cd fuzz && cargo check`, so the crate cannot rot between
campaigns; no campaign runs in CI. Rust only: no published package changes, so this entry carries no version bump.
