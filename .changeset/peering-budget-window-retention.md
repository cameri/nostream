---
"nostream": patch
---

perf(peering): query only current budget windows and prune old ones

The admin budget summary no longer loads the whole `peering_budgets` history or
runs one invoice-count query per peer. It asks for only the windows it is
summarising and gets their invoice counts in one grouped query. The maintenance
worker prunes windows that ended more than 90 days ago once a day, and a
`period_end` index keeps that delete cheap.
