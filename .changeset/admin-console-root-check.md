---
---

fix(admin): refuse to start when the console is missing, and take its root from --console-root (#1330)

The daemon served the admin console from `<cwd>/resources` with no way to move it and checked nothing at start, so a missing `admin/dashboard.html` answered `500` for the page and `404` for each asset only when a browser asked. With `admin.enabled: true` the daemon now checks the page and the assets directory before the listener binds and refuses to start, naming the missing path; `--console-root <DIR>` serves the console from another directory. Rust-only; no published package changes.
