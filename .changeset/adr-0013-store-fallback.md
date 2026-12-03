---
---

docs: qualify the migration ADR's descriptor-output guarantee

ADR 0013 said no printed line names the procfs descriptor. Error messages are
translated back to the operator's target, but the `Store:` summary takes a
separate route whose canonicalisation fallback returns `store_path(root)`
unchanged. The ADR now says so. No runtime behaviour changes.
