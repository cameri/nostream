---
---

fix(settings): a rejected document no longer swaps the event store

`nostream_config::load` discards the whole user document on any finding and returns the shipped
defaults, and the daemon's gate continued on them. Because the shipped `eventStore.backend` is
`postgres`, one bad field anywhere in `settings.yaml` made an LMDB deployment serve and write into
the old Postgres store while its data directory sat unused.

`LoadOutcome` now records the store the discarded document selected
(`discarded_store_selection`), and the gate refuses to start when the substitution would override
it: a different `eventStore.backend`, or a fault at `eventStore` or below, prints one refusal line
naming the path, the value and the backend that would have served, then exits 2 before any store
is opened. `--check` output is byte-identical; a document that names no store, names the backend
that will serve, or cannot be parsed keeps continue-on-defaults. ADR 0022 records the rule, the
fields that are safe to default, and the unparseable-document limitation. Rust only: no published
package changes, so this entry carries no version bump.
