---
"nostream": patch
---

`nostream start` now mounts the configuration directory it prepared settings in (`NOSTR_CONFIG_DIR`) into the relay container. The compose file mounted `.nostr` in the project whatever `NOSTR_CONFIG_DIR` was, so a relay started with another directory read the default settings from the project instead, without the admission restrictions saved in the directory the CLI had set up. A plain `docker compose up` still mounts `.nostr` in the project.
