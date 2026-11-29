---
"nostream": patch
---

fix(event-import): cap decoded record size before readline buffers it (#1255)

Enforces a configurable record size limit (`maxRecordBytes`, defaulting to 1MB) via a streaming Transform guard before `readline` buffers an incoming record into memory, mitigating CWE-409 Denial of Service.
