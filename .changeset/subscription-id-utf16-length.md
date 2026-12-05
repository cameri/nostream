---
---

fix(relay): measure a subscription id in UTF-16 code units, as the capture does

The frame decoder counted a `REQ` or `COUNT` subscription id in characters against its bound of 256, and both handlers counted it in UTF-8 bytes against `maxSubscriptionIdLength`. The capture counts UTF-16 code units (JavaScript's `length`) in all three, and so does the port now, as ADR 0002 already does for filter lengths. An id of 100 CJK characters (300 bytes) is now accepted under the shipped limit of 256, and an id of 200 emoji (400 units) is now refused at decode, with the `NOTICE` `invalid: String must contain at most 256 character(s)`. A deliberate limit: the bounds and refusals stay the capture's, not NIP-01's 64-character maximum or the `CLOSED` refusal NIP-01 and NIP-45 ask for.
