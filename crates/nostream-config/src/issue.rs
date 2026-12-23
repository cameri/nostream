//! Validation findings. Mirrors `src/utils/settings-config.ts` `ValidationIssue`.

use std::fmt;

/// One validation finding: a dot-path into the settings document and the capture's message.
///
/// `Display` renders `{path}: {message}` **verbatim**, with no escaping. Seven writers put a
/// finding on a human-facing stream through `nostream_storage::error::EscapedStr` instead — the
/// gate's report and `nostreamd --check`, `nostream-cli config validate` and
/// `effective_settings`'s failure, `config set --validate`'s rejection list, the admin's
/// validation warning (`nostream_admin::state::log_issues`) and fit warning
/// (`nostream_admin::state::log_fit_issue`) and the admin's backup-restore refusal — so one
/// finding occupies one physical line whatever bytes the document's key or message carry.
///
/// The admin's `AdminError` renderers are a sibling class: their log writers
/// (`with_admin_controller_request_handler.rs:43-46`, `request_context.rs:43`/`:66` and
/// `state.rs:541`'s `path_prefix` warning) render the error through
/// `nostream_admin::EscapedAdminError`, which escapes each typed variant once —
/// `Config`'s `ConfigError` variants, `Io`'s path and the `Invalid`/`Internal` payloads
/// included — while `AdminError`'s own `Display` stays verbatim. The payload that used to be
/// escaped at construction is raw now — `AdminState::settings`'s defaults finding — so no
/// writer doubles it (ADR 0022 D4, #1536). Path escapes are a different set: `EscapedPath`
/// escapes the name of a file, not a finding (`crates/nostream-mcp/src/credential.rs:227`).
/// JSON writers are the other layer: they keep `path` and `message` as separate fields and
/// let `serde_json` escape them. The escaped rendering equals `Display` only when the text
/// carries no control, line-separator or bidi character **and no backslash**, which is
/// doubled.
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
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::error::ConfigError;

    /// Both renderers stay verbatim: escaping belongs at each writer, so a fix that escapes
    /// inside `Display` would double every writer that already escapes and break the capture's
    /// byte-identical messages (ADR 0022 D4, #1473). Every `ConfigError` variant is pinned here,
    /// including the ones with no operator-controlled text (#1536).
    #[test]
    fn issue_and_config_error_displays_stay_raw() {
        use std::path::PathBuf;

        let issue = Issue::new("a", "b\nc").to_string();
        assert!(
            issue.contains('\n'),
            "the issue keeps a real newline: {issue:?}"
        );

        let raw_path = PathBuf::from("back\nend\u{1b}[31m\u{202e}");
        let raw = "back\nend\u{1b}[31m\u{202e}";
        let io_source = || std::io::Error::other("source\nline\u{202e}");
        let yaml_source = || serde_yaml::from_str::<serde_yaml::Value>("key: [1, 2").unwrap_err();
        let typed_source = || serde_yaml::from_str::<u32>("not a number").unwrap_err();
        let json_source = || serde_json::from_str::<serde_json::Value>("{").unwrap_err();

        let cases: Vec<(ConfigError, String)> = vec![
            (
                ConfigError::Read {
                    path: raw_path.clone(),
                    source: io_source(),
                },
                format!("failed to read {}: {}", raw_path.display(), io_source()),
            ),
            (
                ConfigError::Parse {
                    path: raw_path.clone(),
                    source: yaml_source(),
                },
                format!("failed to parse {}: {}", raw_path.display(), yaml_source()),
            ),
            (
                ConfigError::ParseJson {
                    path: raw_path.clone(),
                    source: json_source(),
                },
                format!("failed to parse {}: {}", raw_path.display(), json_source()),
            ),
            (
                ConfigError::Typed(typed_source()),
                format!("settings do not fit the typed schema: {}", typed_source()),
            ),
            (
                ConfigError::RedactionDroppedSubtree,
                "redaction dropped the notifications subtree".to_owned(),
            ),
            (
                ConfigError::NotADirectory {
                    path: raw_path.clone(),
                },
                format!(
                    "settings path {} exists but is not a directory",
                    raw_path.display()
                ),
            ),
            (
                ConfigError::NotAFile {
                    path: raw_path.clone(),
                },
                format!(
                    "settings file {} exists but is not a regular file",
                    raw_path.display()
                ),
            ),
            (
                ConfigError::StatSettingsPath {
                    path: raw_path.clone(),
                    source: io_source(),
                },
                format!(
                    "settings path {} could not be inspected: {}",
                    raw_path.display(),
                    io_source()
                ),
            ),
            (
                ConfigError::NotAMapping {
                    path: raw_path.clone(),
                },
                format!("{} does not contain a settings mapping", raw_path.display()),
            ),
            (
                ConfigError::Write {
                    path: raw_path.clone(),
                    source: io_source(),
                },
                format!("failed to write {}: {}", raw_path.display(), io_source()),
            ),
            (
                ConfigError::InvalidBackupFilename,
                "Invalid backup filename".to_owned(),
            ),
            (ConfigError::BackupNotFound, "Backup not found".to_owned()),
            (
                ConfigError::BackupInvalid {
                    paths: "a\nb\u{202e}".to_owned(),
                },
                format!("Backup failed validation: {}", "a\nb\u{202e}"),
            ),
            (
                ConfigError::InvalidJsonValue {
                    source: json_source(),
                },
                format!("Invalid JSON value: {}", json_source()),
            ),
        ];

        for (error, expected) in cases {
            let rendered = error.to_string();
            assert_eq!(
                rendered, expected,
                "ConfigError Display stays verbatim: {error:?}"
            );
            assert!(
                !rendered.contains("\\n"),
                "Display does not escape the text: {rendered:?}"
            );
        }
        assert!(
            ConfigError::Read {
                path: raw_path,
                source: io_source(),
            }
            .to_string()
            .contains(raw),
            "the raw control bytes survive Display"
        );
    }
}
