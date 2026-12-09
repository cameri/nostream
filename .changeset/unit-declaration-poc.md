---
---

A unit declaration (`crates/*/spec/*.unit.toml`) binds one surface's seam, its stories, its capabilities and its proof in one file, and `unit-check` fails when the declaration, the module's imports and the committed preview fragment disagree. The NIP-05 decision and egress surfaces are the first subjects; the CI job is non-required, so removing it is one commit.
