//! Helpers shared by the storage integration tests. A directory module, so cargo does not
//! build it as a target of its own.
//!
//! The executor below is the replay both parity targets share: it takes the nine repository
//! traits as `&dyn` references, so the same script drives Postgres and LMDB. It cannot reach
//! a serializable transaction or raw SQL, which is why the Postgres target keeps
//! `user.tos_accepted_at` and the `transaction` groups.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::future::poll_fn;

use chrono::{DateTime, Duration, TimeZone, Utc};
use nostream_config::Settings;
use serde_json::{Value, json};

use nostream_core::{Event, EventId, Filter, Kind, Pubkey, Signature};
use nostream_storage::repositories::{
    ActionableTarget, CreateInviteCodeOptions, DeliveryLogEntry, DeliveryLogFilters, DvmJob,
    DvmJobRepository, DvmJobUpdate, EventPurgeCounts, EventRecord, EventRepository,
    EventRetentionOptions, FieldUpdate, InviteCode, InviteCodeRepository, Invoice, InvoicePurpose,
    InvoiceRepository, InvoiceStatus, InvoiceUnit, NewDeliveryLogEntry, NewReport,
    Nip05Verification, Nip05VerificationRepository, NotificationDeliveryLogRepository,
    NotificationOutboxRepository, OutboxMessage, PeeringPayment, PeeringPaymentCursor,
    PeeringPaymentDirection, PeeringPaymentRepository, PeeringPaymentStatus,
    PeeringSettlementOutcome, QueryStream, ReconciliationItem, Report, ReportRepository, User,
    UserPatch, UserRepository, collect_records,
};

/// The nine repositories one replay calls, as the traits rather than a concrete backend.
#[derive(Clone, Copy)]
pub struct Repos<'a> {
    pub events: &'a dyn EventRepository,
    pub invoices: &'a dyn InvoiceRepository,
    pub users: &'a dyn UserRepository,
    pub nip05: &'a dyn Nip05VerificationRepository,
    pub invites: &'a dyn InviteCodeRepository,
    pub dvm: &'a dyn DvmJobRepository,
    pub reports: &'a dyn ReportRepository,
    pub delivery_log: &'a dyn NotificationDeliveryLogRepository,
    pub outbox: &'a dyn NotificationOutboxRepository,
}

impl<'a> Repos<'a> {
    /// The nine traits one backend implements.
    pub fn all<T>(backend: &'a T) -> Self
    where
        T: EventRepository
            + InvoiceRepository
            + UserRepository
            + Nip05VerificationRepository
            + InviteCodeRepository
            + DvmJobRepository
            + ReportRepository
            + NotificationDeliveryLogRepository
            + NotificationOutboxRepository,
    {
        Self {
            events: backend,
            invoices: backend,
            users: backend,
            nip05: backend,
            invites: backend,
            dvm: backend,
            reports: backend,
            delivery_log: backend,
            outbox: backend,
        }
    }
}

/// The capture's recording, compiled into the test binary.
pub fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/repository-parity.json"))
        .expect("tests/fixtures/repository-parity.json is valid JSON")
}

/// The shipped defaults with a fixture's overrides applied — the settings both the capture
/// and the replay load, so the gates under test are the fixture's. `PARITY_NIP50_LANGUAGE`,
/// when exported, replaces the fixture's language, which is how the plan guard sees a
/// deployment's language (ADR 0003, revisit trigger 4).
pub fn settings_from_fixture(fixture: &Value) -> Settings {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../resources/default-settings.yaml"
    ))
    .expect("the shipped defaults are readable");
    let mut document: serde_yaml::Value =
        serde_yaml::from_str(&raw).expect("the shipped defaults are valid YAML");
    if let Some(overrides) = fixture["settings"]["overrides"].as_object() {
        for (path, value) in overrides {
            let yaml = serde_yaml::to_value(value).expect("a YAML value");
            document = nostream_config::path::set_by_path(&document, path, yaml)
                .expect("the override path is writable");
        }
    }
    if let Ok(language) = std::env::var("PARITY_NIP50_LANGUAGE") {
        document = nostream_config::path::set_by_path(
            &document,
            "nip50.language",
            serde_yaml::Value::String(language),
        )
        .expect("nip50.language is writable");
    }
    serde_yaml::from_value(document).expect("the settings fit the typed schema")
}

// ---------------------------------------------------------------------------------------
// Encoders mirroring the generator.
// ---------------------------------------------------------------------------------------

pub fn iso(value: &DateTime<Utc>) -> Value {
    Value::String(value.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

pub fn optional_iso(value: &Option<DateTime<Utc>>) -> Value {
    match value {
        Some(value) => iso(value),
        None => Value::Null,
    }
}

pub fn parse_iso(value: &Value) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value.as_str().expect("an ISO timestamp"))
        .expect("a valid ISO timestamp")
        .with_timezone(&Utc)
}

pub fn text(value: &Value, key: &str) -> String {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} is a string"))
        .to_owned()
}

pub fn integer(value: &Value, key: &str) -> i64 {
    value[key]
        .as_i64()
        .unwrap_or_else(|| panic!("{key} is an integer"))
}

pub fn optional_text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub fn text_of(value: &Value) -> String {
    value.as_str().expect("a string").to_owned()
}

pub fn event_row(record: &EventRecord) -> Value {
    json!([
        record.event.id.to_string(),
        record.event.created_at,
        record.expires_at,
        record.deleted_at.is_some(),
        record.event_deduplication,
    ])
}

pub fn event_record(value: &Value) -> EventRecord {
    let event: nostream_core::Event =
        serde_json::from_value(value["event"].clone()).expect("a wire event");
    let mut record = EventRecord::from_event(&event);
    if let Some(address) = optional_text(value, "remote_address") {
        record = record.with_remote_address(address.parse().expect("an IP address"));
    }
    if let Some(expires_at) = value.get("expires_at").and_then(Value::as_i64) {
        record = record.with_expires_at(expires_at);
    }
    if let Some(deduplication) = value.get("deduplication") {
        record = record.with_deduplication(
            serde_json::from_value(deduplication.clone()).expect("deduplication values"),
        );
    }
    record
}

pub fn invoice_view(invoice: &Invoice) -> Value {
    json!({
        "id": invoice.id,
        "pubkey": invoice.pubkey.to_string(),
        "bolt11": invoice.bolt11,
        "amount_requested": invoice.amount_requested,
        "amount_paid": invoice.amount_paid,
        "unit": invoice.unit.as_str(),
        "status": invoice.status.as_str(),
        "description": invoice.description,
        "confirmed_at": optional_iso(&invoice.confirmed_at),
        "expires_at": optional_iso(&invoice.expires_at),
        "verify_url": invoice.verify_url,
    })
}

pub fn optional_invoice_view(invoice: &Option<Invoice>) -> Value {
    match invoice {
        Some(invoice) => invoice_view(invoice),
        None => Value::Null,
    }
}

pub fn user_view(user: &User) -> Value {
    json!({
        "pubkey": user.pubkey.to_string(),
        "is_admitted": user.is_admitted,
        "is_vanished": user.is_vanished,
        "balance": user.balance,
    })
}

pub fn optional_user_view(user: &Option<User>) -> Value {
    match user {
        Some(user) => user_view(user),
        None => Value::Null,
    }
}

pub fn nip05_view(verification: &Nip05Verification) -> Value {
    json!({
        "pubkey": verification.pubkey.to_string(),
        "nip05": verification.nip05,
        "domain": verification.domain,
        "is_verified": verification.is_verified,
        "last_verified_at": optional_iso(&verification.last_verified_at),
        "last_checked_at": iso(&verification.last_checked_at),
        "failure_count": verification.failure_count,
    })
}

pub fn invite_view(invite: &InviteCode) -> Value {
    json!({
        "code": invite.code,
        "created_by": invite.created_by.map(|pubkey| pubkey.to_string()),
        "claimed_by": invite.claimed_by.map(|pubkey| pubkey.to_string()),
        "expires_at": optional_iso(&invite.expires_at),
        "remaining_uses": invite.remaining_uses,
    })
}

pub fn dvm_view(job: &DvmJob) -> Value {
    json!({
        "id": job.id.to_string(),
        "requester_pubkey": job.requester_pubkey.to_string(),
        "kind": job.kind.0,
        "worker_index": job.worker_index,
        "status": job.status.as_str(),
        "result_event_id": job.result_event_id.map(|id| id.to_string()),
        "error": job.error,
    })
}

pub fn optional_dvm_view(job: &Option<DvmJob>) -> Value {
    match job {
        Some(job) => dvm_view(job),
        None => Value::Null,
    }
}

pub fn report_view(report: &Report) -> Value {
    json!({
        "id": report.id,
        "event_id": report.event_id.to_string(),
        "reporter_pubkey": report.reporter_pubkey.to_string(),
        "reported_pubkey": report.reported_pubkey.map(|pubkey| pubkey.to_string()),
        "reported_event_id": report.reported_event_id.map(|id| id.to_string()),
        "report_type": report.report_type.as_str(),
        "weight": report.weight,
        "actionable": report.actionable,
    })
}

pub fn delivery_view(entry: &DeliveryLogEntry) -> Value {
    json!({
        "outbox_id": entry.outbox_id,
        "event_type": entry.event_type,
        "target_id": entry.target_id,
        "target_type": entry.target_type.as_str(),
        "status": entry.status.as_str(),
        "attempt_number": entry.attempt_number,
        "error_snippet": entry.error_snippet,
    })
}

pub fn outbox_view(message: &OutboxMessage) -> Value {
    json!({
        "event_type": message.event_type,
        "payload": message.payload,
        "status": message.status.as_str(),
        "attempt_count": message.attempt_count,
        "last_error": message.last_error,
    })
}

pub fn sort_by_key<T>(items: &mut [T], key: impl Fn(&T) -> String) {
    items.sort_by_key(|item| key(item));
}

pub async fn collect<T>(
    mut stream: QueryStream<'_, T>,
) -> Result<Vec<T>, nostream_storage::StorageError> {
    let mut items = Vec::new();
    while let Some(item) = poll_fn(|context| stream.as_mut().poll_next(context)).await {
        items.push(item?);
    }
    Ok(items)
}

fn field_update(value: &Value) -> FieldUpdate<Value> {
    match value["kind"].as_str().expect("a FieldUpdate kind") {
        "absent" => FieldUpdate::Absent,
        "clear" => FieldUpdate::Clear,
        _ => FieldUpdate::Set(value["value"].clone()),
    }
}

fn parse_event_id(value: &Value) -> nostream_core::EventId {
    value
        .as_str()
        .expect("an event id")
        .parse()
        .expect("a valid event id")
}

fn parse_pubkey(value: &Value) -> nostream_core::Pubkey {
    value
        .as_str()
        .expect("a pubkey")
        .parse()
        .expect("a valid pubkey")
}

fn resolve_ref(
    refs: &HashMap<String, String>,
    request: &Value,
) -> Result<String, nostream_storage::StorageError> {
    let event_type = request
        .get("enqueue_event_type")
        .or_else(|| request.get("outbox_id_from"))
        .and_then(Value::as_str)
        .expect("an enqueue reference");
    refs.get(event_type)
        .cloned()
        .ok_or(nostream_storage::StorageError::InvalidArgument {
            message: "no enqueued row to address",
        })
}

fn new_report(value: &Value) -> NewReport {
    NewReport {
        event_id: parse_event_id(&value["event_id"]),
        reporter_pubkey: parse_pubkey(&value["reporter_pubkey"]),
        reported_pubkey: optional_text(value, "reported_pubkey")
            .map(|pubkey| pubkey.parse().expect("a pubkey")),
        reported_event_id: optional_text(value, "reported_event_id")
            .map(|id| id.parse().expect("an event id")),
        report_type: value["report_type"]
            .as_str()
            .expect("a report type")
            .parse()
            .expect("a report type"),
        weight: value["weight"].as_f64().expect("a weight") as f32,
        actionable: value["actionable"].as_bool().expect("actionable"),
    }
}

/// One script entry, through the nine traits.
///
/// The two arms this executor cannot run are `user.tos_accepted_at` (raw SQL, no seam form)
/// and `transaction` (no transaction type on the LMDB seam); the Postgres target handles the
/// former, and each target's replay loop handles the latter.
pub async fn run_op(
    repos: Repos<'_>,
    op: &Value,
    refs: &mut HashMap<String, String>,
) -> Result<Value, nostream_storage::StorageError> {
    let name = op["op"].as_str().expect("an op name");
    let request = &op["request"];

    match name {
        "events.create" => {
            let record = event_record(&request["record"]);
            Ok(json!({ "count": repos.events.create(&record).await? }))
        }
        "events.create_many" => {
            let records: Vec<EventRecord> = request["records"]
                .as_array()
                .expect("records")
                .iter()
                .map(event_record)
                .collect();
            Ok(json!({ "count": repos.events.create_many(&records).await? }))
        }
        "events.upsert" => {
            let record = event_record(&request["record"]);
            Ok(json!({ "count": repos.events.upsert(&record).await? }))
        }
        "events.upsert_many" => {
            let records: Vec<EventRecord> = request["records"]
                .as_array()
                .expect("records")
                .iter()
                .map(event_record)
                .collect();
            Ok(json!({ "count": repos.events.upsert_many(&records).await? }))
        }
        "events.find_by_filters" => {
            let filters: Vec<Filter> = request["filters"]
                .as_array()
                .expect("filters")
                .iter()
                .map(|filter| serde_json::from_value(filter.clone()).expect("a filter"))
                .collect();
            if filters.is_empty() {
                let failed = repos.events.find_by_filters(&[]).await.is_err();
                return Ok(json!({ "error": failed }));
            }
            let rows = collect_records(repos.events.find_by_filters(&filters).await?).await?;
            Ok(json!({ "rows": rows.iter().map(event_row).collect::<Vec<_>>() }))
        }
        "events.count_by_filters" => {
            let filters: Vec<Filter> = request["filters"]
                .as_array()
                .expect("filters")
                .iter()
                .map(|filter| serde_json::from_value(filter.clone()).expect("a filter"))
                .collect();
            Ok(json!({ "count": repos.events.count_by_filters(&filters).await? }))
        }
        "events.find_reconciliation_items" => {
            let filter: Filter =
                serde_json::from_value(request["filter"].clone()).expect("a filter");
            let items = collect(repos.events.find_reconciliation_items(&filter).await?).await?;
            Ok(json!({
                "items": items.iter().map(|ReconciliationItem { created_at, event_id, .. }| {
                    json!([created_at, event_id.to_string()])
                }).collect::<Vec<_>>()
            }))
        }
        "events.delete_by_pubkey_and_ids" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            let ids: Vec<nostream_core::EventId> = request["ids"]
                .as_array()
                .expect("ids")
                .iter()
                .map(parse_event_id)
                .collect();
            Ok(json!({ "count": repos.events.delete_by_pubkey_and_ids(&pubkey, &ids).await? }))
        }
        "events.delete_by_pubkey_except_kinds" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            let kinds: Vec<Kind> = request["kinds"]
                .as_array()
                .expect("kinds")
                .iter()
                .map(|kind| Kind(kind.as_u64().expect("a kind")))
                .collect();
            Ok(
                json!({ "count": repos.events.delete_by_pubkey_except_kinds(&pubkey, &kinds).await? }),
            )
        }
        "events.has_active_request_to_vanish" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            Ok(json!({ "value": repos.events.has_active_request_to_vanish(&pubkey).await? }))
        }
        "events.delete_expired_and_retained" => {
            let options = EventRetentionOptions {
                max_days: request["options"].get("max_days").and_then(Value::as_i64),
                kind_whitelist: request["options"]
                    .get("kind_whitelist")
                    .and_then(Value::as_array)
                    .map(|selectors| {
                        selectors
                            .iter()
                            .map(|selector| match selector {
                                Value::Array(range) => nostream_core::KindSelector::Range([
                                    Kind(range[0].as_u64().expect("a range start")),
                                    Kind(range[1].as_u64().expect("a range end")),
                                ]),
                                other => nostream_core::KindSelector::Single(Kind(
                                    other.as_u64().expect("a kind"),
                                )),
                            })
                            .collect()
                    }),
                pubkey_whitelist: request["options"]
                    .get("pubkey_whitelist")
                    .and_then(Value::as_array)
                    .map(|pubkeys| {
                        pubkeys
                            .iter()
                            .map(|pubkey| nostream_core::SettingsPubkey(text_of(pubkey)))
                            .collect()
                    }),
            };
            let EventPurgeCounts {
                deleted,
                expired,
                retained,
            } = repos.events.delete_expired_and_retained(&options).await?;
            Ok(json!({ "deleted": deleted, "expired": expired, "retained": retained }))
        }
        "user.find_by_pubkey" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            Ok(json!({ "user": optional_user_view(&repos.users.find_by_pubkey(&pubkey).await?) }))
        }
        "user.upsert" => {
            let patch = &request["patch"];
            let tos_accepted_at = match field_update(&patch["tos_accepted_at"]) {
                FieldUpdate::Absent => FieldUpdate::Absent,
                FieldUpdate::Clear => FieldUpdate::Clear,
                FieldUpdate::Set(value) => FieldUpdate::Set(parse_iso(&value)),
            };
            let user = UserPatch {
                pubkey: parse_pubkey(&patch["pubkey"]),
                is_admitted: FieldUpdate::Set(patch["is_admitted"].as_bool().expect("is_admitted")),
                is_vanished: FieldUpdate::Set(patch["is_vanished"].as_bool().expect("is_vanished")),
                tos_accepted_at,
            };
            Ok(json!({ "count": repos.users.upsert(&user).await? }))
        }
        "user.get_balance_by_pubkey" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            Ok(json!({ "balance": repos.users.get_balance_by_pubkey(&pubkey).await? }))
        }
        "user.is_vanished" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            Ok(json!({ "value": repos.users.is_vanished(&pubkey).await? }))
        }
        "user.set_vanished" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            let vanished = request["vanished"].as_bool().expect("vanished");
            Ok(json!({ "count": repos.users.set_vanished(&pubkey, vanished).await? }))
        }
        "user.admit_user" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            repos
                .users
                .admit_user(&pubkey, parse_iso(&request["admitted_at"]))
                .await?;
            Ok(json!({ "ok": true }))
        }
        "user.tos_accepted_at" => Err(nostream_storage::StorageError::NotImplemented {
            module: "tests::common::user_tos_accepted_at",
        }),
        "user.revoke_admission" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            Ok(json!({ "count": repos.users.revoke_admission(&pubkey).await? }))
        }
        "invoice.find_by_id" => {
            let id = text(request, "id");
            Ok(json!({ "invoice": optional_invoice_view(&repos.invoices.find_by_id(&id).await?) }))
        }
        "invoice.upsert" => {
            let value = &request["invoice"];
            let invoice = Invoice {
                id: text(value, "id"),
                pubkey: parse_pubkey(&value["pubkey"]),
                bolt11: text(value, "bolt11"),
                amount_requested: integer(value, "amount_requested"),
                amount_paid: value.get("amount_paid").and_then(Value::as_i64),
                unit: value["unit"]
                    .as_str()
                    .expect("a unit")
                    .parse()
                    .expect("a unit"),
                status: value["status"]
                    .as_str()
                    .expect("a status")
                    .parse()
                    .expect("a status"),
                purpose: value
                    .get("purpose")
                    .and_then(Value::as_str)
                    .unwrap_or("admission")
                    .parse()
                    .expect("a purpose"),
                term_amount_msats: value.get("term_amount_msats").and_then(Value::as_i64),
                term_period_seconds: value
                    .get("term_period_seconds")
                    .and_then(Value::as_i64)
                    .map(|seconds| i32::try_from(seconds).expect("a period")),
                description: text(value, "description"),
                confirmed_at: value
                    .get("confirmed_at")
                    .filter(|value| !value.is_null())
                    .map(parse_iso),
                expires_at: value
                    .get("expires_at")
                    .filter(|value| !value.is_null())
                    .map(parse_iso),
                updated_at: parse_iso(&value["created_at"]),
                created_at: parse_iso(&value["created_at"]),
                verify_url: optional_text(value, "verify_url"),
            };
            Ok(json!({ "count": repos.invoices.upsert(&invoice).await? }))
        }
        "invoice.update_status" => {
            let id = text(request, "id");
            let status: InvoiceStatus = request["status"]
                .as_str()
                .expect("a status")
                .parse()
                .expect("a status");
            Ok(json!({
                "invoice": optional_invoice_view(&repos.invoices.update_status(&id, status).await?)
            }))
        }
        "invoice.confirm_invoice" => {
            let id = text(request, "invoice_id");
            repos
                .invoices
                .confirm_invoice(
                    &id,
                    integer(request, "amount_received"),
                    parse_iso(&request["confirmed_at"]),
                )
                .await?;
            Ok(json!({ "ok": true }))
        }
        "invoice.find_pending_invoices" => {
            let offset = integer(request, "offset") as u64;
            let limit = integer(request, "limit") as u64;
            let invoices = repos.invoices.find_pending_invoices(offset, limit).await?;
            Ok(json!({
                "invoices": invoices.iter().map(invoice_view).collect::<Vec<_>>()
            }))
        }
        "nip05.find_by_pubkey" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            let verification = repos.nip05.find_by_pubkey(&pubkey).await?;
            Ok(json!({
                "verification": verification.as_ref().map(nip05_view).unwrap_or(Value::Null)
            }))
        }
        "nip05.upsert" => {
            let value = &request["verification"];
            let verification = Nip05Verification {
                pubkey: parse_pubkey(&value["pubkey"]),
                nip05: text(value, "nip05"),
                domain: text(value, "domain"),
                is_verified: value["is_verified"].as_bool().expect("is_verified"),
                last_verified_at: value
                    .get("last_verified_at")
                    .filter(|value| !value.is_null())
                    .map(parse_iso),
                last_checked_at: parse_iso(&value["last_checked_at"]),
                failure_count: integer(value, "failure_count") as i32,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            };
            Ok(json!({ "count": repos.nip05.upsert(&verification).await? }))
        }
        "nip05.find_pending_verifications" => {
            let verifications = repos
                .nip05
                .find_pending_verifications(
                    integer(request, "update_frequency_ms"),
                    integer(request, "max_failures") as i32,
                    integer(request, "limit") as u64,
                )
                .await?;
            Ok(json!({
                "verifications": verifications.iter().map(nip05_view).collect::<Vec<_>>()
            }))
        }
        "nip05.delete_by_pubkey" => {
            let pubkey = parse_pubkey(&request["pubkey"]);
            Ok(json!({ "count": repos.nip05.delete_by_pubkey(&pubkey).await? }))
        }
        "invite.create" => {
            let options = CreateInviteCodeOptions {
                expires_at: request["options"]
                    .get("expires_at")
                    .filter(|value| !value.is_null())
                    .map(parse_iso),
                remaining_uses: match field_update(
                    request["options"]
                        .get("remaining_uses")
                        .unwrap_or(&json!({"kind": "absent"})),
                ) {
                    FieldUpdate::Absent => FieldUpdate::Absent,
                    FieldUpdate::Clear => FieldUpdate::Clear,
                    FieldUpdate::Set(value) => {
                        FieldUpdate::Set(value.as_i64().expect("remaining uses") as i32)
                    }
                },
                created_by: optional_text(&request["options"], "created_by")
                    .map(|pubkey| pubkey.parse().expect("a pubkey")),
            };
            let code = text(request, "code");
            let invite = repos.invites.create(&code, &options).await?;
            Ok(json!({ "invite": invite_view(&invite) }))
        }
        "invite.find_by_code" => {
            let code = text(request, "code");
            let invite = repos.invites.find_by_code(&code).await?;
            Ok(json!({ "invite": invite.as_ref().map(invite_view).unwrap_or(Value::Null) }))
        }
        "invite.claim_code" => {
            let code = text(request, "code");
            let pubkey = parse_pubkey(&request["pubkey"]);
            Ok(json!({ "value": repos.invites.claim_code(&code, &pubkey).await? }))
        }
        "invite.find_active_codes" => {
            let mut invites = repos
                .invites
                .find_active_codes(integer(request, "limit") as u64)
                .await?;
            sort_by_key(&mut invites, |invite| invite.code.clone());
            Ok(json!({ "invites": invites.iter().map(invite_view).collect::<Vec<_>>() }))
        }
        "invite.delete_expired_codes" => {
            Ok(json!({ "count": repos.invites.delete_expired_codes().await? }))
        }
        "dvm.create" => {
            let id = parse_event_id(&request["id"]);
            let requester = parse_pubkey(&request["requester"]);
            let kind = Kind(request["kind"].as_u64().expect("a kind"));
            let job = repos.dvm.create(&id, &requester, kind).await?;
            Ok(json!({ "job": dvm_view(&job) }))
        }
        "dvm.find_by_id" => {
            let id = parse_event_id(&request["id"]);
            Ok(json!({ "job": optional_dvm_view(&repos.dvm.find_by_id(&id).await?) }))
        }
        "dvm.assign_worker" => {
            let id = parse_event_id(&request["id"]);
            let worker_index = integer(request, "worker_index") as i32;
            Ok(json!({ "value": repos.dvm.assign_worker(&id, worker_index).await? }))
        }
        "dvm.update_status" => {
            let update = &request["update"];
            let dvm_update = DvmJobUpdate {
                id: parse_event_id(&update["id"]),
                status: update["status"]
                    .as_str()
                    .expect("a status")
                    .parse()
                    .expect("a status"),
                result_event_id: match field_update(&update["result_event_id"]) {
                    FieldUpdate::Absent => FieldUpdate::Absent,
                    FieldUpdate::Clear => FieldUpdate::Clear,
                    FieldUpdate::Set(value) => FieldUpdate::Set(parse_event_id(&value)),
                },
                error: match field_update(&update["error"]) {
                    FieldUpdate::Absent => FieldUpdate::Absent,
                    FieldUpdate::Clear => FieldUpdate::Clear,
                    FieldUpdate::Set(value) => {
                        FieldUpdate::Set(value.as_str().expect("an error").to_owned())
                    }
                },
            };
            Ok(json!({ "job": optional_dvm_view(&repos.dvm.update_status(&dvm_update).await?) }))
        }
        "dvm.find_pending_jobs" => {
            let kinds: Option<Vec<Kind>> =
                request.get("kinds").and_then(Value::as_array).map(|kinds| {
                    kinds
                        .iter()
                        .map(|kind| Kind(kind.as_u64().expect("a kind")))
                        .collect()
                });
            let mut jobs = repos
                .dvm
                .find_pending_jobs(integer(request, "limit") as u64, kinds.as_deref())
                .await?;
            sort_by_key(&mut jobs, |job| job.id.to_string());
            Ok(json!({ "jobs": jobs.iter().map(dvm_view).collect::<Vec<_>>() }))
        }
        "report.create" => {
            let report = new_report(&request["report"]);
            let created = repos.reports.create(&report).await?;
            Ok(json!({ "report": report_view(&created) }))
        }
        "report.create_many" => {
            let reports: Vec<NewReport> = request["reports"]
                .as_array()
                .expect("reports")
                .iter()
                .map(new_report)
                .collect();
            let mut created = repos.reports.create_many(&reports).await?;
            sort_by_key(&mut created, |report| report.id.to_string());
            Ok(json!({ "reports": created.iter().map(report_view).collect::<Vec<_>>() }))
        }
        "report.find_by_event_id" => {
            let event_id = parse_event_id(&request["event_id"]);
            let mut reports = repos.reports.find_by_event_id(&event_id).await?;
            sort_by_key(&mut reports, |report| report.id.to_string());
            Ok(json!({ "reports": reports.iter().map(report_view).collect::<Vec<_>>() }))
        }
        "report.find_actionable" => {
            let mut reports = repos
                .reports
                .find_actionable(integer(request, "limit") as u64)
                .await?;
            sort_by_key(&mut reports, |report| report.id.to_string());
            Ok(json!({ "reports": reports.iter().map(report_view).collect::<Vec<_>>() }))
        }
        "report.find_actionable_targets" => {
            let mut targets: Vec<ActionableTarget> =
                repos.reports.find_actionable_targets().await?;
            sort_by_key(&mut targets, |target| {
                format!(
                    "{}/{}",
                    target
                        .reported_pubkey
                        .map(|pubkey| pubkey.to_string())
                        .unwrap_or_else(|| "null".to_owned()),
                    target
                        .reported_event_id
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "null".to_owned())
                )
            });
            Ok(json!({
                "targets": targets.iter().map(|target| json!({
                    "reported_pubkey": target.reported_pubkey.map(|pubkey| pubkey.to_string()),
                    "reported_event_id": target
                        .reported_event_id
                        .map(|id| id.to_string()),
                })).collect::<Vec<_>>()
            }))
        }
        "delivery_log.append" => {
            let entry = &request["entry"];
            let outbox_id = match entry.get("outbox_id_from") {
                Some(_) => Some(resolve_ref(refs, entry)?),
                None => optional_text(entry, "outbox_id"),
            };
            let new_entry = NewDeliveryLogEntry {
                outbox_id,
                event_type: text(entry, "event_type"),
                target_id: text(entry, "target_id"),
                target_type: entry["target_type"]
                    .as_str()
                    .expect("a target type")
                    .parse()
                    .expect("a target type"),
                status: entry["status"]
                    .as_str()
                    .expect("a status")
                    .parse()
                    .expect("a status"),
                attempt_number: integer(entry, "attempt_number") as i32,
                error_snippet: optional_text(entry, "error_snippet"),
            };
            repos.delivery_log.append(&new_entry).await?;
            Ok(json!({ "ok": true }))
        }
        "delivery_log.find_recent" => {
            let filters = DeliveryLogFilters {
                status: request["filters"]
                    .get("status")
                    .and_then(Value::as_str)
                    .map(|status| status.parse().expect("a status")),
                event_type: request["filters"]
                    .get("event_type")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            let mut entries = repos
                .delivery_log
                .find_recent(integer(request, "limit") as u64, &filters)
                .await?;
            sort_by_key(&mut entries, |entry| {
                format!("{}/{:02}", entry.target_id, entry.attempt_number)
            });
            Ok(json!({ "entries": entries.iter().map(delivery_view).collect::<Vec<_>>() }))
        }
        "delivery_log.find_successful_target_ids" => {
            let outbox_id = match request.get("outbox_id_from") {
                Some(_) => resolve_ref(refs, request)?,
                None => text(request, "outbox_id"),
            };
            let mut ids = repos
                .delivery_log
                .find_successful_target_ids(&outbox_id)
                .await?;
            ids.sort();
            Ok(json!({ "target_ids": ids }))
        }
        "delivery_log.delete_older_than" => {
            let cutoff = parse_iso(&request["cutoff"]);
            Ok(json!({ "count": repos.delivery_log.delete_older_than(cutoff).await? }))
        }
        "outbox.enqueue" => {
            let event_type = text(request, "event_type");
            let message = repos
                .outbox
                .enqueue(&event_type, &request["payload"])
                .await?;
            refs.insert(message.event_type.clone(), message.id.clone());
            Ok(json!({ "message": outbox_view(&message) }))
        }
        "outbox.claim_batch" => {
            let mut messages = repos
                .outbox
                .claim_batch(integer(request, "limit") as u64)
                .await?;
            sort_by_key(&mut messages, |message| message.event_type.clone());
            Ok(json!({ "messages": messages.iter().map(outbox_view).collect::<Vec<_>>() }))
        }
        "outbox.mark_delivered" => {
            let id = resolve_ref(refs, request)?;
            repos.outbox.mark_delivered(&id).await?;
            Ok(json!({ "ok": true }))
        }
        "outbox.mark_failed" => {
            let id = resolve_ref(refs, request)?;
            repos
                .outbox
                .mark_failed(
                    &id,
                    &text(request, "error"),
                    integer(request, "attempt_count") as i32,
                    integer(request, "max_attempts") as i32,
                    integer(request, "base_delay_ms"),
                )
                .await?;
            Ok(json!({ "ok": true }))
        }
        "outbox.delete_terminal_older_than" => {
            let cutoff = parse_iso(&request["cutoff"]);
            Ok(json!({ "count": repos.outbox.delete_terminal_older_than(cutoff).await? }))
        }
        "transaction" => Err(nostream_storage::StorageError::NotImplemented {
            module: "tests::common::transaction",
        }),
        other => panic!("unknown op {other}"),
    }
}

/// A signed event of the given kind and creation time, carrying `content`.
pub fn event_with_content(secret: u8, kind: u64, created_at: i64, content: &str) -> EventRecord {
    event_with_tags(secret, kind, created_at, content, Vec::new())
}

/// [`event_with_content`], carrying `tags`.
pub fn event_with_tags(
    secret: u8,
    kind: u64,
    created_at: i64,
    content: &str,
    tags: Vec<Vec<String>>,
) -> EventRecord {
    let mut event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at,
        kind: Kind(kind),
        tags,
        content: content.to_owned(),
        sig: Signature::from_byte_array([0; 64]),
    };
    nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
    EventRecord::from_event(&event)
}

/// The filter a search test sends.
pub fn search(query: &str) -> Filter {
    Filter {
        search: Some(query.to_owned()),
        ..Filter::default()
    }
}

/// The ids of the records a read returned, in the order it returned them.
pub fn ids_of(records: &[EventRecord]) -> Vec<EventId> {
    records.iter().map(|record| record.event.id).collect()
}

pub fn signed_geohash_event(secret: u8, created_at: i64, geohash: &str) -> EventRecord {
    let mut event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at,
        kind: Kind::TEXT_NOTE,
        tags: vec![vec!["g".to_owned(), geohash.to_owned()]],
        content: format!("geohash-{secret}-{created_at}"),
        sig: Signature::from_byte_array([0; 64]),
    };
    nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
    EventRecord::from_event(&event)
}

pub async fn assert_geohash_criteria_match(
    repo: &dyn EventRepository,
    corpus: &[EventRecord],
    criteria: &[&str],
    expected: &[&EventRecord],
) {
    let filter = Filter {
        tags: BTreeMap::from([(
            "#g".to_owned(),
            criteria.iter().map(|value| (*value).to_owned()).collect(),
        )]),
        ..Filter::default()
    };

    let mut expected_ids: Vec<EventId> = expected.iter().map(|record| record.event.id).collect();
    expected_ids.sort();

    let mut matcher_ids: Vec<EventId> = corpus
        .iter()
        .filter(|record| filter.matches(&record.event))
        .map(|record| record.event.id)
        .collect();
    matcher_ids.sort();

    let rows = collect_records(
        repo.find_by_filters(std::slice::from_ref(&filter))
            .await
            .expect("find_by_filters"),
    )
    .await
    .expect("event stream");
    let mut found_ids: Vec<EventId> = rows.iter().map(|record| record.event.id).collect();
    found_ids.sort();
    assert_eq!(
        found_ids, expected_ids,
        "find_by_filters disagrees with expected rows for #g={criteria:?}"
    );
    assert_eq!(
        found_ids, matcher_ids,
        "find_by_filters disagrees with Filter::matches for #g={criteria:?}"
    );

    let count = repo
        .count_by_filters(std::slice::from_ref(&filter))
        .await
        .expect("count_by_filters");
    assert_eq!(
        count,
        expected_ids.len() as u64,
        "count_by_filters disagrees for #g={criteria:?}"
    );

    let items = collect(
        repo.find_reconciliation_items(&filter)
            .await
            .expect("find_reconciliation_items"),
    )
    .await
    .expect("reconciliation stream");
    let mut item_ids: Vec<EventId> = items.iter().map(|item| item.event_id).collect();
    item_ids.sort();
    assert_eq!(
        item_ids, expected_ids,
        "find_reconciliation_items disagrees for #g={criteria:?}"
    );
}

/// Shared contract for `#g` wildcard prefix matching over non-empty indexed tag values
/// (`EmptyTagRule::IndexesNoEmptyValue` excludes `""` from both stores). Every filter case here
/// includes a prefix containing a SQL `LIKE` metacharacter (`_`, `%`, or `\`) so removing
/// Postgres's escaping changes the result.
pub async fn assert_geohash_prefix_matches_literally(
    repo: &dyn EventRepository,
) -> Vec<EventRecord> {
    let only_non_matching = signed_geohash_event(81, 1_700_000_001, "zxy1");
    let near_underscore = signed_geohash_event(82, 1_700_000_002, "axbc");
    let literal_underscore = signed_geohash_event(83, 1_700_000_003, "a_bc");
    let near_percent = signed_geohash_event(84, 1_700_000_004, "axxxbc");
    let literal_percent = signed_geohash_event(85, 1_700_000_005, "a%bc");
    let near_backslash = signed_geohash_event(86, 1_700_000_006, "abc");
    let near_trailing_backslash = signed_geohash_event(87, 1_700_000_007, "a%");

    let corpus = vec![
        only_non_matching.clone(),
        near_underscore,
        literal_underscore.clone(),
        near_percent,
        literal_percent.clone(),
        near_backslash,
        near_trailing_backslash,
    ];
    repo.create_many(&corpus).await.expect("events insert");

    assert_geohash_criteria_match(repo, &corpus, &["z_y*"], &[]).await;
    assert_geohash_criteria_match(repo, &corpus, &["a_b*"], &[&literal_underscore]).await;
    assert_geohash_criteria_match(repo, &corpus, &["a%b*"], &[&literal_percent]).await;
    assert_geohash_criteria_match(repo, &corpus, &[r"a\b*"], &[]).await;
    assert_geohash_criteria_match(repo, &corpus, &[r"a\*"], &[]).await;
    assert_geohash_criteria_match(repo, &corpus, &[r"a\_b*"], &[]).await;
    assert_geohash_criteria_match(
        repo,
        &corpus,
        &["a_b*", "zxy1"],
        &[&literal_underscore, &only_non_matching],
    )
    .await;

    corpus
}

/// A signed event of `kind` by the key `secret`, carrying `tags`.
pub fn signed_event(
    secret: u8,
    kind: Kind,
    created_at: i64,
    tags: Vec<Vec<String>>,
) -> EventRecord {
    let mut event = Event {
        id: EventId::from_byte_array([0; 32]),
        pubkey: Pubkey::from_byte_array([0; 32]),
        created_at,
        kind,
        tags,
        content: format!("kind-{}-{secret}-{created_at}", kind.0),
        sig: Signature::from_byte_array([0; 64]),
    };
    nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
    EventRecord::from_event(&event)
}

/// NIP-09: "Publishing a deletion request against a deletion request has no effect" (#1599).
///
/// `delete_by_pubkey_and_ids` is what the delete strategy, the importer and peering sync call for
/// a kind-5's `e` tags, so a kind-5 named there must be left alone exactly as a kind 62 is: a
/// client that has not seen the first request has to be able to learn the note is gone. The
/// ordinary row beside it is still deleted, so the guard is the kind and not the call.
pub async fn assert_a_deletion_request_is_never_deleted(repo: &dyn EventRepository) {
    let target = |id: &EventRecord| vec![vec!["e".to_owned(), id.event.id.to_string()]];
    let note = signed_event(91, Kind::TEXT_NOTE, 1_700_000_001, Vec::new());
    let first_request = signed_event(91, Kind(5), 1_700_000_002, target(&note));
    let second_request = signed_event(91, Kind(5), 1_700_000_003, target(&first_request));
    let other_note = signed_event(91, Kind::TEXT_NOTE, 1_700_000_004, Vec::new());
    let author = note.event.pubkey;
    repo.create_many(&[
        note.clone(),
        first_request.clone(),
        second_request.clone(),
        other_note.clone(),
    ])
    .await
    .expect("events insert");

    assert_eq!(
        repo.delete_by_pubkey_and_ids(&author, &[note.event.id])
            .await
            .expect("the first request deletes the note"),
        1
    );
    assert_eq!(
        repo.delete_by_pubkey_and_ids(&author, &[first_request.event.id])
            .await
            .expect("the second request names a deletion request"),
        0,
        "a deletion request named by a later one has no effect"
    );
    assert_eq!(
        repo.delete_by_pubkey_and_ids(&author, &[first_request.event.id, other_note.event.id])
            .await
            .expect("a mixed request"),
        1,
        "only the ordinary row in a mixed request is deleted"
    );

    let first = repo
        .find_stored(&first_request.event.id)
        .await
        .expect("a read")
        .expect("the first request is stored");
    assert!(first.deleted_at.is_none(), "the first request stays live");

    let live = collect_records(
        repo.find_by_filters(&[Filter {
            authors: Some(vec![author.to_string()]),
            kinds: Some(vec![Kind(5)]),
            ..Filter::default()
        }])
        .await
        .expect("a read"),
    )
    .await
    .expect("the page collects");
    let mut ids: Vec<_> = live.iter().map(|record| record.event.id).collect();
    ids.sort();
    let mut expected = vec![first_request.event.id, second_request.event.id];
    expected.sort();
    assert_eq!(
        ids, expected,
        "both deletion requests are still returned to a client that asks"
    );
}

/// Shared peering payment ledger contract: the same sequence of reads, writes, state
/// transitions, and cursor pages must hold for Postgres and LMDB.
pub async fn assert_peering_payment_ledger(repo: &dyn PeeringPaymentRepository) {
    let now = Utc
        .with_ymd_and_hms(2026, 12, 16, 12, 0, 0)
        .single()
        .expect("a fixture instant");
    let peer = Pubkey::from_byte_array([61; 32]);

    // ensure_row creates one unpaid sell row and repeated calls are idempotent.
    repo.ensure_row(&peer).await.expect("ensure_row");
    repo.ensure_row(&peer).await.expect("ensure_row again");
    let created = repo
        .find_by_peer(&peer)
        .await
        .expect("find_by_peer")
        .expect("ensure_row creates the sell row");
    assert_eq!(created.peer_pubkey, peer);
    assert_eq!(created.direction, PeeringPaymentDirection::Sell);
    assert_eq!(created.status, PeeringPaymentStatus::Unpaid);
    assert_eq!(created.current_invoice_id, None);
    assert_eq!(created.renewal_invoice_id, None);
    assert_eq!(created.period_start, None);
    assert_eq!(created.period_end, None);
    assert_eq!(created.term_amount_msats, None);
    assert_eq!(created.term_period_seconds, None);
    assert_eq!(created.last_settled_invoice_id, None);
    assert_eq!(created.last_settled_at, None);
    assert_eq!(created.last_checked_at, None);
    assert_eq!(created.last_error, None);
    assert_eq!(repo.list().await.expect("list").len(), 1);

    // A full field set round-trips through save/find_by_peer.
    let period_end = now + Duration::days(30);
    let mut payment = created.clone();
    payment.status = PeeringPaymentStatus::Invoiced;
    payment.current_invoice_id = Some("inv-current".to_owned());
    payment.renewal_invoice_id = Some("inv-renewal".to_owned());
    payment.period_start = Some(now);
    payment.period_end = Some(period_end);
    payment.term_amount_msats = Some(21_000);
    payment.term_period_seconds = Some(2_592_000);
    payment.last_settled_invoice_id = Some("inv-settled".to_owned());
    payment.last_settled_at = Some(now);
    payment.last_checked_at = Some(now);
    payment.last_error = Some("processor pending".to_owned());
    let saved = repo.save(&payment).await.expect("save");
    assert_eq!(saved.status, PeeringPaymentStatus::Invoiced);
    assert!(saved.updated_at >= payment.updated_at);

    let stored = repo
        .find_by_peer(&peer)
        .await
        .expect("find_by_peer")
        .expect("the saved row reads back");
    assert_eq!(stored.status, PeeringPaymentStatus::Invoiced);
    assert_eq!(stored.current_invoice_id, payment.current_invoice_id);
    assert_eq!(stored.renewal_invoice_id, payment.renewal_invoice_id);
    assert_eq!(stored.period_start, payment.period_start);
    assert_eq!(stored.period_end, payment.period_end);
    assert_eq!(stored.term_amount_msats, payment.term_amount_msats);
    assert_eq!(stored.term_period_seconds, payment.term_period_seconds);
    assert_eq!(
        stored.last_settled_invoice_id,
        payment.last_settled_invoice_id
    );
    assert_eq!(stored.last_settled_at, payment.last_settled_at);
    assert_eq!(stored.last_checked_at, payment.last_checked_at);
    assert_eq!(stored.last_error, payment.last_error);
    assert_eq!(
        stored.created_at, created.created_at,
        "save preserves created_at"
    );

    // Every billing state persists through save, with the term snapshot intact.
    for status in [
        PeeringPaymentStatus::Active,
        PeeringPaymentStatus::RenewalPending,
        PeeringPaymentStatus::Lapsed,
    ] {
        let mut next = stored.clone();
        next.status = status;
        let saved = repo.save(&next).await.expect("save transition");
        assert_eq!(saved.status, status);
        let reread = repo
            .find_by_peer(&peer)
            .await
            .expect("find_by_peer")
            .expect("the row still exists");
        assert_eq!(reread.status, status);
        assert_eq!(reread.term_amount_msats, Some(21_000));
        assert_eq!(reread.term_period_seconds, Some(2_592_000));
    }

    // save rejects a missing (peer_pubkey, direction) pair.
    let missing = PeeringPayment {
        peer_pubkey: Pubkey::from_byte_array([99; 32]),
        ..created.clone()
    };
    let error = repo.save(&missing).await.expect_err("missing row save");
    assert!(
        matches!(
            error,
            nostream_storage::StorageError::InvalidArgument {
                message: "peering payment row does not exist"
            }
        ),
        "unexpected error: {error:?}"
    );

    // Cursor paging is total and stable by (period_end, peer_pubkey). Two rows share t1,
    // ordered by the peer pubkey; t2 is included, t3/lapsed/null-period rows are not.
    let t1 = now;
    let t2 = now + Duration::hours(1);
    let t3 = now + Duration::days(1);
    let rows = [
        (
            Pubkey::from_byte_array([71; 32]),
            PeeringPaymentStatus::Active,
            Some(t1),
        ),
        (
            Pubkey::from_byte_array([72; 32]),
            PeeringPaymentStatus::RenewalPending,
            Some(t1),
        ),
        (
            Pubkey::from_byte_array([73; 32]),
            PeeringPaymentStatus::Active,
            Some(t2),
        ),
        (
            Pubkey::from_byte_array([74; 32]),
            PeeringPaymentStatus::Active,
            Some(t3),
        ),
        (
            Pubkey::from_byte_array([75; 32]),
            PeeringPaymentStatus::Lapsed,
            Some(t1),
        ),
        (
            Pubkey::from_byte_array([76; 32]),
            PeeringPaymentStatus::Active,
            None,
        ),
    ];
    for (peer, status, period_end) in rows {
        repo.ensure_row(&peer).await.expect("ensure_row");
        let mut row = repo
            .find_by_peer(&peer)
            .await
            .expect("find_by_peer")
            .expect("the ensured row exists");
        row.status = status;
        row.period_end = period_end;
        repo.save(&row).await.expect("save paging fixture");
    }

    assert!(
        repo.find_period_ended(t2, 0, None)
            .await
            .expect("zero limit")
            .is_empty()
    );

    let first_page = repo
        .find_period_ended(t2, 2, None)
        .await
        .expect("first period page");
    let first_peers: Vec<Pubkey> = first_page.iter().map(|row| row.peer_pubkey).collect();
    assert_eq!(
        first_peers,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32])
        ]
    );
    let cursor = PeeringPaymentCursor {
        period_end: first_page[1]
            .period_end
            .expect("a paged row has period_end"),
        peer_pubkey: first_page[1].peer_pubkey,
    };
    let second_page = repo
        .find_period_ended(t2, 2, Some(cursor))
        .await
        .expect("second period page");
    let second_peers: Vec<Pubkey> = second_page.iter().map(|row| row.peer_pubkey).collect();
    assert_eq!(second_peers, vec![Pubkey::from_byte_array([73; 32])]);
    let cursor = PeeringPaymentCursor {
        period_end: second_page[0]
            .period_end
            .expect("a paged row has period_end"),
        peer_pubkey: second_page[0].peer_pubkey,
    };
    assert!(
        repo.find_period_ended(t2, 2, Some(cursor))
            .await
            .expect("third period page")
            .is_empty(),
        "the walk ends without repeating or skipping a row"
    );

    let due: Vec<Pubkey> = repo
        .find_due_for_renewal(t2, 10, None)
        .await
        .expect("find_due_for_renewal")
        .iter()
        .map(|row| row.peer_pubkey)
        .collect();
    assert_eq!(
        due,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32]),
            Pubkey::from_byte_array([73; 32])
        ]
    );

    // Saving moves an active row's sweep entry: moving period_end drops the old key, and
    // leaving the sweep or marking lapsed drops the new key.
    let moved_peer = Pubkey::from_byte_array([73; 32]);
    let mut moved = repo
        .find_by_peer(&moved_peer)
        .await
        .expect("find_by_peer")
        .expect("the paging row exists");
    moved.period_end = Some(t3);
    repo.save(&moved).await.expect("move period_end to t3");

    let ended_at_t2: Vec<Pubkey> = repo
        .find_period_ended(t2, 10, None)
        .await
        .expect("find_period_ended after period_end move")
        .iter()
        .map(|row| row.peer_pubkey)
        .collect();
    assert_eq!(
        ended_at_t2,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32])
        ],
        "the moved row is absent from the earlier sweep"
    );
    let due_at_t3: Vec<Pubkey> = repo
        .find_due_for_renewal(t3, 10, None)
        .await
        .expect("find_due_for_renewal after period_end move")
        .iter()
        .map(|row| row.peer_pubkey)
        .collect();
    assert_eq!(
        due_at_t3,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32]),
            Pubkey::from_byte_array([73; 32]),
            Pubkey::from_byte_array([74; 32])
        ],
        "the moved row appears once at its new period_end"
    );

    moved.status = PeeringPaymentStatus::Lapsed;
    repo.save(&moved).await.expect("lapse the moved row");
    let due_after_lapse: Vec<Pubkey> = repo
        .find_due_for_renewal(t3, 10, None)
        .await
        .expect("find_due_for_renewal after lapse")
        .iter()
        .map(|row| row.peer_pubkey)
        .collect();
    assert_eq!(
        due_after_lapse,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32]),
            Pubkey::from_byte_array([74; 32])
        ],
        "a lapsed row leaves the sweep"
    );

    let cleared_peer = Pubkey::from_byte_array([74; 32]);
    let mut cleared = repo
        .find_by_peer(&cleared_peer)
        .await
        .expect("find_by_peer")
        .expect("the active row exists");
    cleared.period_end = None;
    repo.save(&cleared).await.expect("clear period_end");
    let ended_after_clear: Vec<Pubkey> = repo
        .find_period_ended(t3, 10, None)
        .await
        .expect("find_period_ended after clearing period_end")
        .iter()
        .map(|row| row.peer_pubkey)
        .collect();
    assert_eq!(
        ended_after_clear,
        vec![
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32])
        ],
        "clearing period_end removes the row from the sweep"
    );

    // list is the operator read: it returns only seller-side rows, ordered by peer pubkey,
    // and each row carries the ledger fields and state without a join to the invoices table.
    let listed = repo.list().await.expect("list");
    assert!(
        listed
            .iter()
            .all(|row| row.direction == PeeringPaymentDirection::Sell)
    );
    let listed_peers: Vec<Pubkey> = listed.iter().map(|row| row.peer_pubkey).collect();
    assert_eq!(
        listed_peers,
        vec![
            Pubkey::from_byte_array([61; 32]),
            Pubkey::from_byte_array([71; 32]),
            Pubkey::from_byte_array([72; 32]),
            Pubkey::from_byte_array([73; 32]),
            Pubkey::from_byte_array([74; 32]),
            Pubkey::from_byte_array([75; 32]),
            Pubkey::from_byte_array([76; 32])
        ]
    );
    let operator_row = listed
        .iter()
        .find(|row| row.peer_pubkey == peer)
        .expect("the operator read lists the relationship");
    assert_eq!(operator_row.status, PeeringPaymentStatus::Lapsed);
    assert_eq!(operator_row.term_amount_msats, Some(21_000));
    assert_eq!(operator_row.term_period_seconds, Some(2_592_000));
    assert_eq!(operator_row.period_start, Some(now));
    assert_eq!(operator_row.period_end, Some(period_end));
    assert_eq!(
        operator_row.current_invoice_id.as_deref(),
        Some("inv-current")
    );
    assert_eq!(
        operator_row.renewal_invoice_id.as_deref(),
        Some("inv-renewal")
    );
    assert_eq!(
        operator_row.last_settled_invoice_id.as_deref(),
        Some("inv-settled")
    );
    assert_eq!(
        operator_row.last_error.as_deref(),
        Some("processor pending")
    );
}

/// Shared duplicate-settlement/idempotency contract: confirming the same peering invoice again
/// leaves its first confirmation and the payee balance unchanged, applying the same settlement
/// twice leaves the paid period where the first call put it, and a renewal extends from the
/// running period end.
pub async fn assert_duplicate_peering_settlement_is_idempotent(
    invoices: &dyn InvoiceRepository,
    payments: &dyn PeeringPaymentRepository,
    users: &dyn UserRepository,
) {
    let now = Utc
        .with_ymd_and_hms(2026, 12, 16, 12, 0, 0)
        .single()
        .expect("a fixture instant");
    let term_amount_msats = 21_000;
    let term_period_seconds = 2_592_000;
    let period_end = now + Duration::days(30);
    let peer = Pubkey::from_byte_array([88; 32]);
    let invoice_id = "invoice-duplicate-settlement";

    let peering_invoice = |id: &str, pubkey: Pubkey| Invoice {
        id: id.to_owned(),
        pubkey,
        bolt11: format!("lnbc-peering-{id}"),
        amount_requested: term_amount_msats,
        amount_paid: None,
        unit: InvoiceUnit::Msats,
        status: InvoiceStatus::Pending,
        purpose: InvoicePurpose::Peering,
        term_amount_msats: Some(term_amount_msats),
        term_period_seconds: Some(term_period_seconds),
        description: "paid peering".to_owned(),
        confirmed_at: None,
        expires_at: None,
        updated_at: now,
        created_at: now,
        verify_url: None,
    };

    users
        .admit_user(&peer, now)
        .await
        .expect("the payee row exists");
    invoices
        .upsert(&peering_invoice(invoice_id, peer))
        .await
        .expect("the peering invoice inserts");
    payments.ensure_row(&peer).await.expect("ensure_row");
    let mut payment = payments
        .find_by_peer(&peer)
        .await
        .expect("find_by_peer")
        .expect("the ensured row exists");
    payment.status = PeeringPaymentStatus::Invoiced;
    payment.current_invoice_id = Some(invoice_id.to_owned());
    payment.term_amount_msats = Some(term_amount_msats);
    payment.term_period_seconds = Some(term_period_seconds);
    payments
        .save(&payment)
        .await
        .expect("the invoiced state saves");

    // First settlement: confirm the invoice and apply it to the ledger once.
    invoices
        .confirm_invoice(invoice_id, term_amount_msats, now)
        .await
        .expect("the invoice confirms");
    let applied = match payments
        .settle_invoice(
            &peer,
            invoice_id,
            term_amount_msats,
            term_amount_msats,
            term_period_seconds,
            now,
        )
        .await
        .expect("the first settlement applies")
    {
        PeeringSettlementOutcome::Applied(payment) => payment,
        other => panic!("unexpected first settlement outcome: {other:?}"),
    };
    assert_eq!(applied.status, PeeringPaymentStatus::Active);
    assert_eq!(applied.period_start, Some(now));
    assert_eq!(applied.period_end, Some(period_end));
    assert_eq!(applied.current_invoice_id, None);
    assert_eq!(applied.renewal_invoice_id, None);
    assert_eq!(applied.last_settled_invoice_id.as_deref(), Some(invoice_id));
    assert_eq!(applied.last_settled_at, Some(now));
    assert_eq!(applied.last_error, None);
    assert_eq!(applied.settled_invoice_ids, vec![invoice_id.to_owned()]);

    // Duplicate settlement: a redelivered confirmation and a duplicate settlement of the same
    // invoice leave the first receipt and the paid period unchanged.
    let duplicate = match payments
        .settle_invoice(
            &peer,
            invoice_id,
            99_999,
            term_amount_msats,
            term_period_seconds,
            now + Duration::hours(1),
        )
        .await
        .expect("duplicate settlement is a no-op")
    {
        PeeringSettlementOutcome::Duplicate(payment) => payment,
        other => panic!("unexpected duplicate settlement outcome: {other:?}"),
    };
    assert_eq!(duplicate.period_start, Some(now));
    assert_eq!(
        duplicate.period_end,
        Some(period_end),
        "duplicate settlement must not extend the period twice"
    );
    assert_eq!(
        duplicate.last_settled_invoice_id.as_deref(),
        Some(invoice_id)
    );

    invoices
        .confirm_invoice(invoice_id, 99_999, now + Duration::hours(1))
        .await
        .expect("duplicate confirmation is a no-op");
    let confirmed_again = invoices
        .find_by_id(invoice_id)
        .await
        .expect("find_by_id")
        .expect("the confirmed invoice still reads back");
    assert_eq!(
        confirmed_again.amount_paid,
        Some(term_amount_msats),
        "duplicate confirmation must not overwrite amount_paid"
    );
    assert_eq!(
        confirmed_again.confirmed_at.map(|at| at.timestamp()),
        Some(now.timestamp()),
        "duplicate confirmation must not overwrite confirmed_at"
    );

    // Early renewal: a second paid invoice extends from the running period end, and replaying
    // that settlement does not extend it again.
    let renewal_id = "invoice-renewal-settlement";
    invoices
        .upsert(&peering_invoice(renewal_id, peer))
        .await
        .expect("the renewal invoice inserts");
    invoices
        .confirm_invoice(renewal_id, term_amount_msats, now + Duration::days(1))
        .await
        .expect("the renewal invoice confirms");
    let extended = match payments
        .settle_invoice(
            &peer,
            renewal_id,
            term_amount_msats,
            term_amount_msats,
            term_period_seconds,
            now + Duration::days(1),
        )
        .await
        .expect("the early renewal applies")
    {
        PeeringSettlementOutcome::Applied(payment) => payment,
        other => panic!("unexpected renewal settlement outcome: {other:?}"),
    };
    let extended_end = period_end + Duration::days(30);
    assert_eq!(extended.period_start, Some(period_end));
    assert_eq!(extended.period_end, Some(extended_end));
    assert_eq!(
        extended.last_settled_invoice_id.as_deref(),
        Some(renewal_id)
    );
    let duplicate_renewal = match payments
        .settle_invoice(
            &peer,
            renewal_id,
            term_amount_msats,
            term_amount_msats,
            term_period_seconds,
            now + Duration::days(2),
        )
        .await
        .expect("duplicate renewal settlement is a no-op")
    {
        PeeringSettlementOutcome::Duplicate(payment) => payment,
        other => panic!("unexpected duplicate renewal outcome: {other:?}"),
    };
    assert_eq!(duplicate_renewal.period_start, Some(period_end));
    assert_eq!(duplicate_renewal.period_end, Some(extended_end));
    assert_eq!(
        duplicate_renewal.settled_invoice_ids,
        vec![invoice_id.to_owned(), renewal_id.to_owned()]
    );

    // A replay of the first invoice after the renewal settled must still be recognized as a
    // duplicate: the history, not the latest invoice pointer, is the deduplication record.
    let replay_first = match payments
        .settle_invoice(
            &peer,
            invoice_id,
            term_amount_msats,
            term_amount_msats,
            term_period_seconds,
            now + Duration::days(3),
        )
        .await
        .expect("replaying the first settled invoice is a no-op")
    {
        PeeringSettlementOutcome::Duplicate(payment) => payment,
        other => panic!("unexpected replayed first invoice outcome: {other:?}"),
    };
    assert_eq!(replay_first.period_start, Some(period_end));
    assert_eq!(
        replay_first.period_end,
        Some(extended_end),
        "A -> B -> A must not extend the period a third time"
    );
    assert_eq!(
        replay_first.last_settled_invoice_id.as_deref(),
        Some(renewal_id)
    );
    assert_eq!(
        replay_first.settled_invoice_ids,
        vec![invoice_id.to_owned(), renewal_id.to_owned()]
    );
    assert_eq!(
        users
            .get_balance_by_pubkey(&peer)
            .await
            .expect("the balance reads"),
        0,
        "a peering settlement never credits a user balance"
    );

    // Underpayment: recorded on the row as last_error without activating access.
    let underpaid_peer = Pubkey::from_byte_array([89; 32]);
    let underpaid_id = "invoice-underpaid-settlement";
    users
        .admit_user(&underpaid_peer, now)
        .await
        .expect("the underpaid payee row exists");
    invoices
        .upsert(&peering_invoice(underpaid_id, underpaid_peer))
        .await
        .expect("the underpaid invoice inserts");
    payments
        .ensure_row(&underpaid_peer)
        .await
        .expect("ensure_row");
    let mut underpaid_payment = payments
        .find_by_peer(&underpaid_peer)
        .await
        .expect("find_by_peer")
        .expect("the ensured underpaid row exists");
    underpaid_payment.status = PeeringPaymentStatus::Invoiced;
    underpaid_payment.current_invoice_id = Some(underpaid_id.to_owned());
    underpaid_payment.term_amount_msats = Some(term_amount_msats);
    underpaid_payment.term_period_seconds = Some(term_period_seconds);
    payments
        .save(&underpaid_payment)
        .await
        .expect("the invoiced state saves");
    invoices
        .confirm_invoice(underpaid_id, 1_000, now)
        .await
        .expect("the underpaid invoice records its confirmation");
    let underpaid = match payments
        .settle_invoice(
            &underpaid_peer,
            underpaid_id,
            1_000,
            term_amount_msats,
            term_period_seconds,
            now,
        )
        .await
        .expect("the underpayment is recorded")
    {
        PeeringSettlementOutcome::Underpaid(payment) => payment,
        other => panic!("unexpected underpaid outcome: {other:?}"),
    };
    assert_eq!(underpaid.status, PeeringPaymentStatus::Invoiced);
    assert_eq!(underpaid.period_start, None);
    assert_eq!(underpaid.period_end, None);
    assert_eq!(underpaid.last_settled_invoice_id, None);
    assert_eq!(
        underpaid.last_error.as_deref(),
        Some("underpaid: received 1000 of 21000 msats")
    );
    assert_eq!(
        users
            .get_balance_by_pubkey(&underpaid_peer)
            .await
            .expect("the balance reads"),
        0
    );

    // Settling an older invoice must not unlink a successor invoice still outstanding:
    // only the pointer naming the invoice this settlement applied is cleared.
    let replacement_peer = Pubkey::from_byte_array([90; 32]);
    let replacement_id = "invoice-replacement-current";
    let older_id = "invoice-older-than-current";
    users
        .admit_user(&replacement_peer, now)
        .await
        .expect("the replacement payee row exists");
    invoices
        .upsert(&peering_invoice(replacement_id, replacement_peer))
        .await
        .expect("the replacement invoice inserts");
    invoices
        .upsert(&peering_invoice(older_id, replacement_peer))
        .await
        .expect("the older invoice inserts");
    invoices
        .confirm_invoice(older_id, term_amount_msats, now)
        .await
        .expect("the older invoice confirms");
    payments
        .ensure_row(&replacement_peer)
        .await
        .expect("ensure_row");
    let mut replacement_row = payments
        .find_by_peer(&replacement_peer)
        .await
        .expect("find_by_peer")
        .expect("the replacement row exists");
    replacement_row.status = PeeringPaymentStatus::Invoiced;
    replacement_row.current_invoice_id = Some(replacement_id.to_owned());
    replacement_row.term_amount_msats = Some(term_amount_msats);
    replacement_row.term_period_seconds = Some(term_period_seconds);
    payments
        .save(&replacement_row)
        .await
        .expect("the replacement-invoice state saves");
    let older_applied = match payments
        .settle_invoice(
            &replacement_peer,
            older_id,
            term_amount_msats,
            term_amount_msats,
            term_period_seconds,
            now,
        )
        .await
        .expect("the older invoice settles")
    {
        PeeringSettlementOutcome::Applied(payment) => payment,
        other => panic!("unexpected older settlement outcome: {other:?}"),
    };
    assert_eq!(older_applied.status, PeeringPaymentStatus::Active);
    assert_eq!(
        older_applied.current_invoice_id.as_deref(),
        Some(replacement_id),
        "the replacement pointer still names the outstanding invoice"
    );
    assert_eq!(older_applied.renewal_invoice_id, None);
    assert_eq!(
        older_applied.period_start,
        Some(now),
        "the older settlement still grants its paid period"
    );
    assert_eq!(older_applied.period_end, Some(period_end));
    assert_eq!(older_applied.settled_invoice_ids, vec![older_id.to_owned()]);
    let replacement_invoice = invoices
        .find_by_id(replacement_id)
        .await
        .expect("find_by_id")
        .expect("the replacement invoice still exists");
    assert_eq!(replacement_invoice.status, InvoiceStatus::Pending);
    assert_eq!(replacement_invoice.amount_paid, None);
    assert_eq!(replacement_invoice.confirmed_at, None);

    // A preserved renewal pointer keeps the row renewal-pending; settling that renewal later
    // clears its own pointer and returns the row to active.
    let renewal_peer = Pubkey::from_byte_array([91; 32]);
    let outstanding_id = "invoice-outstanding-renewal";
    let older_renewal_id = "invoice-older-than-renewal";
    users
        .admit_user(&renewal_peer, now)
        .await
        .expect("the renewal payee row exists");
    invoices
        .upsert(&peering_invoice(outstanding_id, renewal_peer))
        .await
        .expect("the outstanding renewal inserts");
    invoices
        .upsert(&peering_invoice(older_renewal_id, renewal_peer))
        .await
        .expect("the older renewal inserts");
    invoices
        .confirm_invoice(older_renewal_id, term_amount_msats, now)
        .await
        .expect("the older renewal confirms");
    payments
        .ensure_row(&renewal_peer)
        .await
        .expect("ensure_row");
    let mut renewal_row = payments
        .find_by_peer(&renewal_peer)
        .await
        .expect("find_by_peer")
        .expect("the renewal row exists");
    renewal_row.status = PeeringPaymentStatus::RenewalPending;
    renewal_row.renewal_invoice_id = Some(outstanding_id.to_owned());
    renewal_row.period_start = Some(now);
    renewal_row.period_end = Some(period_end);
    renewal_row.term_amount_msats = Some(term_amount_msats);
    renewal_row.term_period_seconds = Some(term_period_seconds);
    payments
        .save(&renewal_row)
        .await
        .expect("the renewal-pending state saves");
    let applied_older = match payments
        .settle_invoice(
            &renewal_peer,
            older_renewal_id,
            term_amount_msats,
            term_amount_msats,
            term_period_seconds,
            now + Duration::days(1),
        )
        .await
        .expect("the older renewal settles")
    {
        PeeringSettlementOutcome::Applied(payment) => payment,
        other => panic!("unexpected older renewal outcome: {other:?}"),
    };
    assert_eq!(
        applied_older.status,
        PeeringPaymentStatus::RenewalPending,
        "the outstanding renewal pointer keeps the row renewal-pending"
    );
    assert_eq!(
        applied_older.renewal_invoice_id.as_deref(),
        Some(outstanding_id)
    );
    assert_eq!(applied_older.current_invoice_id, None);
    assert_eq!(applied_older.period_start, Some(period_end));
    assert_eq!(
        applied_older.period_end,
        Some(period_end + Duration::days(30))
    );
    assert_eq!(
        applied_older.settled_invoice_ids,
        vec![older_renewal_id.to_owned()]
    );

    let outstanding = invoices
        .find_by_id(outstanding_id)
        .await
        .expect("find_by_id")
        .expect("the outstanding renewal still exists");
    assert_eq!(outstanding.status, InvoiceStatus::Pending);
    assert_eq!(outstanding.amount_paid, None);
    invoices
        .confirm_invoice(outstanding_id, term_amount_msats, now + Duration::days(2))
        .await
        .expect("the outstanding renewal confirms");
    let paid_renewal = match payments
        .settle_invoice(
            &renewal_peer,
            outstanding_id,
            term_amount_msats,
            term_amount_msats,
            term_period_seconds,
            now + Duration::days(2),
        )
        .await
        .expect("the outstanding renewal settles")
    {
        PeeringSettlementOutcome::Applied(payment) => payment,
        other => panic!("unexpected paid renewal outcome: {other:?}"),
    };
    assert_eq!(paid_renewal.status, PeeringPaymentStatus::Active);
    assert_eq!(
        paid_renewal.renewal_invoice_id, None,
        "settling the invoice that owns the renewal pointer clears it"
    );
    assert_eq!(
        paid_renewal.settled_invoice_ids,
        vec![older_renewal_id.to_owned(), outstanding_id.to_owned()]
    );
}
