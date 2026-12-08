---
---

fix(storage): refuse insecure or symlinked LMDB store directories on open

`LmdbEnv::open` requested mode `0700` on Unix when creating a missing store directory but never inspected existing ones, and `LmdbEnv::open_existing` checked nothing either, so `nostreamd`, the benchmark, and CLI commands opened group/world-accessible directories and followed symlinked `lmdb` paths. Both openers now verify the store directory before mapping, refusing symlinks (including trailing `/` or `/.`), non-directories, foreign owners (failing closed when `/proc/self/status` is present but unreadable or malformed), and any group/other bits (`mode & 0o077 != 0`) with escaped paths (invalid UTF-8 rendered as `\xNN` on Unix so two directories never render alike), and `migrate pg-to-lmdb` shares the same check, UID lookup, path normalization, and escaping in preflight. Deliberate limits: the opener checks only the store directory itself (not ancestors), skips owner checks when `/proc/self/status` is absent (`NotFound`), and keeps `heed`'s path-level TOCTOU window.
