---
---

feat(config): verify NIP-05 names through an egress proxy with a pinned address

`nip05.proxy` returns with its two modes: `disabled` (the default) connects directly and ignores `HTTPS_PROXY`, and `pin` reaches the HTTP or HTTPS proxy in `HTTPS_PROXY` with `CONNECT <address>:<port>` naming the address the relay checked, so the proxy never resolves the host; TLS runs through the tunnel with the host name as `servername`, one redirect is followed per hop with fresh pinning, and a refused CONNECT, a private address, a name mismatch or a deadline fails the verification closed.
