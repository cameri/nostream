---
---

fix(mcp): refuse a token document another user owns (#1315)

`checked` read the token document's type, mode and size, but never compared its owner to the user
the daemon runs as, so a root-run `--mcp-stdio` accepted a `0600` document another user owns — and
because the file form re-reads the document on every call, that user could rewrite
`{"scopes": ["write"]}` between a read call and a write call. The check now compares
`MetadataExt::uid` to the process's effective uid, read from the `Uid:` line of `/proc/self/status`
(the same std-only source the migration target's owner check uses), and refuses a foreign-owned
document naming the owner it saw. Where `/proc` cannot answer, the mode check is what stands, as it
does for the migration target. The document another user owns is the case in `credential.rs`'s
tests module; it needs root to change an owner and skips where `chown` is refused.
