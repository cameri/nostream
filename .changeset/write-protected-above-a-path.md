---
---

fix(admin): refuse a write above a protected value

`PATCH /admin/settings` and the MCP `settings_set` tool checked the paths the request named, so a write at a path that *holds* `admin.passwordHash` was allowed: replacing `admin` replaced the hash, and a settings write could take over the console. What is protected is now read from the stored document and from the document as it would be saved, and a write that moves one is refused with `Path is write-protected`, as `main`'s console already did (`settings-redaction.ts:56-86`, `patch-settings-controller.ts:92-100`).
