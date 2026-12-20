---
"nostream": patch
---

`nostream config set` and `config env set` accept a value that starts with `-` when it follows `--`, such as `nostream config set limits.event.retention.maxDays -- -1` to restore the shipped default. Before, the value was read as an unknown option, and with `--` it was dropped, so there was no way to set it.
