//! The daemon's error type.

use thiserror::Error;

/// Errors raised by `nostreamd`.
#[derive(Debug, Error)]
pub enum DaemonError {
    /// A Phase 1 stub. The module names the call that is not implemented yet.
    #[error("not implemented in Phase 1 (job 005): {module}")]
    NotImplemented { module: &'static str },

    /// A socket or file the daemon needs could not be opened.
    #[error("daemon setup failed: {0}")]
    Setup(String),

    /// The event store the settings name could not be opened: the LMDB backend has no
    /// `--data-dir`, or the backend itself refused (an unreachable Postgres, an unopenable
    /// LMDB root). The daemon refuses to start rather than serve a wire that stores nothing.
    #[error("event store: {0}")]
    Store(String),

    /// `admin.enabled` is true and the console is not under the console root (#1330): the page
    /// or the assets directory is missing. The daemon refuses to start rather than answer `500`
    /// for the page and `404` for each asset only when a browser asks for it.
    #[error(
        "admin console: {} is missing; with admin.enabled the console is served from --console-root (default <cwd>/resources), which must hold admin/dashboard.html and admin/assets/",
        .path.display()
    )]
    ConsoleMissing { path: std::path::PathBuf },

    /// Settings failed validation; the daemon refuses to start.
    #[error("settings invalid: {count} issues")]
    InvalidSettings { count: usize },

    /// Payments are enabled and `SECRET` is unset, empty or the shipped placeholder
    /// (`src/app/app.ts:86-94`). The message is the capture's.
    #[error("Please configure the secret using the SECRET environment variable.")]
    MissingSecret,
}
