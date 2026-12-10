---
---

fix(config): report the typed-schema finding beside a failing document walk

`nostreamd --check` and `nostream-cli config validate` ran the typed stage only when the
document walk was clean, so `network.maxPayloadSize: -1` beside
`admin.notifications.deliveryLogRetentionDays: 0` printed one issue instead of two, and a
class-level typed fault (`$: settings do not fit the typed schema`) was dropped entirely. Both
doors now use one composition, `nostream_config::validate_document_and_fit`: the walk's
findings in their order, then the typed finding unless a walk finding's path is exactly its
own. Verdicts, streams and exit codes are unchanged; ADR 0032 records the rule.
