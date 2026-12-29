//! The nine capture trait implementations plus the v4 peering payment ledger on
//! [`PostgresBackend`], and the repository traits the serializable [`PostgresTransaction`]
//! carries.

use nostream_core::{EventId, Filter, Kind, Pubkey};

use super::{
    PostgresBackend, PostgresTransaction, events, invoices, metadata, notifications,
    peering_payments, users,
};
use crate::error::StorageError;
use crate::repositories::{
    ActionableTarget, CreateInviteCodeOptions, DeliveryLogEntry, DeliveryLogFilters, DvmJob,
    DvmJobRepository, DvmJobUpdate, EmptyTagRule, EventCleanCriteria, EventPurgeCounts,
    EventRecord, EventRepository, EventRetentionOptions, InviteCode, InviteCodeRepository, Invoice,
    InvoiceRepository, InvoiceStatus, NewDeliveryLogEntry, NewReport, Nip05Verification,
    Nip05VerificationRepository, NotificationDeliveryLogRepository, NotificationOutboxRepository,
    OutboxMessage, OutboxPayload, PeeringPayment, PeeringPaymentCursor, PeeringPaymentRepository,
    PeeringSettlementOutcome, QueryStream, ReconciliationItem, ReconciliationRead, Report,
    ReportRepository, ScanCursor, SearchRule, StorageFuture, StreamedEvent, User, UserPatch,
    UserRepository,
};

impl EventRepository for PostgresBackend {
    fn create<'a>(&'a self, record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async move { events::create(&self.master, record, self.now()).await })
    }

    fn create_many<'a>(&'a self, records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async move { events::create_many(&self.master, records, self.now()).await })
    }

    fn upsert<'a>(&'a self, record: &'a EventRecord) -> StorageFuture<'a, u64> {
        Box::pin(async move { events::upsert(&self.master, record, self.now()).await })
    }

    fn upsert_many<'a>(&'a self, records: &'a [EventRecord]) -> StorageFuture<'a, u64> {
        Box::pin(async move { events::upsert_many(&self.master, records, self.now()).await })
    }

    fn find_by_filters<'a>(
        &'a self,
        filters: &'a [Filter],
    ) -> StorageFuture<'a, QueryStream<'a, StreamedEvent>> {
        Box::pin(async move {
            let gates = self.gates();
            events::find_by_filters(&self.reader, filters, &gates)
        })
    }

    fn count_by_filters<'a>(&'a self, filters: &'a [Filter]) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let gates = self.gates();
            events::count_by_filters(&self.reader, filters, &gates, self.now_secs()).await
        })
    }

    fn primary_pool_capacity(&self) -> Option<u32> {
        Some(self.master.options().get_max_connections())
    }

    fn find_reconciliation_items<'a>(
        &'a self,
        filter: &'a Filter,
    ) -> StorageFuture<'a, QueryStream<'a, ReconciliationItem>> {
        Box::pin(async move {
            let gates = self.gates();
            events::find_reconciliation_items(&self.reader, filter, &gates, self.now_secs())
        })
    }

    fn open_reconciliation_read<'a>(
        &'a self,
        filter: &'a Filter,
        max_items: u64,
    ) -> StorageFuture<'a, ReconciliationRead<'a>> {
        Box::pin(async move {
            let gates = self.gates();
            // NIP-77 exposes event ids, and deletion/moderation commits land on the primary.
            // Replica lag must not let a stale read state or a stale snapshot survive (#1690).
            events::open_reconciliation_read(
                &self.master,
                filter,
                max_items,
                &gates,
                self.now_secs(),
            )
            .await
        })
    }

    fn open_reconciliation_revalidation<'a>(
        &'a self,
        filter: &'a Filter,
        candidates: &'a [EventId],
    ) -> StorageFuture<'a, ReconciliationRead<'a>> {
        Box::pin(async move {
            let gates = self.gates();
            // Authoritative visibility check: use the primary that accepted the deletion or
            // moderation write, never a potentially lagging read replica (#1690).
            events::open_reconciliation_revalidation(
                &self.master,
                filter,
                &gates,
                self.now_secs(),
                candidates,
            )
            .await
        })
    }

    fn find_stored<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<EventRecord>> {
        Box::pin(async move { events::find_stored(&self.master, id).await })
    }

    fn find_stored_replaceable<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        kind: Kind,
    ) -> StorageFuture<'a, Option<ReconciliationItem>> {
        Box::pin(async move { events::find_stored_replaceable(&self.master, pubkey, kind).await })
    }

    fn delete_by_pubkey_and_ids<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        ids: &'a [EventId],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            events::delete_by_pubkey_and_ids(&self.master, pubkey, ids, self.now()).await
        })
    }

    /// Postgres answers a search filter with `to_tsvector(@@) plainto_tsquery` when NIP-50 is
    /// enabled (`sql.rs:317-323`), and with no text predicate at all when it is not — in which
    /// case the relay's own matcher is what decides, which is `SubstringTerms`.
    fn search_rule(&self) -> SearchRule {
        match self.gates().nip50 {
            Some(gate) => SearchRule::ToTsvector {
                language: gate.language,
            },
            None => SearchRule::SubstringTerms,
        }
    }

    /// Postgres answers a tag criterion from `event_tags` (`sql.rs:347-354`), and that table
    /// holds no empty value: its trigger inserts a row only where `tag_value <> ''`
    /// (`migrations/20261207120000_store_event_tags_decoded.sql:21`), so `tag_value = ANY('{""}')`
    /// matches nothing while `Filter::matches` accepts `["d", ""]`.
    fn empty_tag_rule(&self) -> EmptyTagRule {
        EmptyTagRule::IndexesNoEmptyValue
    }

    /// Postgres drops a row an actionable report names inside `find_by_filters` when the NIP-56
    /// gate is on (`sql.rs:291-296`), so the gate is the capability: with it on the stream may
    /// have withheld rows the relay's own matcher would accept.
    fn suppresses_rows(&self) -> bool {
        self.gates().nip56
    }

    fn delete_by_addresses<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        addresses: &'a [(Kind, String)],
        not_after: i64,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            events::delete_by_addresses(&self.master, pubkey, addresses, not_after, self.now())
                .await
        })
    }

    fn delete_by_pubkey_except_kinds<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        excluded_kinds: &'a [Kind],
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            events::delete_by_pubkey_except_kinds(&self.master, pubkey, excluded_kinds, self.now())
                .await
        })
    }

    fn has_active_request_to_vanish<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move { events::has_active_request_to_vanish(&self.reader, pubkey).await })
    }

    fn delete_expired_and_retained<'a>(
        &'a self,
        options: &'a EventRetentionOptions,
    ) -> StorageFuture<'a, EventPurgeCounts> {
        Box::pin(async move {
            events::delete_expired_and_retained(&self.master, options, self.now_secs()).await
        })
    }

    fn scan_live<'a>(
        &'a self,
        after: Option<ScanCursor>,
        limit: u64,
    ) -> StorageFuture<'a, QueryStream<'a, EventRecord>> {
        Box::pin(async move { events::scan_live(&self.reader, after, limit, self.now_secs()) })
    }

    // On the **master**, where `delete_by_criteria` writes: the reader may lag, and a dry run's
    // number is part of a destructive command's contract, so it must describe the rows the
    // delete will actually remove (`repositories.rs`'s `count_by_criteria` doc).
    fn count_by_criteria<'a>(&'a self, criteria: &'a EventCleanCriteria) -> StorageFuture<'a, u64> {
        Box::pin(async move { events::count_by_criteria(&self.master, criteria).await })
    }

    fn delete_by_criteria<'a>(
        &'a self,
        criteria: &'a EventCleanCriteria,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move { events::delete_by_criteria(&self.master, criteria).await })
    }

    fn delete_all_events(&self) -> StorageFuture<'_, ()> {
        Box::pin(async move { events::delete_all_events(&self.master).await })
    }
}

impl InvoiceRepository for PostgresBackend {
    fn find_by_id<'a>(&'a self, id: &'a str) -> StorageFuture<'a, Option<Invoice>> {
        Box::pin(async move { invoices::find_by_id(&self.master, id).await })
    }

    fn upsert<'a>(&'a self, invoice: &'a Invoice) -> StorageFuture<'a, u64> {
        Box::pin(async move { invoices::upsert(&self.master, invoice, self.now()).await })
    }

    fn update_status<'a>(
        &'a self,
        id: &'a str,
        status: InvoiceStatus,
    ) -> StorageFuture<'a, Option<Invoice>> {
        Box::pin(async move { invoices::update_status(&self.master, id, status, self.now()).await })
    }

    fn confirm_invoice<'a>(
        &'a self,
        invoice_id: &'a str,
        amount_received: i64,
        confirmed_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let mut transaction = self
                .master
                .begin_with("BEGIN ISOLATION LEVEL SERIALIZABLE")
                .await?;
            invoices::confirm_invoice(&mut *transaction, invoice_id, amount_received, confirmed_at)
                .await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn find_pending_invoices<'a>(
        &'a self,
        offset: u64,
        limit: u64,
    ) -> StorageFuture<'a, Vec<Invoice>> {
        Box::pin(async move { invoices::find_pending_invoices(&self.master, offset, limit).await })
    }
}

impl PeeringPaymentRepository for PostgresBackend {
    fn find_by_peer<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<PeeringPayment>> {
        Box::pin(async move { peering_payments::find_by_peer(&self.master, pubkey).await })
    }

    fn ensure_row<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, ()> {
        Box::pin(async move { peering_payments::ensure_row(&self.master, pubkey).await })
    }

    fn lock_by_peer<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<PeeringPayment>> {
        Box::pin(async move { peering_payments::lock_by_peer(&self.master, pubkey).await })
    }

    fn save<'a>(&'a self, payment: &'a PeeringPayment) -> StorageFuture<'a, PeeringPayment> {
        Box::pin(async move { peering_payments::save(&self.master, payment, self.now()).await })
    }

    fn settle_invoice<'a>(
        &'a self,
        peer_pubkey: &'a Pubkey,
        invoice_id: &'a str,
        amount_paid_msats: i64,
        term_amount_msats: i64,
        term_period_seconds: i32,
        settled_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, PeeringSettlementOutcome> {
        Box::pin(async move {
            let now = self.now();
            // A concurrent settlement of the same invoice can commit between this transaction's
            // snapshot and its `FOR UPDATE` lock, which PostgreSQL reports as SQLSTATE 40001.
            // Retry the whole serializable transaction so the next attempt reads the committed
            // settlement and returns `Duplicate` instead of failing the callback.
            const ATTEMPTS: usize = 3;
            let mut attempt = 1;
            loop {
                let result: Result<PeeringSettlementOutcome, StorageError> = async {
                    let mut transaction = self
                        .master
                        .begin_with("BEGIN ISOLATION LEVEL SERIALIZABLE")
                        .await?;
                    let outcome = peering_payments::settle_invoice(
                        &mut transaction,
                        peer_pubkey,
                        invoice_id,
                        amount_paid_msats,
                        term_amount_msats,
                        term_period_seconds,
                        settled_at,
                        now,
                    )
                    .await?;
                    transaction.commit().await?;
                    Ok(outcome)
                }
                .await;

                match result {
                    Ok(outcome) => return Ok(outcome),
                    Err(error)
                        if attempt < ATTEMPTS
                            && peering_payments::is_serialization_failure(&error) =>
                    {
                        attempt += 1;
                        tokio::task::yield_now().await;
                    }
                    Err(error) => return Err(error),
                }
            }
        })
    }

    fn list<'a>(&'a self) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move { peering_payments::list(&self.master).await })
    }

    fn find_due_for_renewal<'a>(
        &'a self,
        before: chrono::DateTime<chrono::Utc>,
        limit: u64,
        after: Option<PeeringPaymentCursor>,
    ) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move {
            peering_payments::find_due_for_renewal(&self.master, before, limit, after).await
        })
    }

    fn find_period_ended<'a>(
        &'a self,
        now: chrono::DateTime<chrono::Utc>,
        limit: u64,
        after: Option<PeeringPaymentCursor>,
    ) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move {
            peering_payments::find_period_ended(&self.master, now, limit, after).await
        })
    }
}

impl UserRepository for PostgresBackend {
    fn find_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<User>> {
        Box::pin(async move { users::find_by_pubkey(&self.master, pubkey).await })
    }

    fn find_admitted_pubkeys<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Pubkey>> {
        Box::pin(async move { users::find_admitted_pubkeys(&self.master, limit).await })
    }

    fn users_revision<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            // nextval is visible before commit. If a writer is in flight, let the publisher
            // scan without caching rather than label old rows with the writer's revision.
            let mut transaction = self.master.begin().await?;
            sqlx::query("LOCK TABLE users IN SHARE MODE NOWAIT")
                .execute(&mut *transaction)
                .await?;
            let revision = users::revision(&mut *transaction).await?;
            transaction.commit().await?;
            Ok(revision)
        })
    }
    fn upsert<'a>(&'a self, user: &'a UserPatch) -> StorageFuture<'a, u64> {
        Box::pin(async move { users::upsert(&self.master, user, self.now()).await })
    }

    fn get_balance_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, i64> {
        Box::pin(async move { users::get_balance_by_pubkey(&self.master, pubkey).await })
    }

    // The trait doc carries the rule (hydration and cache write on the master, because the cached
    // "no" is permanent); the transactional twin resolves the same question inside one master
    // transaction.
    fn is_vanished<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            if let Some(user) = users::find_by_pubkey(&self.master, pubkey).await? {
                return Ok(user.is_vanished);
            }
            let vanished = events::has_active_request_to_vanish(&self.master, pubkey).await?;
            users::upsert_vanish_state(&self.master, pubkey, vanished, self.now()).await?;
            Ok(vanished)
        })
    }

    fn set_vanished<'a>(&'a self, pubkey: &'a Pubkey, vanished: bool) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            users::upsert_vanish_state(&self.master, pubkey, vanished, self.now()).await
        })
    }

    fn admit_user<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        admitted_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let mut transaction = self
                .master
                .begin_with("BEGIN ISOLATION LEVEL SERIALIZABLE")
                .await?;
            users::admit_user(&mut *transaction, pubkey, admitted_at).await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn revoke_admission<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async move { users::revoke_admission(&self.master, pubkey, self.now()).await })
    }
}

impl Nip05VerificationRepository for PostgresBackend {
    fn find_by_pubkey<'a>(
        &'a self,
        pubkey: &'a Pubkey,
    ) -> StorageFuture<'a, Option<Nip05Verification>> {
        Box::pin(async move { metadata::nip05_find_by_pubkey(&self.master, pubkey).await })
    }

    fn upsert<'a>(&'a self, verification: &'a Nip05Verification) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let now = self.now();
            metadata::nip05_upsert(&self.master, verification, now, now).await
        })
    }

    fn upsert_preserving_updated_at<'a>(
        &'a self,
        verification: &'a Nip05Verification,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            metadata::nip05_upsert(
                &self.master,
                verification,
                self.now(),
                verification.updated_at,
            )
            .await
        })
    }

    fn find_pending_verifications<'a>(
        &'a self,
        update_frequency_ms: i64,
        max_failures: i32,
        limit: u64,
    ) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async move {
            metadata::nip05_find_pending(
                &self.master,
                update_frequency_ms,
                max_failures,
                limit,
                self.now(),
            )
            .await
        })
    }

    fn list_verifications<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Nip05Verification>> {
        Box::pin(async move { metadata::nip05_list(&self.master, limit).await })
    }

    fn delete_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async move { metadata::nip05_delete_by_pubkey(&self.master, pubkey).await })
    }
}

impl InviteCodeRepository for PostgresBackend {
    fn create<'a>(
        &'a self,
        code: &'a str,
        options: &'a CreateInviteCodeOptions,
    ) -> StorageFuture<'a, InviteCode> {
        Box::pin(
            async move { metadata::invite_create(&self.master, code, options, self.now()).await },
        )
    }

    fn find_by_code<'a>(&'a self, code: &'a str) -> StorageFuture<'a, Option<InviteCode>> {
        Box::pin(async move { metadata::invite_find_by_code(&self.master, code).await })
    }

    fn claim_code<'a>(&'a self, code: &'a str, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            metadata::invite_claim_code(&self.master, code, pubkey, self.now()).await
        })
    }

    fn find_active_codes<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<InviteCode>> {
        Box::pin(async move {
            metadata::invite_find_active_codes(&self.master, limit, self.now()).await
        })
    }

    fn delete_expired_codes<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async move { metadata::invite_delete_expired(&self.master, self.now()).await })
    }
}

impl DvmJobRepository for PostgresBackend {
    fn create<'a>(
        &'a self,
        id: &'a EventId,
        requester: &'a Pubkey,
        kind: Kind,
    ) -> StorageFuture<'a, DvmJob> {
        Box::pin(async move {
            metadata::dvm_create(&self.master, id, requester, kind, self.now()).await
        })
    }

    fn find_by_id<'a>(&'a self, id: &'a EventId) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async move { metadata::dvm_find_by_id(&self.master, id).await })
    }

    fn assign_worker<'a>(&'a self, id: &'a EventId, worker_index: i32) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            metadata::dvm_assign_worker(&self.master, id, worker_index, self.now()).await
        })
    }

    fn update_status<'a>(&'a self, update: &'a DvmJobUpdate) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async move { metadata::dvm_update_status(&self.master, update, self.now()).await })
    }

    fn update_status_if_pending<'a>(
        &'a self,
        update: &'a DvmJobUpdate,
    ) -> StorageFuture<'a, Option<DvmJob>> {
        Box::pin(async move {
            metadata::dvm_update_status_if_pending(&self.master, update, self.now()).await
        })
    }

    fn find_pending_jobs<'a>(
        &'a self,
        limit: u64,
        kinds: Option<&'a [Kind]>,
    ) -> StorageFuture<'a, Vec<DvmJob>> {
        Box::pin(async move { metadata::dvm_find_pending_jobs(&self.master, limit, kinds).await })
    }

    fn find_claimable_jobs<'a>(
        &'a self,
        limit: u64,
        kinds: Option<&'a [Kind]>,
    ) -> StorageFuture<'a, Vec<DvmJob>> {
        Box::pin(async move { metadata::dvm_find_claimable_jobs(&self.master, limit, kinds).await })
    }
}

impl ReportRepository for PostgresBackend {
    fn create<'a>(&'a self, report: &'a NewReport) -> StorageFuture<'a, Report> {
        Box::pin(async move { metadata::report_create(&self.master, report, self.now()).await })
    }

    fn create_many<'a>(&'a self, reports: &'a [NewReport]) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move {
            if reports.is_empty() {
                return Ok(Vec::new());
            }
            let now = self.now();
            let mut transaction = self.master.begin().await?;
            let mut created = Vec::with_capacity(reports.len());
            for report in reports {
                created.push(metadata::report_create(&mut *transaction, report, now).await?);
            }
            transaction.commit().await?;
            Ok(created)
        })
    }

    fn find_by_event_id<'a>(&'a self, event_id: &'a EventId) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move { metadata::report_find_by_event_id(&self.master, event_id).await })
    }

    fn find_actionable<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Report>> {
        Box::pin(async move { metadata::report_find_actionable(&self.master, limit).await })
    }

    fn find_actionable_targets<'a>(&'a self) -> StorageFuture<'a, Vec<ActionableTarget>> {
        Box::pin(async move { metadata::report_find_actionable_targets(&self.master).await })
    }

    fn set_actionable<'a>(
        &'a self,
        event_id: &'a EventId,
        actionable: bool,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            metadata::report_set_actionable(&self.master, event_id, actionable).await
        })
    }
}

impl NotificationDeliveryLogRepository for PostgresBackend {
    fn append<'a>(&'a self, entry: &'a NewDeliveryLogEntry) -> StorageFuture<'a, ()> {
        Box::pin(async move { notifications::append(&self.master, entry, self.now()).await })
    }

    fn find_recent<'a>(
        &'a self,
        limit: u64,
        filters: &'a DeliveryLogFilters,
    ) -> StorageFuture<'a, Vec<DeliveryLogEntry>> {
        Box::pin(async move { notifications::find_recent(&self.master, limit, filters).await })
    }

    fn find_successful_target_ids<'a>(
        &'a self,
        outbox_id: &'a str,
    ) -> StorageFuture<'a, Vec<String>> {
        Box::pin(
            async move { notifications::find_successful_target_ids(&self.master, outbox_id).await },
        )
    }

    fn delete_older_than<'a>(
        &'a self,
        cutoff: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move { notifications::delete_older_than(&self.master, cutoff).await })
    }
}

impl NotificationOutboxRepository for PostgresBackend {
    fn enqueue<'a>(
        &'a self,
        event_type: &'a str,
        payload: &'a OutboxPayload,
    ) -> StorageFuture<'a, OutboxMessage> {
        Box::pin(async move {
            notifications::enqueue(&self.master, event_type, payload, self.now()).await
        })
    }

    fn claim_batch<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<OutboxMessage>> {
        Box::pin(async move {
            notifications::claim_batch(&self.master, limit, self.clock.as_ref()).await
        })
    }

    fn mark_delivered<'a>(&'a self, id: &'a str) -> StorageFuture<'a, ()> {
        Box::pin(async move { notifications::mark_delivered(&self.master, id, self.now()).await })
    }

    fn mark_failed<'a>(
        &'a self,
        id: &'a str,
        error: &'a str,
        attempt_count: i32,
        max_attempts: i32,
        base_delay_ms: i64,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            notifications::mark_failed(
                &self.master,
                id,
                error,
                attempt_count,
                max_attempts,
                base_delay_ms,
                self.now(),
            )
            .await
        })
    }

    fn delete_terminal_older_than<'a>(
        &'a self,
        cutoff: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, u64> {
        Box::pin(
            async move { notifications::delete_terminal_older_than(&self.master, cutoff).await },
        )
    }
}

/// The repository traits carried by one serializable transaction.
macro_rules! with_transaction {
    ($self:ident, |$transaction:ident| $body:expr) => {{
        let mut guard = $self.transaction.lock().await;
        let Some($transaction) = guard.as_mut() else {
            return Err(StorageError::InvalidArgument {
                message: "the transaction is already closed",
            });
        };
        $body
    }};
}

impl UserRepository for PostgresTransaction {
    fn find_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<User>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                users::find_by_pubkey(&mut **transaction, pubkey).await
            })
        })
    }

    fn find_admitted_pubkeys<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<Pubkey>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                users::find_admitted_pubkeys(&mut **transaction, limit).await
            })
        })
    }

    fn users_revision<'a>(&'a self) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                users::revision(&mut **transaction).await
            })
        })
    }

    fn upsert<'a>(&'a self, user: &'a UserPatch) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                users::upsert(&mut **transaction, user, now).await
            })
        })
    }

    fn get_balance_by_pubkey<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, i64> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                users::get_balance_by_pubkey(&mut **transaction, pubkey).await
            })
        })
    }

    fn is_vanished<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                if let Some(user) = users::find_by_pubkey(&mut **transaction, pubkey).await? {
                    return Ok(user.is_vanished);
                }
                let vanished =
                    events::has_active_request_to_vanish(&mut **transaction, pubkey).await?;
                users::upsert_vanish_state(&mut **transaction, pubkey, vanished, now).await?;
                Ok(vanished)
            })
        })
    }

    fn set_vanished<'a>(&'a self, pubkey: &'a Pubkey, vanished: bool) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                users::upsert_vanish_state(&mut **transaction, pubkey, vanished, now).await
            })
        })
    }

    fn admit_user<'a>(
        &'a self,
        pubkey: &'a Pubkey,
        admitted_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                users::admit_user(&mut **transaction, pubkey, admitted_at).await
            })
        })
    }

    fn revoke_admission<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                users::revoke_admission(&mut **transaction, pubkey, now).await
            })
        })
    }
}

impl InvoiceRepository for PostgresTransaction {
    fn find_by_id<'a>(&'a self, id: &'a str) -> StorageFuture<'a, Option<Invoice>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                invoices::find_by_id(&mut **transaction, id).await
            })
        })
    }

    fn upsert<'a>(&'a self, invoice: &'a Invoice) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                invoices::upsert(&mut **transaction, invoice, now).await
            })
        })
    }

    fn update_status<'a>(
        &'a self,
        id: &'a str,
        status: InvoiceStatus,
    ) -> StorageFuture<'a, Option<Invoice>> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                invoices::update_status(&mut **transaction, id, status, now).await
            })
        })
    }

    fn confirm_invoice<'a>(
        &'a self,
        invoice_id: &'a str,
        amount_received: i64,
        confirmed_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                invoices::confirm_invoice(
                    &mut **transaction,
                    invoice_id,
                    amount_received,
                    confirmed_at,
                )
                .await
            })
        })
    }

    fn find_pending_invoices<'a>(
        &'a self,
        offset: u64,
        limit: u64,
    ) -> StorageFuture<'a, Vec<Invoice>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                invoices::find_pending_invoices(&mut **transaction, offset, limit).await
            })
        })
    }
}

impl PeeringPaymentRepository for PostgresTransaction {
    fn find_by_peer<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<PeeringPayment>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                peering_payments::find_by_peer(&mut **transaction, pubkey).await
            })
        })
    }

    fn ensure_row<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                peering_payments::ensure_row(&mut **transaction, pubkey).await
            })
        })
    }

    fn lock_by_peer<'a>(&'a self, pubkey: &'a Pubkey) -> StorageFuture<'a, Option<PeeringPayment>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                peering_payments::lock_by_peer(&mut **transaction, pubkey).await
            })
        })
    }

    fn save<'a>(&'a self, payment: &'a PeeringPayment) -> StorageFuture<'a, PeeringPayment> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                peering_payments::save(&mut **transaction, payment, now).await
            })
        })
    }

    fn settle_invoice<'a>(
        &'a self,
        peer_pubkey: &'a Pubkey,
        invoice_id: &'a str,
        amount_paid_msats: i64,
        term_amount_msats: i64,
        term_period_seconds: i32,
        settled_at: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, PeeringSettlementOutcome> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                peering_payments::settle_invoice(
                    transaction,
                    peer_pubkey,
                    invoice_id,
                    amount_paid_msats,
                    term_amount_msats,
                    term_period_seconds,
                    settled_at,
                    now,
                )
                .await
            })
        })
    }

    fn list<'a>(&'a self) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                peering_payments::list(&mut **transaction).await
            })
        })
    }

    fn find_due_for_renewal<'a>(
        &'a self,
        before: chrono::DateTime<chrono::Utc>,
        limit: u64,
        after: Option<PeeringPaymentCursor>,
    ) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                peering_payments::find_due_for_renewal(&mut **transaction, before, limit, after)
                    .await
            })
        })
    }

    fn find_period_ended<'a>(
        &'a self,
        now: chrono::DateTime<chrono::Utc>,
        limit: u64,
        after: Option<PeeringPaymentCursor>,
    ) -> StorageFuture<'a, Vec<PeeringPayment>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                peering_payments::find_period_ended(&mut **transaction, now, limit, after).await
            })
        })
    }
}

impl NotificationOutboxRepository for PostgresTransaction {
    fn enqueue<'a>(
        &'a self,
        event_type: &'a str,
        payload: &'a OutboxPayload,
    ) -> StorageFuture<'a, OutboxMessage> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                notifications::enqueue(&mut **transaction, event_type, payload, now).await
            })
        })
    }

    fn claim_batch<'a>(&'a self, limit: u64) -> StorageFuture<'a, Vec<OutboxMessage>> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                let now = self.now();
                notifications::claim_batch_in(transaction, limit, now).await
            })
        })
    }
    fn mark_delivered<'a>(&'a self, id: &'a str) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                notifications::mark_delivered(&mut **transaction, id, now).await
            })
        })
    }

    fn mark_failed<'a>(
        &'a self,
        id: &'a str,
        error: &'a str,
        attempt_count: i32,
        max_attempts: i32,
        base_delay_ms: i64,
    ) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let now = self.now();
            with_transaction!(self, |transaction| {
                notifications::mark_failed(
                    &mut **transaction,
                    id,
                    error,
                    attempt_count,
                    max_attempts,
                    base_delay_ms,
                    now,
                )
                .await
            })
        })
    }

    fn delete_terminal_older_than<'a>(
        &'a self,
        cutoff: chrono::DateTime<chrono::Utc>,
    ) -> StorageFuture<'a, u64> {
        Box::pin(async move {
            with_transaction!(self, |transaction| {
                notifications::delete_terminal_older_than(&mut **transaction, cutoff).await
            })
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use nostream_core::Clock;

    use super::PostgresBackend;
    use crate::repositories::NotificationOutboxRepository;

    #[derive(Debug)]
    struct CountingClock {
        now_ms: u64,
        reads: AtomicU64,
    }

    impl CountingClock {
        fn new(now_ms: u64) -> Self {
            Self {
                now_ms,
                reads: AtomicU64::new(0),
            }
        }

        fn reads(&self) -> u64 {
            self.reads.load(Ordering::SeqCst)
        }
    }

    impl Clock for CountingClock {
        fn now_ms(&self) -> u64 {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.now_ms
        }
    }

    #[tokio::test]
    async fn claim_batch_samples_the_clock_only_after_pool_acquisition() {
        let clock = Arc::new(CountingClock::new(1_700_000_000_000));
        let backend =
            PostgresBackend::connect_lazy("postgres://postgres:postgres@127.0.0.1:1/nostream")
                .expect("the lazy backend builds")
                .with_clock(clock.clone());
        backend.master().close().await;

        let result = NotificationOutboxRepository::claim_batch(&backend, 10).await;
        assert!(result.is_err(), "a closed pool fails the claim: {result:?}");
        assert_eq!(
            clock.reads(),
            0,
            "a failed acquisition must not read the clock"
        );
    }
}
