//! The store the CLI opens, from the settings' `eventStore.backend` and the command's
//! `--data-dir`.
//!
//! `nostream-cli` is a front end over the store, not a worker: it reads the settings the daemon
//! would read, opens the backend they name and closes it when the command is done. The LMDB
//! store is `<data-dir>/lmdb` — the same layout `migrate pg-to-lmdb --target` writes
//! (`crates/nostream-storage/src/backend.rs:47-52`) — and Postgres is the `DB_*` family, with
//! `DB_URI` winning when both are set (`src/database/client.ts`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nostream_config::Settings;
use nostream_core::EventStoreBackend;
use nostream_storage::repositories::{
    EventRepository, InviteCodeRepository, InvoiceRepository, UserRepository,
};
use nostream_storage::{Repositories, StorageError, backend};

use crate::env_file::Environment;
use crate::error::CliError;

/// An opened store: the repositories of whichever shipped backend the settings name.
///
/// The nine handles are `nostream_storage::Repositories`, the same the daemon builds its
/// bundles from; the CLI reads four of them, borrowed for the command's lifetime.
#[derive(Debug, Clone)]
pub struct Opened(Repositories);

impl Opened {
    /// The event store, whatever backend answered.
    pub fn events(&self) -> &dyn EventRepository {
        self.0.events.as_ref()
    }

    /// The invite-code store.
    pub fn invites(&self) -> &dyn InviteCodeRepository {
        self.0.invites.as_ref()
    }

    /// The invoice store.
    pub fn invoices(&self) -> &dyn InvoiceRepository {
        self.0.invoices.as_ref()
    }

    /// The user store.
    pub fn users(&self) -> &dyn UserRepository {
        self.0.users.as_ref()
    }
}

/// The backend the settings name, defaulting to Postgres (`configured_backend`).
pub fn selected_backend(settings: &Settings) -> EventStoreBackend {
    nostream_storage::event_store::configured_backend(settings)
}

/// Whether the environment names a Postgres server at all: `DB_URI` or `DB_HOST`, the two keys
/// whose absence the capture reads as "not configured".
///
/// The connection is assembled once, by
/// `PostgresBackend::from_lookup` over `nostream_storage::postgres`'s `master_options`:
/// `DB_URI` wins over the `DB_*` parts, the parts get the capture's defaults — **`localhost`
/// included**, when no `DB_HOST` is set — and every field reaches `PgConnectOptions` directly,
/// so no URL is composed and no credential is encoded. This presence rule is the CLI's own and
/// is deliberately **narrower** than that assembly: the capture's `DB_URI || DB_HOST` test is
/// what a script sees, so `DB_PORT`/`DB_USER` alone is refused with
/// `PostgreSQL is not configured (set DB_URI or DB_HOST)` rather than dialling the default host.
pub fn postgres_configured(env: &Environment) -> bool {
    env.get("DB_URI").is_some() || env.get("DB_HOST").is_some()
}

/// The path the LMDB store lives at, `<data-dir>/lmdb`.
pub fn lmdb_store_dir(data_dir: &Path) -> PathBuf {
    backend::store_dir(data_dir)
}

/// Opens the store the settings name.
///
/// With the lmdb backend and no `--data-dir` the command fails rather than inventing a root:
/// `the lmdb backend needs --data-dir <path>` (the thrown class, exit 1).
pub async fn open(
    settings: &Settings,
    data_dir: Option<&Path>,
    env: &Environment,
) -> Result<Opened, CliError> {
    let backend = selected_backend(settings);
    if matches!(backend, EventStoreBackend::Postgres) && !postgres_configured(env) {
        return Err(CliError::command(
            "PostgreSQL is not configured (set DB_URI or DB_HOST)",
        ));
    }

    let settings = Arc::new(settings.clone());
    Repositories::open(backend, &settings, data_dir, &|key: &str| env.get(key))
        .await
        .map(Opened)
        .map_err(|error| storage_error(&error))
}

/// Opens the store, but gives up after `budget` — the shape `info` needs, where an unreachable
/// host is reported as a missing number rather than as a failure.
pub async fn open_within(
    settings: &Settings,
    data_dir: Option<&Path>,
    env: &Environment,
    budget: Duration,
) -> Option<Opened> {
    tokio::time::timeout(budget, open(settings, data_dir, env))
        .await
        .ok()?
        .ok()
}

/// Renders a storage failure the way a command reports it.
pub fn storage_error(error: &StorageError) -> CliError {
    CliError::command(error.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn environment(pairs: &[(&str, &str)]) -> Environment {
        let content: String = pairs
            .iter()
            .map(|(key, value)| format!("{key}={value}\n"))
            .collect();
        let file = crate::env_file::parse_values(&content);
        // `Environment::load` reads the process environment first; a test that wants the file
        // layer alone builds the struct it would hold.
        crate::env_file::Environment::from_values(file)
    }

    #[test]
    fn the_presence_rule_is_either_key() {
        assert!(postgres_configured(&environment(&[(
            "DB_URI",
            "postgres://a@b/c"
        )])));
        assert!(postgres_configured(&environment(&[(
            "DB_HOST",
            "db.internal"
        )])));
        // The rule is narrower than the assembly on purpose: `master_options` would default the
        // host to `localhost`, and the capture's `DB_URI || DB_HOST` test — which is what this
        // rule reproduces — refuses the parts alone instead.
        assert!(!postgres_configured(&environment(&[
            ("DB_PORT", "5432"),
            ("DB_USER", "postgres"),
        ])));
    }

    #[tokio::test]
    async fn the_opener_applies_the_nip50_gate() {
        use nostream_core::{Event, EventId, Filter, Kind, Pubkey, Signature};
        use nostream_storage::repositories::{EventRecord, collect_records};

        let root = tempfile::tempdir().expect("tempdir");
        let config_dir = root.path().join("config");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::write(
            config_dir.join("settings.yaml"),
            "eventStore:\n  backend: lmdb\nnip50:\n  enabled: true\n",
        )
        .expect("write settings");
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let paths = crate::config::resolve_paths(&repo_root, Some(&config_dir), &environment(&[]));
        let settings = crate::config::effective_settings(&paths).expect("load settings");

        let data_dir = root.path().join("data");
        std::fs::create_dir_all(&data_dir).expect("data dir");

        let opened = open(&settings, Some(&data_dir), &environment(&[]))
            .await
            .expect("the store opens");

        let mut matching = Event {
            id: EventId::from_byte_array([0; 32]),
            pubkey: Pubkey::from_byte_array([0; 32]),
            created_at: 1_700_000_000,
            kind: Kind(1),
            tags: Vec::new(),
            content: "lightning invoice settled".to_owned(),
            sig: Signature::from_byte_array([0; 64]),
        };
        nostream_core::crypto::sign_event(&[1; 32], &mut matching).expect("sign matching");

        let mut other = Event {
            id: EventId::from_byte_array([0; 32]),
            pubkey: Pubkey::from_byte_array([0; 32]),
            created_at: 1_700_000_001,
            kind: Kind(1),
            tags: Vec::new(),
            content: "ordinary note without target word".to_owned(),
            sig: Signature::from_byte_array([0; 64]),
        };
        nostream_core::crypto::sign_event(&[2; 32], &mut other).expect("sign other");

        opened
            .events()
            .create(&EventRecord::from_event(&matching))
            .await
            .expect("store matching");
        opened
            .events()
            .create(&EventRecord::from_event(&other))
            .await
            .expect("store other");

        let filters = [Filter {
            search: Some("lightning".to_owned()),
            ..Filter::default()
        }];
        let stream = opened
            .events()
            .find_by_filters(&filters)
            .await
            .expect("search stream opens");
        let found = collect_records(stream)
            .await
            .expect("search query succeeds");

        assert_eq!(found.len(), 1, "only the NIP-50 match must be returned");
        assert_eq!(found[0].event.id, matching.id);
    }
}
