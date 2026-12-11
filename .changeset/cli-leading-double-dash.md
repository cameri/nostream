---
"nostream": patch
---

`pnpm run cli -- <command>`, the form the docs use, runs the command again. pnpm forwards the `--` to the CLI, which read it as the end of options and exited 0 without doing anything; a leading `--` is now dropped.
