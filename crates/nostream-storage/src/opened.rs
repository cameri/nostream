//! One opened backend and the ten repositories it answers for.
//!
//! Every shipped backend implements all ten traits (ADR 0011 and the v4 peering seller
//! ledger), so the caller that opened one hands this out instead of matching on the backend
//! at each accessor. The daemon builds its relay and services bundles from it, and the CLI
//! reads the four it needs through it; neither names a backend again after the open.
//!
//! The remaining capture repository, `user_subscriptions`, has no trait yet (see the crate
//! doc), so it is not here.

use std::sync::Arc;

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
}

impl std::fmt::Debug for Repositories {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Repositories { .. }")
    }
}
