//! The admin error type.
//!
//! A controller returns [`AdminError`] and the router's wrapper renders it: an implementation
//! gap is a `NotImplemented` variant (`CLAUDE.md`'s convention for an unwired subsystem), and
//! every other variant is a handler failure, which the capture's `withAdminController` turns
//! into `500 {"error":"Internal Server Error"}`.

use std::fmt;
use std::path::PathBuf;

use nostream_config::ConfigError;
use nostream_storage::StorageError;
use nostream_storage::error::{EscapedPath, EscapedStr};
use thiserror::Error;

/// Errors raised by `nostream-admin`.
#[derive(Debug, Error)]
pub enum AdminError {
    /// A Phase 2 stub. The module names the call that is not implemented yet.
    #[error("not implemented in Phase 1 (job 005): {module}")]
    NotImplemented { module: &'static str },

    /// A request failed authentication.
    #[error("admin request is unauthorised: {0}")]
    Unauthorised(String),

    /// A request body is not valid.
    #[error("admin request is invalid: {0}")]
    Invalid(String),

    /// A settings file could not be read, written or validated.
    #[error(transparent)]
    Config(#[from] ConfigError),

    /// A repository call failed.
    #[error(transparent)]
    Storage(#[from] StorageError),

    /// A file the admin surface owns could not be read or written.
    #[error("failed to access {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A value the surface needs is absent or malformed.
    #[error("{0}")]
    Internal(String),
}

/// Renders an [`AdminError`] for a log writer, escaping operator-controlled text once.
///
/// [`AdminError`]'s own `Display` stays verbatim (ADR 0022 D4): a path or message it carries
/// can hold control, line-separator or bidi characters, so each log writer passes the error
/// through this wrapper instead. The per-variant rendering keeps one layer: the transparent
/// `Config` variant escapes its inner `ConfigError` through [`EscapedConfigError`], `Io`
/// escapes its path with [`EscapedPath`], and the free-text variants escape their message with
/// [`EscapedStr`]. `Storage` is left as its own `Display` renders it, because `StorageError`
/// already escapes the paths it names (#1453).
pub struct EscapedAdminError<'a>(pub &'a AdminError);

impl fmt::Display for EscapedAdminError<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            AdminError::NotImplemented { module } => {
                write!(formatter, "not implemented in Phase 1 (job 005): {module}")
            }
            AdminError::Unauthorised(message) => write!(
                formatter,
                "admin request is unauthorised: {}",
                EscapedStr(message)
            ),
            AdminError::Invalid(message) => {
                write!(
                    formatter,
                    "admin request is invalid: {}",
                    EscapedStr(message)
                )
            }
            AdminError::Config(error) => EscapedConfigError(error).fmt(formatter),
            AdminError::Storage(error) => write!(formatter, "{error}"),
            AdminError::Io { path, source } => write!(
                formatter,
                "failed to access {}: {}",
                EscapedPath(path),
                EscapedStr(&source.to_string())
            ),
            AdminError::Internal(message) => write!(formatter, "{}", EscapedStr(message)),
        }
    }
}

/// `ConfigError`'s rendering with each of its operator-controlled pieces escaped once.
///
/// `ConfigError`'s `Display` stays verbatim, like [`nostream_config::Issue`]'s (ADR 0022 D4,
/// #1473); this writer mirrors the variant messages with [`EscapedPath`] on paths and
/// [`EscapedStr`] on strings and nested errors.
struct EscapedConfigError<'a>(&'a ConfigError);

impl fmt::Display for EscapedConfigError<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            ConfigError::Read { path, source } => write!(
                formatter,
                "failed to read {}: {}",
                EscapedPath(path),
                EscapedStr(&source.to_string())
            ),
            ConfigError::Parse { path, source } => write!(
                formatter,
                "failed to parse {}: {}",
                EscapedPath(path),
                EscapedStr(&source.to_string())
            ),
            ConfigError::ParseJson { path, source } => write!(
                formatter,
                "failed to parse {}: {}",
                EscapedPath(path),
                EscapedStr(&source.to_string())
            ),
            ConfigError::Typed(source) => write!(
                formatter,
                "settings do not fit the typed schema: {}",
                EscapedStr(&source.to_string())
            ),
            ConfigError::RedactionDroppedSubtree => {
                write!(formatter, "redaction dropped the notifications subtree")
            }
            ConfigError::NotADirectory { path } => write!(
                formatter,
                "settings path {} exists but is not a directory",
                EscapedPath(path)
            ),
            ConfigError::NotAFile { path } => write!(
                formatter,
                "settings file {} exists but is not a regular file",
                EscapedPath(path)
            ),
            ConfigError::StatSettingsPath { path, source } => write!(
                formatter,
                "settings path {} could not be inspected: {}",
                EscapedPath(path),
                EscapedStr(&source.to_string())
            ),
            ConfigError::NotAMapping { path } => write!(
                formatter,
                "{} does not contain a settings mapping",
                EscapedPath(path)
            ),
            ConfigError::Write { path, source } => write!(
                formatter,
                "failed to write {}: {}",
                EscapedPath(path),
                EscapedStr(&source.to_string())
            ),
            ConfigError::InvalidBackupFilename => write!(formatter, "Invalid backup filename"),
            ConfigError::BackupNotFound => write!(formatter, "Backup not found"),
            ConfigError::BackupInvalid { paths } => {
                write!(formatter, "Backup failed validation: {}", EscapedStr(paths))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use serde::de::Error as _;

    use super::*;

    const RAW: &str = "back\n\u{1b}\u{202e}lit\\slash";
    const ESCAPED: &str = r"back\n\u{1b}\u{202e}lit\\slash";

    fn raw_path() -> PathBuf {
        PathBuf::from(RAW)
    }

    fn io_source() -> std::io::Error {
        std::io::Error::other(RAW)
    }

    fn yaml_source() -> serde_yaml::Error {
        serde_yaml::Error::custom(RAW)
    }

    fn json_source() -> serde_json::Error {
        serde_json::Error::custom(RAW)
    }

    #[test]
    fn every_escaped_admin_error_branch_escapes_operator_text_once() {
        let mut cases: Vec<(AdminError, String)> = vec![
            (
                AdminError::Unauthorised(RAW.to_owned()),
                format!("admin request is unauthorised: {ESCAPED}"),
            ),
            (
                AdminError::Invalid(RAW.to_owned()),
                format!("admin request is invalid: {ESCAPED}"),
            ),
            (AdminError::Internal(RAW.to_owned()), ESCAPED.to_owned()),
            (
                AdminError::Io {
                    path: raw_path(),
                    source: io_source(),
                },
                format!("failed to access {ESCAPED}: {ESCAPED}"),
            ),
            (
                AdminError::Config(ConfigError::Read {
                    path: raw_path(),
                    source: io_source(),
                }),
                format!("failed to read {ESCAPED}: {ESCAPED}"),
            ),
            (
                AdminError::Config(ConfigError::Parse {
                    path: raw_path(),
                    source: yaml_source(),
                }),
                format!("failed to parse {ESCAPED}: {ESCAPED}"),
            ),
            (
                AdminError::Config(ConfigError::ParseJson {
                    path: raw_path(),
                    source: json_source(),
                }),
                format!("failed to parse {ESCAPED}: {ESCAPED}"),
            ),
            (
                AdminError::Config(ConfigError::Typed(yaml_source())),
                format!("settings do not fit the typed schema: {ESCAPED}"),
            ),
            (
                AdminError::Config(ConfigError::RedactionDroppedSubtree),
                "redaction dropped the notifications subtree".to_owned(),
            ),
            (
                AdminError::Config(ConfigError::NotADirectory { path: raw_path() }),
                format!("settings path {ESCAPED} exists but is not a directory"),
            ),
            (
                AdminError::Config(ConfigError::NotAFile { path: raw_path() }),
                format!("settings file {ESCAPED} exists but is not a regular file"),
            ),
            (
                AdminError::Config(ConfigError::StatSettingsPath {
                    path: raw_path(),
                    source: io_source(),
                }),
                format!("settings path {ESCAPED} could not be inspected: {ESCAPED}"),
            ),
            (
                AdminError::Config(ConfigError::NotAMapping { path: raw_path() }),
                format!("{ESCAPED} does not contain a settings mapping"),
            ),
            (
                AdminError::Config(ConfigError::Write {
                    path: raw_path(),
                    source: io_source(),
                }),
                format!("failed to write {ESCAPED}: {ESCAPED}"),
            ),
            (
                AdminError::Config(ConfigError::InvalidBackupFilename),
                "Invalid backup filename".to_owned(),
            ),
            (
                AdminError::Config(ConfigError::BackupNotFound),
                "Backup not found".to_owned(),
            ),
            (
                AdminError::Config(ConfigError::BackupInvalid {
                    paths: RAW.to_owned(),
                }),
                format!("Backup failed validation: {ESCAPED}"),
            ),
        ];
        cases.push((
            AdminError::NotImplemented { module: "m" },
            "not implemented in Phase 1 (job 005): m".to_owned(),
        ));

        for (error, expected) in cases {
            let rendered = EscapedAdminError(&error).to_string();
            assert_eq!(rendered, expected, "one escape for {error:?}: {rendered:?}");
            assert_eq!(rendered.lines().count(), 1, "one line: {rendered:?}");
            assert!(
                !rendered.chars().any(char::is_control),
                "no raw control: {rendered:?}"
            );
            assert!(
                !rendered.contains('\u{202e}'),
                "no raw bidi override: {rendered:?}"
            );
            if rendered.contains(ESCAPED) {
                assert!(rendered.contains(r"\n"), "newline escaped: {rendered:?}");
                assert!(
                    !rendered.contains(r"\\n"),
                    "newline escape not doubled: {rendered:?}"
                );
                assert!(rendered.contains(r"\u{1b}"), "ESC escaped: {rendered:?}");
                assert!(
                    !rendered.contains(r"\\u{1b}"),
                    "ESC escape not doubled: {rendered:?}"
                );
                assert!(rendered.contains(r"\u{202e}"), "bidi escaped: {rendered:?}");
                assert!(
                    !rendered.contains(r"\\u{202e}"),
                    "bidi escape not doubled: {rendered:?}"
                );
                assert!(
                    rendered.contains(r"\\slash"),
                    "literal backslash doubled once: {rendered:?}"
                );
                assert!(
                    !rendered.contains(r"\\\\slash"),
                    "literal backslash not doubled twice: {rendered:?}"
                );
                assert!(
                    error.to_string().contains(RAW),
                    "the raw error carries the operator text: {error:?}"
                );
            }
        }
    }
}
