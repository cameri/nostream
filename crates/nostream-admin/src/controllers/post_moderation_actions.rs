//! `POST <prefix>/admin/moderation/actions`: apply one of the six actions and persist the
//! resulting limits. Mirrors `src/controllers/admin/post-moderation-actions-controller.ts`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use serde_json::json;

use crate::controllers::admin_auth_middleware::Session;
use crate::controllers::admin_json_body_middleware::{
    JsonBody, invalid_request, moderation_action, validation_failed,
};
use crate::controllers::admin_rate_limit_middleware::AdminRateLimited;
use crate::controllers::request_context::ClientInfo;
use crate::controllers::with_admin_controller_request_handler::{
    HandlerResult, error_message, json_response,
};
use crate::state::AdminState;
use crate::utils::moderation::{
    ActionFields, ModerationAction, ModerationError, ModerationLimits, apply_action, normalize,
    read_limits, validation_issues, write_limits,
};

/// Writes the limits into the user document, validates the merged result, saves it with a
/// backup, appends one settings-audit line and records **one** admin audit entry carrying
/// `detail` — the capture's `saveModerationLimitsFromRequest`, which both moderation routes
/// share. It returns the `settings.changed` payload for [`AdminState::write`] to enqueue.
///
/// It runs inside that write, which holds the settings write lock, so the read, the change,
/// the validation and the save are one step, on the blocking pool, because every step is
/// file work (#1214).
pub fn persist(
    state: &AdminState,
    defaults: &serde_yaml::Value,
    limits: &ModerationLimits,
    action: &str,
    detail: Option<serde_json::Value>,
    remote_address: &str,
) -> Result<serde_json::Value, ModerationError> {
    let normalized = normalize(limits)?;
    let user = write_limits(
        &state.user_document().map_err(|error| {
            ModerationError::Message(format!("the settings could not be read: {error}"))
        })?,
        &normalized,
    );
    let merged = nostream_config::merge(defaults, &user);
    let issues = validation_issues(&merged, defaults);
    if !issues.is_empty() {
        return Err(ModerationError::Validation(issues));
    }

    state.save_user_settings(&user).map_err(|error| {
        ModerationError::Message(format!("the settings could not be written: {error}"))
    })?;
    // The paths carry no values, so there is nothing to redact.
    let changes = json!([
        { "path": "limits.event.pubkey", "reload": "restart-required" },
        { "path": "limits.event.kind", "reload": "restart-required" },
        { "path": "limits.event.whitelists", "reload": "restart-required" },
    ]);
    let _ = state.append_settings_audit(json!({
        "timestamp": crate::state::iso8601(state.clock().now_ms()),
        "action": "settings.updated",
        "changes": changes.clone(),
        "remoteAddress": remote_address,
    }));
    // One entry per action: the detail rides on it rather than on a second append.
    crate::controllers::post_login::record_audit(state, action, remote_address, detail);
    // The ordinary settings-change message, so the operator's `settings.changed` toggle
    // governs these alerts as it governs every other settings write.
    Ok(json!({
        "changes": changes,
        "remoteAddress": remote_address,
    }))
}

pub async fn handle(
    State(state): State<Arc<AdminState>>,
    _limited: AdminRateLimited,
    _session: Session,
    client: ClientInfo,
    JsonBody(body): JsonBody,
) -> HandlerResult {
    let Some((action, pubkey, ip)) = moderation_action(&body) else {
        return Ok(invalid_request());
    };
    let Some(action) = ModerationAction::parse(&action) else {
        return Ok(invalid_request());
    };

    // The current limits, the change, the validation and the save are one write.
    let fields = ActionFields { pubkey, ip };
    state
        .write(
            move |state| match act_locked(state, action, &fields, &client.address) {
                Ok(Ok((next, payload))) => (
                    Some(payload),
                    Ok(json_response(
                        StatusCode::OK,
                        &json!({ "ok": true, "limits": next }),
                    )),
                ),
                Ok(Err(error)) => (None, Ok(moderation_error_response(error))),
                Err(error) => (None, Err(error.into())),
            },
        )
        .await?
}

/// The action's file steps, in [`AdminState::write`] (#1214): the current limits, the change
/// and [`persist`]. The new limits come back with the `settings.changed` payload.
#[allow(clippy::type_complexity)]
fn act_locked(
    state: &AdminState,
    action: ModerationAction,
    fields: &ActionFields,
    remote_address: &str,
) -> Result<Result<(ModerationLimits, serde_json::Value), ModerationError>, crate::error::AdminError>
{
    let (merged, defaults) = state.merged_document()?;
    let current = read_limits(&merged);
    let next = match apply_action(&current, action, fields) {
        Ok(next) => next,
        Err(error) => return Ok(Err(error)),
    };

    let detail = json!({
        "action": action.as_str(),
        "pubkey": fields.pubkey,
        "ip": fields.ip,
    });
    Ok(persist(
        state,
        &defaults,
        &next,
        "moderation.action",
        Some(detail),
        remote_address,
    )
    .map(|payload| (next, payload)))
}

/// The capture's two failure shapes: `Validation failed` with issues, or a bare message.
pub fn moderation_error_response(error: ModerationError) -> axum::response::Response {
    match error {
        ModerationError::Validation(issues) => validation_failed(&issues),
        ModerationError::Message(message) => error_message(StatusCode::BAD_REQUEST, &message),
    }
}
