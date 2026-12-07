---
---

eose: count an admitted EOSE, withhold the finish hint under NIP-56 hiding, and stabilise the ping test

The EOSE duration histogram now samples only when `FrameSink::send` admits the frame, so a
refused EOSE no longer counts as sent (#1283); a limited read over a store whose NIP-56 gate is
on carries no `finish` hint even when nothing was hidden, because the relay cannot prove the
enumeration withheld nothing (#1093); and the ping-survival test's interval moves from 20 ms to
250 ms so the assertion bounds behaviour rather than a loaded host's scheduling (#1382).
