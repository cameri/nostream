---
---

docs: record the six-lens review of nostream-relay and nostream-storage

Six lenses read the 68 files and 28,560 lines of the rewrite's two largest crates at
`8488bf13`, plus the four standing surfaces the row names: MCP authentication and
authorisation, the settings loader and its precedence, the PG-to-LMDB migration tool,
and LMDB file permissions and directory creation.

`docs/rewrite/reviews/2026-11-30-relay-storage.md` is the record: each lens's scope with
a command and a quoted line per file, 42 findings each carrying a `path:line`, a one-line
severity with its loss, a dedupe check and a disposition, the four surface sections, the
filed issues and an explicit "not covered" section. Nothing is fixed in this row and no
source file changes; every defect a maintainer would change is an issue, deduped against
the open list first.
