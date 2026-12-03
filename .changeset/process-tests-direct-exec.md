---
---

test(services): invoke /bin/sh directly in the process tests

The `shim()` helper wrote an executable script and then executed it, so another
test forking in the interval could let the child inherit the write descriptor and
make the exec fail with `ETXTBSY`. The tests now pass their program text to
`/bin/sh -c`, so nothing is written before it is run. No runtime behaviour changes.
