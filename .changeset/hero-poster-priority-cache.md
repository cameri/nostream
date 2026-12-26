---
"nostream-website": patch
---

The hero film's poster now fetches at high priority, and media under `/media/*` is served with a one-week cache policy. The poster is the landing page's largest contentful paint element, so the priority change lets its download win over lower-priority work instead of waiting behind it; the cache policy stops the poster and hero videos from re-validating on every request.
