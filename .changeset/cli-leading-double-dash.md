---
"nostream": patch
---

`pnpm run cli -- <command>`, the form the docs use, runs the command again. pnpm forwards the `--` to the CLI, which read it as the end of options and exited 0 without doing anything; leading `--` separators are now dropped, and arguments after `--` on `start`, `stop`, and `update` reach Docker Compose.
