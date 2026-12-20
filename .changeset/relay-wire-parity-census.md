---
---

test(relay): assert silence and trailing frames in the wire oracle, and correct count/AUTH census coverage (#955 #956)

`wire_parity` now derives a silent step from its empty expectation, waits a bounded
300 ms window for any unexpected frame, and checks for trailing frames after the last
step with no final close (and rejects trailing text frames before a 1005 close). The
restricted COUNT and AUTH handler tests gain the inputs and assertions their census
titles name, and the replay AUTH title maps to `auth_outcomes_are_the_captures_seven`
where that replay is actually asserted. No production behaviour changes.
