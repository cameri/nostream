---
"nostream": patch
---

perf(peering): query only current budget windows and prune old ones

The admin budget summary no longer loads the whole `peering_budgets` history or
runs one invoice-count query per peer. It asks for only the windows it is
summarising and gets their invoice counts in one grouped query. The maintenance
worker prunes windows older than 90 days once a day, and a `period_start` index
keeps that delete cheap.
