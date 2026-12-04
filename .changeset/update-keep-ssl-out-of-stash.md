---
"nostream": patch
---

`nostream update` no longer stashes the files under `nginx/ssl`. They were neither tracked nor ignored, so the stash took the certificates the nginx compose file mounts, private keys included, into a Git object any local account can read, and restoring them did not keep the owner-only mode they had. The directory is now in `.gitignore`, so it stays where it is while the rest of the local changes are stashed and restored as before.
