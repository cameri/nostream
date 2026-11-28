---
'nostream': patch
---

fix(notifications): cap the response a notification delivery will read

A delivery is a POST whose only interesting part is the status code, but axios advertised every encoding it can decode, decompressed whatever a receiver sent back, and buffered the whole result while nothing read it. A receiver answering with a small gzip body that decodes to hundreds of megabytes therefore spent the delivery worker's heap for a value nobody consumed (security issue #1257).

Delivery requests now carry `accept-encoding: identity`, `decompress: false`, an empty transform list so the body is never parsed, and a 64 KiB `maxContentLength` that aborts a response as soon as it runs past it. The request side stays unbounded on purpose: a `settings.changed` envelope carries the changed values, so a blacklist edit alone can produce a body past any small cap, and capping it would drop deliveries that work today.

The empty transform list also closes a second bug: a receiver that compressed unsolicited used to fail the delivery at `JSON.parse` even though it had answered 2xx.
