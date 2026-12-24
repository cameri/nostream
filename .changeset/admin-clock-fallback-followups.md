---
---

fix(admin): allocate settings backups collision-safely and keep out-of-range NIP-05 invalidations

Ordinary settings writes and restores now share one bounded, exclusive backup-slot allocator, so a fallback-clock save cannot overwrite a restore recovery copy. A NIP-05 re-verification whose post-fetch clock is unrepresentable still persists a definitive mismatch or invalid outcome.
