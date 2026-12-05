---
"nostream": patch
---

`nostream import` no longer reads a JSONL line of any length. The importer held a whole line in memory before parsing it, so a small gzip or xz file that decodes to one newline-free line of gigabytes could exhaust its memory. A line longer than 8 MiB, counted before it is trimmed, now stops the import with an error that names the line, and the input and its decompressor are closed. Lines are also read in a single pass, so a very long line is read much faster.
