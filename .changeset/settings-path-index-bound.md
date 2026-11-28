---
'nostream': patch
---

fix(settings): reject an out-of-range array index instead of filling the gap

Setting a path such as `dvm.workers[2000000000]` through `PATCH /admin/settings` or `nostream config set` grew the array one element at a time up to that index, inside the request and before the value was validated. A single request could hold the settings lock and fill the heap for as long as that took. A path may now name an array index only up to `MAX_SETTINGS_PATH_INDEX` (10,000), checked with the other path checks before the settings are read. Inside the array, a write must target an index that already exists or append one element at the end. Anything else is refused: the admin API answers with a 400 and a validation issue on the path, and the CLI prints the error. Updating an existing index and appending with `array[<length>]` work as before.
