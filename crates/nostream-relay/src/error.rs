//! The relay's error type.

use nostream_core::CoreError;
use nostream_storage::StorageError;
use thiserror::Error;

/// Errors raised by `nostream-relay`.
#[derive(Debug, Error)]
pub enum RelayError {
    /// A stub. The module names the call that is not implemented yet and the label on the
    /// item names the job that will fill it.
    #[error("not implemented: {module}")]
    NotImplemented { module: &'static str },

    /// A repository call failed.
    #[error(transparent)]
    Storage(#[from] StorageError),

    /// A core operation failed.
    #[error(transparent)]
    Core(#[from] CoreError),

    /// The rate limiter's in-process store could not be read or written.
    #[error("rate limiter store unavailable: {0}")]
    RateLimiter(String),

    /// Settings the relay needs are missing or malformed.
    #[error("relay configuration: {0}")]
    Configuration(String),

    /// The signed websocket handshake failed.
    #[error("websocket handshake: {0}")]
    Handshake(String),

    /// A NIP-77 negentropy round failed.
    #[error("negentropy: {0}")]
    Negentropy(String),

    /// The reconciliation read budget was closed and cannot admit another read.
    #[error("reconciliation read budget closed")]
    ReconciliationBudgetClosed,
}
