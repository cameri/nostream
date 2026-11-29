//! The event store the daemon serves from, opened once and shared by both doors.
//!
//! `serve` (the relay door) and `mcp_stdio::serve` (the MCP door) call [`open`] with the same
//! inputs, so the two compose the same nine repositories: the relay's six through
//! `nostream_relay::handlers::Stores::from`, the services' eight through
//! `nostream_services::ServiceStores::from`. Neither builds an `unavailable` bundle.
//!
//! The backend is the one the settings name (`eventStore.backend`, Postgres when absent):
//!
//! - **LMDB** lives at `<--data-dir>/lmdb`, the layout `nostream-cli` and
//!   `migrate pg-to-lmdb --target` use (ADR 0015 D8). There is no default root and no
//!   environment variable for one, so the daemon refuses to start without the flag, with the
//!   CLI's message.
//! - **Postgres** is the `DB_*` family read from the process environment, `DB_URI` winning
//!   (`PostgresBackend::from_lookup`). It dials at open, so an unreachable server fails the
//!   start instead of the first REQ. The daemon does not apply migrations: the schema is the
//!   operator's step, as it is for the capture (`npm run db:migrate`).
//!
//! Both backends get the loaded settings, which carry the NIP-50 and NIP-56 gates their
//! queries read.

use std::path::Path;
use std::sync::Arc;

use nostream_config::Settings;
use nostream_core::EventStoreBackend;
use nostream_storage::{LmdbBackend, PostgresBackend, Repositories};

use crate::DaemonError;

/// Opens the store `backend` names.
///
/// `lookup` reads the environment (`std::env::var` in the binary); a test passes its own.
pub async fn open<F>(
    backend: EventStoreBackend,
    settings: &Arc<Settings>,
    data_dir: Option<&Path>,
    lookup: &F,
) -> Result<Repositories, DaemonError>
where
    F: Fn(&str) -> Option<String> + Sync,
{
    match backend {
        EventStoreBackend::Lmdb => {
            let Some(root) = data_dir else {
                return Err(DaemonError::Store(
                    "the lmdb backend needs --data-dir <path>".to_owned(),
                ));
            };
            let store = LmdbBackend::open(root)
                .await
                .map_err(|error| DaemonError::Store(error.to_string()))?
                .with_settings(Arc::clone(settings));
            Ok(Repositories::over(store))
        }
        EventStoreBackend::Postgres => {
            let store = PostgresBackend::from_lookup(lookup)
                .await
                .map_err(|error| DaemonError::Store(error.to_string()))?
                .with_settings(Arc::clone(settings));
            Ok(Repositories::over(store))
        }
    }
}
