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
