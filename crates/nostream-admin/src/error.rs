//! The admin error type.
//!
//! A controller returns [`AdminError`] and the router's wrapper renders it: an implementation
//! gap is a `NotImplemented` variant (`CLAUDE.md`'s convention for an unwired subsystem),
//! `Invalid` is a typed client error, `Unauthorised` is an authentication failure, and every
//! other variant is a handler failure, which the capture's `withAdminController` turns into
//! `500 {"error":"Internal Server Error"}`.

use std::fmt;
use std::path::PathBuf;

use nostream_config::ConfigError;
use nostream_config::path::PathError;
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
    #[error("admin request is unauthorised")]
    Unauthorised,

    /// A request body or query is not valid.
    #[error("admin request is invalid: {reason}")]
    Invalid { reason: InvalidRequest },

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
    Internal(InternalFailure),
}

/// Why an admin request was rejected.
#[derive(Debug, Error)]
pub enum InvalidRequest {
    /// `windowHours` was not an integer in `[1, max]`.
    #[error("windowHours must be an integer between 1 and {max}")]
    WindowHours { max: i64 },

    /// The `kinds` query parameter is absent or blank.
    #[error("kinds query parameter is required (comma-separated event kinds)")]
    MissingKinds,

    /// The `kinds` query parameter is not a comma-separated list of integers in `[0, 65535]`.
    #[error("kinds must be a comma-separated list of integers between 0 and 65535")]
    MalformedKinds,

    /// More kinds were requested than one query allows.
    #[error("at most {max} kinds are allowed per request")]
    TooManyKinds { max: usize },

    /// A timestamp parameter is not a non-negative unix time in seconds.
    #[error("{field} must be a non-negative unix timestamp in seconds")]
    InvalidTimestamp { field: TimestampField },

    /// `since` was later than `until`.
    #[error("since must be less than or equal to until")]
    SinceAfterUntil,

    /// The requested window exceeded the allowed span.
    #[error("time window must not exceed {max_seconds} seconds")]
    WindowTooLong { max_seconds: i64 },

    /// A settings patch value was not valid YAML.
    #[error("{path}: {source}")]
    YamlValue {
        path: String,
        #[source]
        source: serde_yaml::Error,
    },

    /// A settings patch path could not be set.
    #[error("{path}: {source}")]
    SetPath {
        path: String,
        #[source]
        source: PathError,
    },
}

/// The timestamp query parameter named by an [`InvalidRequest::InvalidTimestamp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimestampField {
    Since,
    Until,
}

impl fmt::Display for TimestampField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Since => "since",
            Self::Until => "until",
        })
    }
}

/// The JSON payload an [`InternalFailure::Json`] serialization failed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonDocument {
    Health,
    Limits,
    Notifications,
    Rows,
    Workers,
    Settings,
    Backups,
}

impl fmt::Display for JsonDocument {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Health => "health",
            Self::Limits => "limits",
            Self::Notifications => "notifications",
            Self::Rows => "rows",
            Self::Workers => "workers",
            Self::Settings => "settings",
            Self::Backups => "backups",
        })
    }
}

/// A failure the admin surface cannot attribute to the caller.
#[derive(Debug, Error)]
pub enum InternalFailure {
    /// The session signer was asked to mint without a configured `SECRET`.
    #[error("the admin session signer has no SECRET")]
    MissingSignerSecret,

    /// A JSON payload could not be serialized.
    #[error("{document} to JSON: {source}")]
    Json {
        document: JsonDocument,
        #[source]
        source: serde_json::Error,
    },

    /// The notifications block could not be serialized as YAML.
    #[error("notifications to YAML: {source}")]
    NotificationsYaml {
        #[source]
        source: serde_yaml::Error,
    },

    /// The notifications path could not be set in the user settings.
    #[error("{path}: {source}")]
    SettingsPath {
        path: String,
        #[source]
        source: PathError,
    },

    /// The blocking settings task failed to join.
    #[error("a blocking admin task failed: {source}")]
    BlockingTaskJoin {
        #[source]
        source: tokio::task::JoinError,
    },

    /// The settings write task failed to join.
    #[error("an admin write task failed: {source}")]
    WriteTaskJoin {
        #[source]
        source: tokio::task::JoinError,
    },

    /// The defaults themselves did not fit the typed schema.
    #[error("settings do not fit: {issue}")]
    SettingsDoNotFit { issue: nostream_config::Issue },

    /// Re-verification did not reach a verified outcome.
    #[error("Re-verification failed")]
    ReVerificationFailed,

    /// The scrypt parameters were refused.
    #[error("scrypt parameters: {source}")]
    ScryptParameters {
        #[source]
        source: scrypt::errors::InvalidParams,
    },

    /// scrypt refused the key derivation.
    #[error("scrypt: {source}")]
    Scrypt {
        #[source]
        source: scrypt::errors::InvalidOutputLen,
    },
}

/// Renders an [`AdminError`] for a log writer, escaping operator-controlled text once.
///
/// [`AdminError`]'s own `Display` stays verbatim (ADR 0022 D4): a path or message it carries
/// can hold control, line-separator or bidi characters, so each log writer passes the error
/// through this wrapper instead. The per-variant rendering keeps one layer: the transparent
/// `Config` variant escapes its inner `ConfigError` through [`EscapedConfigError`], `Io`
/// escapes its path with [`EscapedPath`], and the typed `Invalid`/`Internal` payloads escape
/// their operator-controlled fields with [`EscapedStr`]. `Storage` is left as its own `Display`
/// renders it, because `StorageError` already escapes the paths it names (#1453).
pub struct EscapedAdminError<'a>(pub &'a AdminError);

impl fmt::Display for EscapedAdminError<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            AdminError::NotImplemented { module } => {
                write!(formatter, "not implemented in Phase 1 (job 005): {module}")
            }
            AdminError::Unauthorised => write!(formatter, "admin request is unauthorised"),
            AdminError::Invalid { reason } => {
                write!(
                    formatter,
                    "admin request is invalid: {}",
                    EscapedInvalidRequest(reason)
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
            AdminError::Internal(failure) => EscapedInternalFailure(failure).fmt(formatter),
        }
    }
}

/// `InvalidRequest`'s rendering with each operator-controlled piece escaped once.
struct EscapedInvalidRequest<'a>(&'a InvalidRequest);

impl fmt::Display for EscapedInvalidRequest<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            InvalidRequest::WindowHours { max } => {
                write!(
                    formatter,
                    "windowHours must be an integer between 1 and {max}"
                )
            }
            InvalidRequest::MissingKinds => formatter
                .write_str("kinds query parameter is required (comma-separated event kinds)"),
            InvalidRequest::MalformedKinds => formatter
                .write_str("kinds must be a comma-separated list of integers between 0 and 65535"),
            InvalidRequest::TooManyKinds { max } => {
                write!(formatter, "at most {max} kinds are allowed per request")
            }
            InvalidRequest::InvalidTimestamp { field } => {
                write!(
                    formatter,
                    "{field} must be a non-negative unix timestamp in seconds"
                )
            }
            InvalidRequest::SinceAfterUntil => {
                formatter.write_str("since must be less than or equal to until")
            }
            InvalidRequest::WindowTooLong { max_seconds } => {
                write!(
                    formatter,
                    "time window must not exceed {max_seconds} seconds"
                )
            }
            InvalidRequest::YamlValue { path, source } => write!(
                formatter,
                "{}: {}",
                EscapedStr(path),
                EscapedStr(&source.to_string())
            ),
            InvalidRequest::SetPath { path, source } => write!(
                formatter,
                "{}: {}",
                EscapedStr(path),
                EscapedStr(&source.to_string())
            ),
        }
    }
}

/// `InternalFailure`'s rendering with each operator-controlled piece escaped once.
struct EscapedInternalFailure<'a>(&'a InternalFailure);

impl fmt::Display for EscapedInternalFailure<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            InternalFailure::MissingSignerSecret => {
                formatter.write_str("the admin session signer has no SECRET")
            }
            InternalFailure::Json { document, source } => write!(
                formatter,
                "{document} to JSON: {}",
                EscapedStr(&source.to_string())
            ),
            InternalFailure::NotificationsYaml { source } => write!(
                formatter,
                "notifications to YAML: {}",
                EscapedStr(&source.to_string())
            ),
            InternalFailure::SettingsPath { path, source } => write!(
                formatter,
                "{}: {}",
                EscapedStr(path),
                EscapedStr(&source.to_string())
            ),
            InternalFailure::BlockingTaskJoin { source } => write!(
                formatter,
                "a blocking admin task failed: {}",
                EscapedStr(&source.to_string())
            ),
            InternalFailure::WriteTaskJoin { source } => write!(
                formatter,
                "an admin write task failed: {}",
                EscapedStr(&source.to_string())
            ),
            InternalFailure::SettingsDoNotFit { issue } => write!(
                formatter,
                "settings do not fit: {}",
                EscapedStr(&issue.to_string())
            ),
            InternalFailure::ReVerificationFailed => formatter.write_str("Re-verification failed"),
            InternalFailure::ScryptParameters { source } => write!(
                formatter,
                "scrypt parameters: {}",
                EscapedStr(&source.to_string())
            ),
            InternalFailure::Scrypt { source } => {
                write!(formatter, "scrypt: {}", EscapedStr(&source.to_string()))
            }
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
            ConfigError::InvalidJsonValue { source } => write!(
                formatter,
                "Invalid JSON value: {}",
                EscapedStr(&source.to_string())
            ),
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

    fn join_error() -> tokio::task::JoinError {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            let handle = tokio::spawn(std::future::pending::<()>());
            handle.abort();
            handle
                .await
                .expect_err("the cancelled task joins with an error")
        })
    }

    #[test]
    fn every_escaped_admin_error_branch_escapes_operator_text_once() {
        let blocking_join = join_error();
        let blocking_expected = format!("a blocking admin task failed: {blocking_join}");
        let write_join = join_error();
        let write_expected = format!("an admin write task failed: {write_join}");
        let mut cases: Vec<(AdminError, String)> = vec![
            (
                AdminError::Unauthorised,
                "admin request is unauthorised".to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::WindowHours { max: 720 },
                },
                "admin request is invalid: windowHours must be an integer between 1 and 720"
                    .to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::MissingKinds,
                },
                "admin request is invalid: kinds query parameter is required (comma-separated event kinds)"
                    .to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::MalformedKinds,
                },
                "admin request is invalid: kinds must be a comma-separated list of integers between 0 and 65535"
                    .to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::TooManyKinds { max: 20 },
                },
                "admin request is invalid: at most 20 kinds are allowed per request".to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::InvalidTimestamp {
                        field: TimestampField::Since,
                    },
                },
                "admin request is invalid: since must be a non-negative unix timestamp in seconds"
                    .to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::InvalidTimestamp {
                        field: TimestampField::Until,
                    },
                },
                "admin request is invalid: until must be a non-negative unix timestamp in seconds"
                    .to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::SinceAfterUntil,
                },
                "admin request is invalid: since must be less than or equal to until".to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::WindowTooLong {
                        max_seconds: 7_776_000,
                    },
                },
                "admin request is invalid: time window must not exceed 7776000 seconds".to_owned(),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::YamlValue {
                        path: RAW.to_owned(),
                        source: yaml_source(),
                    },
                },
                format!("admin request is invalid: {ESCAPED}: {ESCAPED}"),
            ),
            (
                AdminError::Invalid {
                    reason: InvalidRequest::SetPath {
                        path: RAW.to_owned(),
                        source: PathError::InvalidSegmentIn(RAW.to_owned()),
                    },
                },
                format!("admin request is invalid: {ESCAPED}: Invalid path segment in: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::MissingSignerSecret),
                "the admin session signer has no SECRET".to_owned(),
            ),
            (
                AdminError::Internal(InternalFailure::Json {
                    document: JsonDocument::Health,
                    source: json_source(),
                }),
                format!("health to JSON: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::Json {
                    document: JsonDocument::Limits,
                    source: json_source(),
                }),
                format!("limits to JSON: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::Json {
                    document: JsonDocument::Notifications,
                    source: json_source(),
                }),
                format!("notifications to JSON: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::Json {
                    document: JsonDocument::Rows,
                    source: json_source(),
                }),
                format!("rows to JSON: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::Json {
                    document: JsonDocument::Workers,
                    source: json_source(),
                }),
                format!("workers to JSON: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::Json {
                    document: JsonDocument::Settings,
                    source: json_source(),
                }),
                format!("settings to JSON: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::Json {
                    document: JsonDocument::Backups,
                    source: json_source(),
                }),
                format!("backups to JSON: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::NotificationsYaml {
                    source: yaml_source(),
                }),
                format!("notifications to YAML: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::SettingsPath {
                    path: RAW.to_owned(),
                    source: PathError::InvalidSegmentIn(RAW.to_owned()),
                }),
                format!("{ESCAPED}: Invalid path segment in: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::BlockingTaskJoin {
                    source: blocking_join,
                }),
                blocking_expected,
            ),
            (
                AdminError::Internal(InternalFailure::WriteTaskJoin {
                    source: write_join,
                }),
                write_expected,
            ),
            (
                AdminError::Internal(InternalFailure::SettingsDoNotFit {
                    issue: nostream_config::Issue::new(RAW, RAW),
                }),
                format!("settings do not fit: {ESCAPED}: {ESCAPED}"),
            ),
            (
                AdminError::Internal(InternalFailure::ReVerificationFailed),
                "Re-verification failed".to_owned(),
            ),
            (
                AdminError::Internal(InternalFailure::ScryptParameters {
                    source: scrypt::errors::InvalidParams,
                }),
                "scrypt parameters: invalid scrypt parameters".to_owned(),
            ),
            (
                AdminError::Internal(InternalFailure::Scrypt {
                    source: scrypt::errors::InvalidOutputLen,
                }),
                "scrypt: invalid output buffer length".to_owned(),
            ),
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
            (
                AdminError::Config(ConfigError::InvalidJsonValue {
                    source: json_source(),
                }),
                format!("Invalid JSON value: {ESCAPED}"),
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

        let yaml_error = AdminError::Invalid {
            reason: InvalidRequest::YamlValue {
                path: RAW.to_owned(),
                source: yaml_source(),
            },
        };
        assert_eq!(
            yaml_error.to_string(),
            format!("admin request is invalid: {RAW}: {RAW}")
        );
        let set_path_error = AdminError::Invalid {
            reason: InvalidRequest::SetPath {
                path: RAW.to_owned(),
                source: PathError::InvalidSegmentIn(RAW.to_owned()),
            },
        };
        assert_eq!(
            set_path_error.to_string(),
            format!("admin request is invalid: {RAW}: Invalid path segment in: {RAW}")
        );
        let settings_path = AdminError::Internal(InternalFailure::SettingsPath {
            path: RAW.to_owned(),
            source: PathError::InvalidSegmentIn(RAW.to_owned()),
        });
        assert_eq!(
            settings_path.to_string(),
            format!("{RAW}: Invalid path segment in: {RAW}")
        );
        let settings_fit = AdminError::Internal(InternalFailure::SettingsDoNotFit {
            issue: nostream_config::Issue::new(RAW, RAW),
        });
        assert_eq!(
            settings_fit.to_string(),
            format!("settings do not fit: {RAW}: {RAW}")
        );
        let invalid_json = AdminError::Config(ConfigError::InvalidJsonValue {
            source: json_source(),
        });
        assert_eq!(
            invalid_json.to_string(),
            format!("Invalid JSON value: {RAW}")
        );
    }
}
