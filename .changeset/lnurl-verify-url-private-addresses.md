---
"nostream": patch
---

The LNURL payments processor no longer requests a verify URL that points at a private, loopback or link-local address. The URL comes from the provider's answer to an invoice request, so a malicious provider could use it to make the relay send GET requests to services it can reach. A verify URL on the origin of the configured `invoiceURL` is requested as before, which keeps a provider on a private network working. Any other verify URL has its host resolved by the relay and checked, and no redirect from a verify URL is followed.
