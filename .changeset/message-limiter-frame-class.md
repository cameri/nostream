---
---

fix(relay): key the message limiter by the frame's type

The message level bucketed `{address}:message:60000`, so an EVENT burst spent the REQ budget and refused mixed traffic the capture allows. The key now carries the frame's class, read before decoding from the first 32 bytes against the capture's closed set, with one shared `OTHER` bucket. No published package changes.
