---
"nostream": minor
---

`REDIS_KEY_PREFIX` puts a prefix in front of every Redis key the relay uses, including the keys its scripts touch and the broadcast stream, so several relays can share one Redis and an ACL can confine each one to its own keys (`~relay-a:*`). Unset, keys are unchanged. See docs/REDIS.md.
