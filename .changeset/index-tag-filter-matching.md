---
'nostream': patch
---

fix(relay): index tag filters instead of comparing every tag with every value

Matching an event against a `#<letter>` filter compared every tag of the event with every value of the filter, and the live broadcast rebuilt each subscription's matcher for every event. One event could therefore cost tags × values comparisons per filter on the worker's event loop, with both sides chosen by clients (security issue #1256).

A REQ's filters are now compiled once for live delivery and once for its stored events, not per event. An event's single-letter tag values are indexed once and shared by every filter and client of a broadcast. Each tag name then costs set lookups on the smaller side, plus one binary search per `#g` prefix over values sorted once per event. A tag with no value is now skipped; before, it made `#g` prefix filters throw, which cut the broadcast short and stopped a REQ's stored events before `EOSE`.

A deliberate limit: this adds no per-connection allowance; `maxSubscriptions`, `maxFilters` and `maxFilterValues` still govern admission. `ids`, `authors` and NIP-50 `search` matching are unchanged.
