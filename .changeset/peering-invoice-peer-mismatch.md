---
"nostream": patch
---

fix(peering): stop a peer from claiming another peer's invoice

A duplicate BOLT11 payment hash from a different peer no longer increments the
stored invoice's seen count or short-circuits as a normal redelivery. The row
stays attributed to the peer that first published it, and an undecided invoice
is held as `unknown_peer` for review. Paid and in-flight invoices are left
untouched.
