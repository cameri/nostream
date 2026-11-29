---
'nostream': patch
---

fix(settings): keep the rest of a default array when one of its fields is set

An array in `settings.yaml` replaces the default array as a whole. With a `settings.yaml` that has no `payments.feeSchedules.admission`, `nostream config set payments.feeSchedules.admission[0].enabled true` (also what the TUI and the admin dashboard write) saved `admission: [{ enabled: true }]`, so the admission fee lost its default `amount` and whitelists. Setting `limits.event.content[1].maxLength` saved `[null, { maxLength }]`, which no longer validated once the relay read it back, and is refused since the out-of-range index fix. `PATCH /admin/settings` and `nostream config set` now copy the effective array into `settings.yaml` before writing the field, so the other entries and fields keep their values.
