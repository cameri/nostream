//! Validation findings. Mirrors `src/utils/settings-config.ts` `ValidationIssue`.

use std::fmt;

/// One validation finding: a dot-path into the settings document and the capture's message.
///
/// `Display` renders `{path}: {message}` **verbatim**, with no escaping. Five writers put a
/// finding on a human-facing stream through `nostream_storage::error::EscapedStr` instead — the
/// gate's report and `nostreamd --check`, `nostream-cli config validate`, the admin validation
/// log (`nostream_admin::state`), the admin moderation error and the MCP credential path — so one
/// finding occupies one physical line whatever bytes the document's key or message carry. That
/// set is not every writer: `effective_settings`'s error, `config set --validate` and the
/// backup-restore refusal still render raw (a follow-up). JSON writers are the other layer: they
/// keep `path` and `message` as separate fields and let `serde_json` escape them. The escaped
/// rendering equals `Display` only when the text carries no control, line-separator or bidi
/// character **and no backslash**, which is doubled.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Issue {
    /// The dot-path of the offending value (`a.b[0].c`; `$` for the document root).
    pub path: String,
    /// The operator-facing message, byte-identical to the capture's.
    pub message: String,
}

impl Issue {
    /// Builds an issue from anything string-like.
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.path, self.message)
    }
}
