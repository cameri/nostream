---
'nostream': patch
---

fix(admin): hide a webhook url in the settings-change notification when a parent path is replaced

The notification sent to the operator's recipients after a settings change redacts secrets by the settings path of each value. A change to a path above a webhook target, such as replacing `admin.notifications` or `admin`, carried the whole object as its value, and the redaction ran on it without that path, so the `url` of each notification target (a Discord or Slack webhook with a token in it) went out in the notification. The value of each change is now redacted with the path it was written at, so the url is replaced by `***` in the notification and in the response of the settings request.
