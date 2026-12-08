---
"nostream": patch
---

NIP-11 discovery followed redirects after checking only the URL string, so a redirect to a hostname that resolves to a private address could reach internal services. Redirects are now handled explicitly: every hop is syntax-checked and resolved, and any private/loopback/link-local answer is refused before the next request. IPv4 literals are judged against the shared blocklist, which also closes ranges such as CGNAT and the documentation/test networks that the old check allowed.
