//! Validation findings. Mirrors `src/utils/settings-config.ts` `ValidationIssue`.

use std::fmt;

/// One validation finding: a dot-path into the settings document and the capture's message.
///
/// `Display` renders `{path}: {message}` **verbatim**, with no escaping. Eight writers put a
/// finding on a human-facing stream through `nostream_storage::error::EscapedStr` instead — the
/// gate's report and `nostreamd --check`, `nostream-cli config validate` and
/// `effective_settings`'s failure, `config set --validate`'s rejection list, the admin's
/// validation and fit warnings (`nostream_admin::state`), the admin moderation error and the
/// admin's backup-restore refusal — so one finding occupies one physical line whatever bytes the
/// document's key or message carry. That set is not every writer: the admin's `AdminError`
/// renderers still log raw (`with_admin_controller_request_handler.rs:36`, `request_context.rs:42`
/// /`:62` and `state.rs:539`'s empty-path-prefix warning), a class ADR 0022 D4 hands to a
/// follow-up — every `AdminError` variant, `Io`'s path and the transparent `Config` variant.
/// Two payloads are escaped at their construction while those writers stay raw, and the
/// follow-up replaces both: `AdminState::settings`'s defaults finding (`state.rs:518`) and the
/// moderation join that becomes `AdminError::Invalid`
/// (`crates/nostream-admin/src/utils/moderation.rs:105`, ADR 0022 D4). Path escapes are a
/// different set: `EscapedPath` escapes the name of a file, not a finding
/// (`crates/nostream-mcp/src/credential.rs:227`). JSON writers are the other layer: they keep
/// `path` and `message` as separate fields and let `serde_json` escape them. The escaped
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ConfigError;

    /// Both renderers stay verbatim: escaping belongs at each writer, so a fix that escapes
    /// inside `Display` would double every writer that already escapes and break the capture's
    /// byte-identical messages (ADR 0022 D4, #1473).
    #[test]
    fn issue_and_config_error_displays_stay_raw() {
        let issue = Issue::new("a", "b\nc").to_string();
        assert!(
            issue.contains('\n'),
            "the issue keeps a real newline: {issue:?}"
        );
        let error = ConfigError::BackupInvalid {
            paths: "a\nb".to_owned(),
        }
        .to_string();
        assert!(
            error.contains('\n'),
            "the backup refusal keeps a real newline: {error:?}"
        );
    }
}
