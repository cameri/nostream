//! The storage error type.

use std::fmt;
use std::path::Path;

use thiserror::Error;

/// Formats a path with control, line-separator, and bidi override characters escaped.
///
/// On Unix the path is walked as bytes, so invalid UTF-8 is escaped as `\xNN` instead of
/// collapsing to `U+FFFD`: two distinct directories must never render alike in a refusal.
#[derive(Debug, Clone, Copy)]
pub struct EscapedPath<'a>(pub &'a Path);

fn needs_escape(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

fn write_escaped_char(formatter: &mut fmt::Formatter<'_>, ch: char) -> fmt::Result {
    // A literal backslash is doubled, so an escaped byte (`\xff`) can never be read as the
    // four characters a directory could really be named `\xff`: the two must not collide.
    if ch == '\\' {
        formatter.write_str("\\\\")
    } else if needs_escape(ch) {
        write!(formatter, "{}", ch.escape_default())
    } else {
        write!(formatter, "{ch}")
    }
}

impl fmt::Display for EscapedPath<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;

            for chunk in self.0.as_os_str().as_bytes().utf8_chunks() {
                for ch in chunk.valid().chars() {
                    write_escaped_char(formatter, ch)?;
                }
                for byte in chunk.invalid() {
                    write!(formatter, "\\x{byte:02x}")?;
                }
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            for ch in self.0.to_string_lossy().chars() {
                write_escaped_char(formatter, ch)?;
            }
            Ok(())
        }
    }
}

/// Formats operator-supplied text with control, line-separator, and bidi override characters
/// escaped.
///
/// The `str` sibling of [`EscapedPath`], for text that is not a path — a settings value or a
/// finding line — so a newline in it cannot forge extra lines on the stream it is written to.
#[derive(Debug, Clone, Copy)]
pub struct EscapedStr<'a>(pub &'a str);

impl fmt::Display for EscapedStr<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for ch in self.0.chars() {
            write_escaped_char(formatter, ch)?;
        }
        Ok(())
    }
}

/// Why an existing LMDB store directory was refused before opening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreDirectoryIssue {
    /// The store directory path itself is a symbolic link rather than a real directory.
    Symlink,
    /// The store directory path exists but is not a directory.
    NotADirectory,
    /// The store directory is owned by a different user than the running process.
    WrongOwner { owner: u32, caller: u32 },
    /// The store directory's mode admits group or other access (`mode & 0o077 != 0`).
    GroupOrOtherAccess { mode: u32 },
}

impl fmt::Display for StoreDirectoryIssue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Symlink => write!(
                formatter,
                "is a symlink: the store directory must be a real directory"
            ),
            Self::NotADirectory => write!(
                formatter,
                "is not a directory: the store directory must be a directory"
            ),
            Self::WrongOwner { owner, caller } => write!(
                formatter,
                "is owned by uid {owner}, not by the running user (uid {caller}): the store \
                 directory must be owned by this user"
            ),
            Self::GroupOrOtherAccess { mode } => write!(
                formatter,
                "has mode {mode:04o}: the store directory must admit no group or other access \
                 (0700)"
            ),
        }
    }
}

/// Errors raised by `nostream-storage`.
#[derive(Debug, Error)]
pub enum StorageError {
    /// A Phase 1 stub. The module names the call that is not implemented yet.
    #[error("not implemented in Phase 1 (job 005): {module}")]
    NotImplemented { module: &'static str },

    /// The event id already exists, which is the capture's `events_event_id_unique`
    /// violation (`crates/nostream-storage/migrations/20220524153400_create_events_table.sql:3`).
    /// The two arms that catch it answer `rejected: event already exists`
    /// (`replaceable-event-strategy.ts:27`, `contact-list-event-strategy.ts:45`); every other
    /// failure is not a policy answer.
    #[error("the event id already exists")]
    DuplicateEvent,

    /// A database operation failed. The driver's message names the statement class for an
    /// operator; callers must not match on its text, and a handler must never forward it.
    /// Present only with the `postgres` feature, so the crate's error type names no
    /// backend's driver in a build that does not link one.
    #[cfg(feature = "postgres")]
    #[error("database operation failed: {0}")]
    Database(#[from] sqlx::Error),

    /// The embedded migrator could not apply the schema (with the `postgres` feature).
    #[cfg(feature = "postgres")]
    #[error("database migration failed: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    /// The Postgres source carries a schema older than this build reads. The copy checks the
    /// additive settlement-history column before moving any row, so an un-migrated source is
    /// refused rather than failing after earlier tables were already checkpointed.
    #[cfg(feature = "postgres")]
    #[error(
        "the source schema is older than this copy requires: {missing} is missing. Apply the \
         embedded Postgres migrations through \
         20261220120000_add_peering_payment_settlement_history.sql to the source while the relay \
         is stopped, then re-run the copy"
    )]
    OutdatedSource { missing: &'static str },

    /// A caller violated a repository precondition.
    #[error("invalid argument: {message}")]
    InvalidArgument { message: &'static str },

    /// A column held a value the row type cannot represent, such as an unknown enum
    /// spelling or a malformed tag document.
    #[error("{table}.{column} holds a value the row type cannot represent: {value}")]
    InvalidRow {
        table: &'static str,
        column: &'static str,
        value: String,
    },

    /// An integer column held a value outside its Rust range (a negative kind, an id that
    /// is not 32 bytes).
    #[error("{column} is out of range: {value}")]
    ValueOutOfRange { column: &'static str, value: String },

    /// An LMDB environment or transaction failed.
    #[cfg(feature = "lmdb")]
    #[error("lmdb operation failed: {0}")]
    Lmdb(#[from] heed::Error),

    /// An existing LMDB store predates one or more named databases this build creates.
    ///
    /// `open_existing` is read-only and never creates missing databases. A writable open with
    /// the current version creates them in one transaction, so this refusal names both the
    /// absent databases and that prerequisite rather than turning verification into a write.
    /// The prerequisite is an initialization-only open through `LmdbBackend::open` with the
    /// relay stopped, not daemon startup: `nostreamd` writes `relay.restarted` into the
    /// manifest-covered `notification_outbox` before serving, and its `--data-dir` does not
    /// select LMDB.
    #[cfg(feature = "lmdb")]
    #[error(
        "{}: the store is from an older version and is missing named databases this build \
         requires ({}). Verification is read-only and never creates databases. Upgrade \
         prerequisite: open the store once with a writable build of the current version via \
         `LmdbBackend::open` (an initialization-only writable open with the relay stopped, not \
         `--verify` and not `nostreamd`: its startup enqueues `relay.restarted` into the \
         manifest-covered `notification_outbox`) to create them, then re-run verification",
        EscapedPath(path),
        missing
    )]
    OutdatedStore {
        path: std::path::PathBuf,
        missing: String,
    },

    /// An LMDB environment could not be opened at the requested path.
    #[cfg(feature = "lmdb")]
    #[error(
        "failed to open the lmdb environment at {}: {source}",
        EscapedPath(path)
    )]
    OpenLmdb {
        path: std::path::PathBuf,
        #[source]
        source: heed::Error,
    },

    /// An LMDB blocking task was cancelled before it returned (the runtime is shutting down).
    #[cfg(feature = "lmdb")]
    #[error("the lmdb task did not finish")]
    LmdbTaskCancelled,

    /// A delete stopped after some of its batches had committed. `deleted` is the rows that are
    /// gone, and it is in the message because the caller's own number never arrives: the rows a
    /// failed run removed are exactly what an operator cannot re-derive from the error alone.
    ///
    /// The LMDB arm of [`EventRepository::delete_by_criteria`] is the only producer — it commits
    /// one batch per transaction so a relay sharing the store keeps its writer — while the
    /// Postgres arm deletes in one statement and cannot stop half-way.
    ///
    /// [`EventRepository::delete_by_criteria`]:
    /// crate::repositories::EventRepository::delete_by_criteria
    #[error("{deleted} events were deleted before the failure: {cause}")]
    Partial {
        deleted: u64,
        #[source]
        cause: Box<StorageError>,
    },

    /// A value must be valid UTF-8 to be stored through the string codecs.
    #[error("lmdb values must be valid utf-8")]
    NotUtf8,

    /// The file that serialises the search-index rebuild between processes could not be
    /// opened or locked (ADR 0012 D9, amended by #1206).
    #[cfg(feature = "lmdb")]
    #[error("failed to lock {path} for the search index check: {source}")]
    RebuildLock {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The environment's data directory could not be created.
    #[error("failed to create {}: {source}", EscapedPath(path))]
    CreateDirectory {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The store directory failed verification before opening.
    #[error("{}: {issue}", EscapedPath(path))]
    InsecureStoreDirectory {
        path: std::path::PathBuf,
        issue: StoreDirectoryIssue,
    },

    /// The process's effective user id could not be read or parsed.
    #[cfg(feature = "lmdb")]
    #[error("failed to read effective uid from {}: {source}", EscapedPath(path))]
    EffectiveUid {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// An inherited backend env var named a backend that does not exist
    /// (`src/utils/event-store.ts` `Unsupported ${source} "${value}"`).
    #[error("Unsupported {env} \"{value}\". Supported backends: postgres, lmdb")]
    UnsupportedBackend { value: String, env: &'static str },

    /// The LMDB backend was selected without `--data-dir <path>`.
    #[error("the lmdb backend needs --data-dir <path>")]
    MissingDataDir,

    /// The selected backend feature was compiled out of `nostream-storage`.
    #[error("the {backend} backend is not enabled in this build")]
    BackendNotEnabled { backend: &'static str },
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic)]

    use super::*;

    #[test]
    fn an_invalid_row_names_its_column_and_value() {
        let error = StorageError::InvalidRow {
            table: "invoices",
            column: "status",
            value: "refunded".to_owned(),
        };
        assert_eq!(
            error.to_string(),
            "invoices.status holds a value the row type cannot represent: refunded"
        );
    }

    #[test]
    fn an_out_of_range_value_names_the_column() {
        let error = StorageError::ValueOutOfRange {
            column: "event_kind",
            value: "-1".to_owned(),
        };
        assert_eq!(error.to_string(), "event_kind is out of range: -1");
    }

    #[test]
    fn an_invalid_argument_carries_the_capture_message() {
        let error = StorageError::InvalidArgument {
            message: "Filters cannot be empty",
        };
        assert_eq!(
            error.to_string(),
            "invalid argument: Filters cannot be empty"
        );
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn a_database_error_keeps_the_drivers_message() {
        let error = StorageError::from(sqlx::Error::RowNotFound);
        assert_eq!(
            error.to_string(),
            "database operation failed: no rows returned by a query that expected to return at least one row"
        );
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn an_outdated_source_names_the_missing_column_and_upgrade() {
        let error = StorageError::OutdatedSource {
            missing: "peering_payments.settled_invoice_ids",
        };
        assert_eq!(
            error.to_string(),
            "the source schema is older than this copy requires: \
             peering_payments.settled_invoice_ids is missing. Apply the embedded Postgres \
             migrations through 20261220120000_add_peering_payment_settlement_history.sql to \
             the source while the relay is stopped, then re-run the copy"
        );
    }

    #[test]
    fn a_duplicate_event_says_so_for_an_operator() {
        assert_eq!(
            StorageError::DuplicateEvent.to_string(),
            "the event id already exists"
        );
    }

    #[cfg(feature = "lmdb")]
    #[test]
    fn an_outdated_store_names_the_missing_databases_and_upgrade_prerequisite() {
        let error = StorageError::OutdatedStore {
            path: std::path::PathBuf::from("/var/lib/nostream/lmdb"),
            missing: "peering_payments, peering_payments_by_status_period_end".to_owned(),
        };
        assert_eq!(
            error.to_string(),
            "/var/lib/nostream/lmdb: the store is from an older version and is missing named \
             databases this build requires (peering_payments, \
             peering_payments_by_status_period_end). Verification is read-only and never creates \
             databases. Upgrade prerequisite: open the store once with a writable build of the \
             current version via `LmdbBackend::open` (an initialization-only writable open with \
             the relay stopped, not `--verify` and not `nostreamd`: its startup enqueues \
             `relay.restarted` into the manifest-covered `notification_outbox`) to create them, \
             then re-run verification"
        );
    }

    #[test]
    fn a_partial_delete_names_the_rows_it_deleted() {
        // `nostream clean-db` prints this string as its one bare line at exit 1 (via
        // `CliError::reported_line`), so the count reaching an operator is this assertion.
        let error = StorageError::Partial {
            deleted: 4_000,
            cause: Box::new(StorageError::InvalidRow {
                table: "events",
                column: "value",
                value: "expected value".to_owned(),
            }),
        };
        assert_eq!(
            error.to_string(),
            "4000 events were deleted before the failure: events.value holds a value the row type \
             cannot represent: expected value"
        );
    }

    #[test]
    fn an_insecure_store_directory_names_the_path_and_reason() {
        let path = std::path::PathBuf::from("/var/lib/nostream/lmdb");

        let mode_error = StorageError::InsecureStoreDirectory {
            path: path.clone(),
            issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o755 },
        };
        assert_eq!(
            mode_error.to_string(),
            "/var/lib/nostream/lmdb: has mode 0755: the store directory must admit no group or \
             other access (0700)"
        );

        let setgid_mode_error = StorageError::InsecureStoreDirectory {
            path: path.clone(),
            issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o2755 },
        };
        assert!(setgid_mode_error.to_string().contains("has mode 2755"));

        let symlink_error = StorageError::InsecureStoreDirectory {
            path: path.clone(),
            issue: StoreDirectoryIssue::Symlink,
        };
        assert!(symlink_error.to_string().contains("is a symlink"));

        let non_dir_error = StorageError::InsecureStoreDirectory {
            path: path.clone(),
            issue: StoreDirectoryIssue::NotADirectory,
        };
        assert!(non_dir_error.to_string().contains("is not a directory"));

        let owner_error = StorageError::InsecureStoreDirectory {
            path,
            issue: StoreDirectoryIssue::WrongOwner {
                owner: 1000,
                caller: 0,
            },
        };
        assert!(
            owner_error
                .to_string()
                .contains("is owned by uid 1000, not by the running user (uid 0)")
        );

        let control_path =
            std::path::PathBuf::from("/tmp/store\nnostreamd: ready\r\x1b[31m\u{2028}\u{202e}/lmdb");
        let control_error = StorageError::InsecureStoreDirectory {
            path: control_path.clone(),
            issue: StoreDirectoryIssue::GroupOrOtherAccess { mode: 0o755 },
        };
        let rendered = control_error.to_string();
        assert_eq!(
            rendered.lines().count(),
            1,
            "control characters in paths must not forge extra lines: {rendered:?}"
        );
        assert!(
            !rendered.chars().any(needs_escape),
            "no raw control, line-separator, or bidi characters may reach terminal output: \
             {rendered:?}"
        );
        assert!(
            rendered.contains(r"/tmp/store\nnostreamd: ready\r\u{1b}[31m\u{2028}\u{202e}/lmdb")
        );
        assert!(
            matches!(
                control_error,
                StorageError::InsecureStoreDirectory { ref path, .. } if path == &control_path
            ),
            "typed error retains the original PathBuf"
        );
    }

    #[cfg(feature = "lmdb")]
    #[test]
    fn open_lmdb_error_escapes_control_and_bidi_characters_in_path() {
        let normal = StorageError::OpenLmdb {
            path: std::path::PathBuf::from("/var/lib/nostream/lmdb"),
            source: heed::Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "not found",
            )),
        };
        assert_eq!(
            normal.to_string(),
            "failed to open the lmdb environment at /var/lib/nostream/lmdb: not found"
        );

        let control = StorageError::OpenLmdb {
            path: std::path::PathBuf::from("/tmp/store\nforged\u{202e}/lmdb"),
            source: heed::Error::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "denied",
            )),
        };
        let rendered = control.to_string();
        assert_eq!(rendered.lines().count(), 1, "{rendered:?}");
        assert!(!rendered.chars().any(needs_escape), "{rendered:?}");
        assert!(rendered.contains(r"/tmp/store\nforged\u{202e}/lmdb"));

        let uid_error = StorageError::EffectiveUid {
            path: std::path::PathBuf::from("/proc/self/status"),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        };
        assert_eq!(
            uid_error.to_string(),
            "failed to read effective uid from /proc/self/status: denied"
        );

        let create_error = StorageError::CreateDirectory {
            path: std::path::PathBuf::from("/tmp/store\nforged\u{202e}/lmdb"),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        };
        let create_rendered = create_error.to_string();
        assert_eq!(create_rendered.lines().count(), 1, "{create_rendered:?}");
        assert!(
            !create_rendered.chars().any(needs_escape),
            "{create_rendered:?}"
        );
        assert!(create_rendered.contains(r"/tmp/store\nforged\u{202e}/lmdb"));
    }

    #[test]
    fn escaped_str_escapes_control_and_bidi_characters() {
        let plain = "eventStore.backend=lmdb would serve postgres";
        assert_eq!(
            EscapedStr(plain).to_string(),
            plain,
            "printable ASCII without a quote or backslash is identity"
        );

        let newline = "lmdb\nnostreamd: settings valid: 0 issues";
        let rendered = EscapedStr(newline).to_string();
        assert_eq!(rendered.lines().count(), 1, "{rendered:?}");
        assert!(!rendered.chars().any(needs_escape), "{rendered:?}");
        assert!(
            rendered.contains(r"lmdb\nnostreamd: settings valid: 0 issues"),
            "{rendered:?}"
        );

        assert_eq!(EscapedStr(r"a\b").to_string(), r"a\\b");

        let bidi = EscapedStr("\u{202e}lmdb").to_string();
        assert!(!bidi.chars().any(needs_escape), "{bidi:?}");
        assert!(bidi.starts_with('\\'), "{bidi:?}");
    }

    #[cfg(unix)]
    #[test]
    fn escaped_path_keeps_two_invalid_byte_paths_distinct() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let one = EscapedPath(Path::new(OsStr::from_bytes(b"/tmp/store\xff/lmdb")));
        let other = EscapedPath(Path::new(OsStr::from_bytes(b"/tmp/store\xfe/lmdb")));

        assert_eq!(one.to_string(), r"/tmp/store\xff/lmdb");
        assert_eq!(other.to_string(), r"/tmp/store\xfe/lmdb");
        assert_ne!(
            one.to_string(),
            other.to_string(),
            "lossy rendering would make two distinct directories indistinguishable"
        );
        assert!(
            !one.to_string().chars().any(char::is_control),
            "an invalid byte must not reach the terminal raw"
        );

        // A directory really named with the four characters `\xff` must not render as the
        // escaped byte: a literal backslash is doubled, so the two readings stay apart.
        let literal = EscapedPath(Path::new(r"/tmp/store\xff/lmdb"));
        assert_eq!(literal.to_string(), r"/tmp/store\\xff/lmdb");
        assert_ne!(
            literal.to_string(),
            one.to_string(),
            "an escaped byte and the characters spelling it must differ"
        );
    }
}
