---
---

fix(storage): read each rebuild batch inside the transaction that clears and indexes it

The LMDB search-index rebuild read a batch of row keys in a read transaction, then cleared
`events_by_term` in a later write transaction. A write from a second handle (or another
process) that committed between the two had its postings swept by the clear, its row was
never read, and the marker then vouched for an index missing it (#1111). Each batch now reads
its keys inside its own write transaction, and the first one is the one that clears, so a
write lands either before the clear and in the batch, or after it with its own postings.
