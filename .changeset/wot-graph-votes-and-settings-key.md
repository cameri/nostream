---
'nostream': patch
---

fix(wot): count one vote per follower and stop serving a trust graph built for other settings

Two gaps in the Web of Trust graph could grant a proof-of-work discount to an account that should not have it. A contact list (kind 3) that repeated the same `p` tag counted once per repetition towards `wot.minimumFollowers` when its follow list was read from the database, so one account could satisfy a threshold meant for several. Each follower now counts once. The built graph also stayed in use after `wot.seedPubkey`, `wot.maxDepth` or `wot.minimumFollowers` changed through a settings reload, so the old distances kept granting discounts until another event happened to trigger a rebuild. The graph now remembers the settings it was built for, is rebuilt when they change, and grants nothing while a rebuild for the new settings has not completed or has failed.
