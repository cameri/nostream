---
---

fix(relay): make the close-aborts-read test wait on the abort, and correct two doc claims (#982 #984 #1027)

`a_close_aborts_an_in_flight_read_without_a_frame` now drives the handlers directly,
gates its first read, asserts the synchronous `CLOSE` prefix removed the read entry
before releasing the gate, and drops its two 50 ms sleeps. Two comments around the
CLOSE-during-invite-mint test say what the frames and the guard actually prove, and
`sink.rs` credits `every_refusal_word_is_pinned_to_its_byte` for holding the refusal
bytes to `word()` and the enum discriminants. No runtime behaviour changes.
