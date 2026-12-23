//! Errors that abort a settings load. Validation findings are not errors: they are
//! [`crate::Issue`] values, because the capture's validator never throws.

use std::path::PathBuf;

use thiserror::Error;

/// A settings file could not be read, parsed or interpreted.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// A settings or defaults file could not be read.
    #[error("failed to read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A YAML or JSON file is not valid.
    #[error("failed to parse {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_yaml::Error,
    },

    /// A JSON settings file is not valid.
    #[error("failed to parse {path}: {source}")]
    ParseJson {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// The document is valid YAML but does not fit the typed schema.
    #[error("settings do not fit the typed schema: {0}")]
    Typed(#[from] serde_yaml::Error),

    /// The redaction walk dropped a subtree it was handed; never expected.
    #[error("redaction dropped the notifications subtree")]
    RedactionDroppedSubtree,

    /// The configured settings location exists but is not a directory.
    #[error("settings path {path} exists but is not a directory")]
    NotADirectory { path: std::path::PathBuf },

    /// A settings file path exists but is not a regular file (a directory, a FIFO, a device).
    /// A finding, not absence: the capture `existsSync`-es the path and then fails on the read.
    #[error("settings file {path} exists but is not a regular file")]
    NotAFile { path: std::path::PathBuf },

    /// The configured settings location could not be stat-ed (unreadable parent, symlink
    /// loop, permission denied) — treated as a finding, not as absence.
    #[error("settings path {path} could not be inspected: {source}")]
    StatSettingsPath {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The defaults document is not a mapping.
    #[error("{path} does not contain a settings mapping")]
    NotAMapping { path: PathBuf },

    /// A settings document could not be written, backed up or audited.
    #[error("failed to write {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// A restore named a file the backups directory never holds.
    #[error("Invalid backup filename")]
    InvalidBackupFilename,

    /// A restore named a well-formed backup that is not there.
    #[error("Backup not found")]
    BackupNotFound,

    /// A restored backup does not validate over the defaults.
    #[error("Backup failed validation: {paths}")]
    BackupInvalid { paths: String },

    /// A JSON value in the settings editor does not parse.
    #[error("Invalid JSON value: {source}")]
    InvalidJsonValue {
        #[source]
        source: serde_json::Error,
    },
}
