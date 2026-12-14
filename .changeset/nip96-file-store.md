---
"nostream": minor
---

Add the storage layer for NIP-96 file uploads: a `nip96` settings section (off by default), a local file store that names files by their SHA-256, and a table that records which pubkey owns each file. The upload, download and delete endpoints come separately.
