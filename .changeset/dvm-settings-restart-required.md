---
"nostream": patch
---

The admin settings API and dashboard now report a change to `dvm` settings as restart-required instead of hot-reload. Each DVM orchestrator is started for one entry of `dvm.workers` and keeps the configuration it started with, so a narrowed `kinds` list, a removed worker or a new command was reported as applied while the running orchestrator went on dispatching jobs under the old policy. The default settings file now says the same.
