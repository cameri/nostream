---
"nostream": patch
---

`nostream stop` (and `stop --all` or `--nginx`) works again when `RELAY_DOMAIN` and `CERTBOT_EMAIL` are not set. Stopping loads the nginx overlay, which requires both, so compose refused to run `down`; `stop` now gives compose a placeholder for each one that is unset. Values you set are passed through unchanged.
