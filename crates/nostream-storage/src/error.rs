//! The storage error type.

use thiserror::Error;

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

    /// A named database a caller required is absent from the environment. The migration
    /// tool's verify opens a store it did not create, so a missing database is an error rather
    /// than a new one.
    #[cfg(feature = "lmdb")]
    #[error("the store has no {name} database")]
    MissingDatabase { name: &'static str },

    /// An LMDB environment could not be opened at the requested path.
    #[cfg(feature = "lmdb")]
    #[error("failed to open the lmdb environment at {path}: {source}")]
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
    #[error("failed to create {path}: {source}")]
    CreateDirectory {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// An inherited backend env var named a backend that does not exist
    /// (`src/utils/event-store.ts` `Unsupported ${source} "${value}"`).
    #[error("Unsupported {env} \"{value}\". Supported backends: postgres, lmdb")]
    UnsupportedBackend { value: String, env: &'static str },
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

    #[test]
    fn a_duplicate_event_says_so_for_an_operator() {
        assert_eq!(
            StorageError::DuplicateEvent.to_string(),
            "the event id already exists"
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
}
