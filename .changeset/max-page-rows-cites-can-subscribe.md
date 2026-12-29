---
---

docs(storage): cite the maxLimit refusal by symbol in the `MAX_PAGE_ROWS` comment (#1309)

The comment pointed at `subscribe.rs:525`, which is the EOSE-hint block; the refusal is `can_subscribe` in `nostream-relay`'s `handlers/subscribe.rs`. It now names the function, with no line number, and `the_max_page_rows_doc_cites_the_refusal_by_symbol` keeps it that way. Rust-only; no published package changes.
