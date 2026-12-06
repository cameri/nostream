---
"nostream": patch
---

The peering lifecycle sweep now resumes after the last row it read instead of counting the rows it could not handle. A renewed peer keeps its `period_end` and only gains a `renewal_invoice_id`, so it stayed in the query that found it: the old offset never moved past it, each page re-read the same ten rows, and every peer behind them was never sent a renewal and was later lapsed.
