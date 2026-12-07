---
"nostream": patch
---

An event published while its author's request to vanish was being applied could stay stored and deliverable after the vanish had succeeded. The check of the vanish flag and the insert were separate statements, so an event that passed the check could be inserted after the author's events had been deleted. A new migration adds a trigger on `events` that refuses an insert from a vanished author (kind 62, the request itself, excepted) under a shared lock on the author's `users` row, and the vanish now sets the flag before it deletes, so an insert either lands before the flag and is deleted, or is refused. The importer applies a request to vanish in the same order. An event refused this way is reported like a duplicate.
