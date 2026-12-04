---
---

fix(storage): answer the vanish read from a read transaction

`LmdbBackend::is_vanished` always took the single LMDB write transaction, so every event
from a non-relay pubkey queued behind the writer for a flag that was usually already
stored. It now reads the row through the read pool and takes the write only when no row
exists, where `users::is_vanished` re-loads and hydrates as before. Rust-only, so this
changeset is empty on purpose: no published package changes.
