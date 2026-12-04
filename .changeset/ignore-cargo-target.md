---
"nostream": patch
---

Cargo's `target` directory at the workspace root is now in `.gitignore`. It was neither tracked nor ignored, so a release build left about 5 GB in the checkout where `git status` reported it as untracked and any `git add -A` would have staged the build tree, including object files and incremental state. A checkout that builds the Rust workspace the usual way no longer carries it into Git.
