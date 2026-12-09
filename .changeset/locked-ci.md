---
---

ci: pass `--locked` to every cargo invocation that resolves the graph

The Rust lockfiles were tracked but not enforced: `Cargo.lock` and `fuzz/Cargo.lock` are committed, and nothing failed when a run rewrote one, so a drifted lockfile could reach `rewrite/main` behind a green build. Every `cargo` call in `checks.yml` that resolves dependencies — clippy, test, run, check, build, the `--ignored` arms, the benchmark rig and the two `fuzz/` steps — now passes `--locked`, and a stale lockfile fails the job with cargo's own refusal.

`cargo fmt` keeps no `--locked`: it formats from the synopsis and never resolves the graph, and `cargo kani` is left as it is because `nostream-scan` has no dependencies to resolve.
