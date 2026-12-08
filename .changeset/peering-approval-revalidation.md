---
'nostream': patch
---

fix(peering): re-validate held invoices against budget, expiry and current terms before paying

Manual approval no longer bypasses the peering spend control. `approve()` now re-resolves the configured peer, refuses holds past `expiresAt`, re-reads the peer's NIP-11 terms and refuses a payment whose amount no longer matches, and charges peer and global budgets through the same limit-checked reservation as auto-pay. The unchecked `addBudgetSpend` repository path is removed so no caller can record spend past a configured budget.
