//! The four admin doors a stored typed-only document cannot reach through the router.
//!
//! `admin_enabled` calls `AdminState::settings` on every admin request, and that read falls
//! back to the shipped defaults when the merged document does not fit the typed schema — and
//! the shipped defaults carry `admin.enabled: false` — so every admin route answers
//! `404 Not Found` while such a document is stored. These tests therefore call the handlers
//! directly: the handler, the settings write lock, the composition, the refusal body and the
//! save decision are the production code, and only the route's middleware is skipped.
//!
//! Each case seeds the fault by writing `limits.event.pow.periodMs: 1000.5` into the fixture's
//! document after start — keeping its `admin` block, so the file is a real operator document
//! with one fault the walk approves and the typed schema refuses.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use axum::extract::State;
use common::TestServer;
use nostream_admin::controllers::admin_auth_middleware::Session;
use nostream_admin::controllers::admin_json_body_middleware::JsonBody;
use nostream_admin::controllers::admin_rate_limit_middleware::AdminRateLimited;
use nostream_admin::controllers::request_context::{ClientInfo, RequestDocument};
use nostream_admin::controllers::{
    patch_moderation_limits, patch_notifications, post_moderation_actions, post_settings_validate,
};
use nostream_admin::error::{AdminError, InternalFailure};
use serde_json::{Map, Value, json};

/// A 64-character hex pubkey, the form both moderation routes accept.
const PUBKEY: &str = "abababababababababababababababababababababababababababababababab";

/// Writes the typed-only fault into the fixture's document and returns its bytes as written.
fn store_the_typed_fault(server: &TestServer) -> Vec<u8> {
    let path = server.config_dir.join("settings.yaml");
    let document: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let document = nostream_config::path::set_by_path(
        &document,
        "limits.event.pow.periodMs",
        serde_yaml::from_str("1000.5").unwrap(),
    )
    .unwrap();
    let written = serde_yaml::to_string(&document).unwrap().into_bytes();
    std::fs::write(&path, &written).unwrap();
    written
}

/// The refusal body every write path answers, by value: this workspace builds `serde_json`
/// without `preserve_order`, so the bytes carry `message` before `path`.
fn validation_failed() -> Value {
    json!({
        "error": "Validation failed",
        "issues": [{ "path": "limits.event.pow.periodMs", "message": "must be a whole number" }],
    })
}

/// The request body in the shape [`JsonBody`] carries.
fn body_as_object(body: &Value) -> Map<String, Value> {
    body.as_object().unwrap().clone()
}

async fn body_of(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn stored(server: &TestServer) -> Vec<u8> {
    std::fs::read(server.config_dir.join("settings.yaml")).unwrap()
}

async fn outbox_rows(server: &TestServer) -> Vec<nostream_storage::repositories::OutboxMessage> {
    server
        .state
        .stores()
        .notification_outbox
        .claim_batch(50)
        .await
        .expect("the outbox")
}

#[tokio::test]
async fn post_settings_validate_reports_a_typed_fault() {
    let server = TestServer::start().await;
    store_the_typed_fault(&server);

    let (merged, defaults) = server.state.merged_document().unwrap();
    let response = post_settings_validate::handle(
        State(Arc::clone(&server.state)),
        AdminRateLimited,
        Session {
            expires_at: i64::MAX,
        },
        RequestDocument {
            merged: Arc::new(merged),
            defaults: Arc::new(defaults),
        },
    )
    .await
    .unwrap();

    assert_eq!(response.status(), 200);
    assert_eq!(
        body_of(response).await,
        json!({
            "valid": false,
            "issues": [{ "path": "limits.event.pow.periodMs", "message": "must be a whole number" }],
        })
    );
}

#[tokio::test]
async fn a_notifications_patch_is_refused_when_the_document_does_not_fit_the_typed_schema() {
    let server = TestServer::start().await;
    let written = store_the_typed_fault(&server);

    let body = json!({ "enabled": true });
    let response = patch_notifications::handle(
        State(Arc::clone(&server.state)),
        AdminRateLimited,
        Session {
            expires_at: i64::MAX,
        },
        ClientInfo {
            address: String::new(),
            secure: false,
        },
        JsonBody(body_as_object(&body)),
    )
    .await
    .unwrap();

    assert_eq!(response.status(), 400);
    assert_eq!(body_of(response).await, validation_failed());
    assert_eq!(stored(&server), written, "the refused patch wrote nothing");
    assert!(
        outbox_rows(&server).await.is_empty(),
        "a refused write queues no settings.changed row"
    );
}

#[tokio::test]
async fn a_notifications_patch_reports_a_non_mapping_user_document_as_settings_path() {
    let server = TestServer::start().await;
    std::fs::write(server.config_dir.join("settings.yaml"), "scalar\n").unwrap();

    let body = json!({ "enabled": true });
    let error = patch_notifications::handle(
        State(Arc::clone(&server.state)),
        AdminRateLimited,
        Session {
            expires_at: i64::MAX,
        },
        ClientInfo {
            address: String::new(),
            secure: false,
        },
        JsonBody(body_as_object(&body)),
    )
    .await
    .expect_err("a non-mapping settings document cannot take the notifications block");

    assert!(matches!(
        &error.0,
        AdminError::Internal(InternalFailure::SettingsPath { path, .. })
            if path == "admin.notifications"
    ));
    assert_eq!(
        error.0.to_string(),
        "admin.notifications: Cannot set key admin on non-object path"
    );
}

#[tokio::test]
async fn a_panicking_settings_closure_is_a_typed_blocking_task_join_error() {
    let server = TestServer::start().await;

    let error = server
        .state
        .write::<()>(|_| panic!("settings closure failed"))
        .await
        .expect_err("the blocking task panic is reported");

    assert!(matches!(
        error,
        AdminError::Internal(InternalFailure::BlockingTaskJoin { .. })
    ));
}

#[tokio::test]
async fn a_moderation_action_is_refused_when_the_document_does_not_fit_the_typed_schema() {
    let server = TestServer::start().await;
    let written = store_the_typed_fault(&server);

    let body = json!({ "action": "ban-pubkey", "pubkey": PUBKEY });
    let response = post_moderation_actions::handle(
        State(Arc::clone(&server.state)),
        AdminRateLimited,
        Session {
            expires_at: i64::MAX,
        },
        ClientInfo {
            address: String::new(),
            secure: false,
        },
        JsonBody(body_as_object(&body)),
    )
    .await
    .unwrap();

    assert_eq!(response.status(), 400);
    assert_eq!(body_of(response).await, validation_failed());
    assert_eq!(stored(&server), written, "the refused action wrote nothing");
    assert!(
        outbox_rows(&server).await.is_empty(),
        "a refused write queues no settings.changed row"
    );
}

#[tokio::test]
async fn a_limits_patch_is_refused_when_the_document_does_not_fit_the_typed_schema() {
    let server = TestServer::start().await;
    let written = store_the_typed_fault(&server);

    let body = json!({ "pubkey": { "blacklist": [PUBKEY] } });
    let response = patch_moderation_limits::handle(
        State(Arc::clone(&server.state)),
        AdminRateLimited,
        Session {
            expires_at: i64::MAX,
        },
        ClientInfo {
            address: String::new(),
            secure: false,
        },
        JsonBody(body_as_object(&body)),
    )
    .await
    .unwrap();

    assert_eq!(response.status(), 400);
    assert_eq!(body_of(response).await, validation_failed());
    assert_eq!(
        stored(&server),
        written,
        "the refused limits patch wrote nothing"
    );
    assert!(
        outbox_rows(&server).await.is_empty(),
        "a refused write queues no settings.changed row"
    );
}
