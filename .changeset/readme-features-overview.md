---
"nostream": patch
---

`ADMIN_PASSWORD` set in `.env` now reaches the relay container in Docker Compose, so the admin console login works with it as `.env.example` describes. An empty value still falls back to `admin.passwordHash`.
