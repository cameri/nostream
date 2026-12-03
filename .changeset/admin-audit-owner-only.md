---
---

fix(admin): keep the admin audit log private to its owner (#1187)

`<config>/admin-audit.jsonl`, which records admin actions and console client addresses, was created at `0666` less the umask (`0644` under the usual `022`, readable by any local account that can reach the config directory), and each compaction renamed a staging file created the same way over it. The append and the compaction now ask for `0600` at creation and set a regular file's permission bits to exactly `0600` through the open descriptor before writing, and the compaction replaces a leftover staging file instead of reusing it. Deliberate limits: the config directory keeps its mode; a wider mode an operator sets on the log is narrowed on the next append; a log another account owns gets no entry, and the relay logs a warning; a non-regular target such as a `/dev/null` link keeps its mode; and a reader that opened the log while it was wider keeps reading new entries through it until the next compaction.
