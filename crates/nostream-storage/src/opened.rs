//! One opened backend and the ten repositories it answers for.
//!
//! Every shipped backend implements all ten traits (ADR 0011 and the v4 peering seller
//! ledger), so the caller that opened one hands this out instead of matching on the backend
//! at each accessor. The daemon builds its relay and services bundles from it, and the CLI
//! reads the four it needs through it; neither names a backend again after the open.
//!
//! The remaining capture repository, `user_subscriptions`, has no trait yet (see the crate
//! doc), so it is not here.

use std::path::Path;
use std::sync::Arc;

use nostream_config::Settings;
use nostream_core::EventStoreBackend;

use crate::StorageError;
use crate::repositories::{
    DvmJobRepository, EventRepository, InviteCodeRepository, InvoiceRepository,
    Nip05VerificationRepository, NotificationDeliveryLogRepository, NotificationOutboxRepository,
    PeeringPaymentRepository, ReportRepository, UserRepository,
};

/// The ten repositories of one opened backend, each a handle on the same store.
#[derive(Clone)]
pub struct Repositories {
    pub events: Arc<dyn EventRepository>,
    pub users: Arc<dyn UserRepository>,
    pub invoices: Arc<dyn InvoiceRepository>,
    pub nip05: Arc<dyn Nip05VerificationRepository>,
    pub invites: Arc<dyn InviteCodeRepository>,
    pub dvm_jobs: Arc<dyn DvmJobRepository>,
    pub reports: Arc<dyn ReportRepository>,
    pub notification_outbox: Arc<dyn NotificationOutboxRepository>,
    pub notification_delivery_log: Arc<dyn NotificationDeliveryLogRepository>,
    pub peering_payments: Arc<dyn PeeringPaymentRepository>,
}

impl Repositories {
    /// The ten handles on one backend.
    pub fn over<B>(backend: B) -> Self
    where
        B: EventRepository
            + UserRepository
            + InvoiceRepository
            + Nip05VerificationRepository
            + InviteCodeRepository
            + DvmJobRepository
            + ReportRepository
            + NotificationOutboxRepository
            + NotificationDeliveryLogRepository
            + PeeringPaymentRepository
            + 'static,
    {
        let backend = Arc::new(backend);
        Self {
            events: backend.clone(),
            users: backend.clone(),
            invoices: backend.clone(),
            nip05: backend.clone(),
            invites: backend.clone(),
            dvm_jobs: backend.clone(),
            reports: backend.clone(),
            notification_outbox: backend.clone(),
            notification_delivery_log: backend.clone(),
            peering_payments: backend,
        }
    }

    /// Opens the backend named by `backend` with `settings` attached so every caller — daemon
    /// and CLI alike — runs with the same `nip50`/`nip56` gates.
    pub async fn open<F>(
        backend: EventStoreBackend,
        settings: &Arc<Settings>,
        data_dir: Option<&Path>,
        lookup: &F,
    ) -> Result<Self, StorageError>
    where
        F: Fn(&str) -> Option<String> + Sync,
    {
        match backend {
            EventStoreBackend::Lmdb => {
                #[cfg(feature = "lmdb")]
                {
                    let Some(root) = data_dir else {
                        return Err(StorageError::MissingDataDir);
                    };
                    let store = crate::LmdbBackend::open(root)
                        .await?
                        .with_settings(Arc::clone(settings));
                    Ok(Self::over(store))
                }
                #[cfg(not(feature = "lmdb"))]
                {
                    let _ = (settings, data_dir);
                    Err(StorageError::BackendNotEnabled { backend: "lmdb" })
                }
            }
            EventStoreBackend::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let store = crate::PostgresBackend::from_lookup(lookup)
                        .await?
                        .with_settings(Arc::clone(settings));
                    Ok(Self::over(store))
                }
                #[cfg(not(feature = "postgres"))]
                {
                    let _ = (settings, lookup);
                    Err(StorageError::BackendNotEnabled {
                        backend: "postgres",
                    })
                }
            }
        }
    }
}

impl std::fmt::Debug for Repositories {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Repositories { .. }")
    }
}
