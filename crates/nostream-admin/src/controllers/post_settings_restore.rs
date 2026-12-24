//! `POST <prefix>/admin/settings/restore`: restore a named backup. Mirrors
//! `src/controllers/admin/post-settings-restore-controller.ts` — a failure is `400 {"error":…}`
//! with the message the failure carries.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use nostream_config::ConfigError;
use nostream_config::store::{backup_filename, is_backup_filename};
use nostream_storage::error::EscapedStr;

use crate::controllers::admin_auth_middleware::Session;
use crate::controllers::admin_json_body_middleware::{JsonBody, invalid_request, restore_filename};
use crate::controllers::admin_rate_limit_middleware::AdminRateLimited;
use crate::controllers::request_context::ClientInfo;
use crate::controllers::with_admin_controller_request_handler::{
    HandlerResult, error_message, json_response,
};
use crate::state::AdminState;

pub async fn handle(
    State(state): State<Arc<AdminState>>,
    _limited: AdminRateLimited,
    _session: Session,
    client: ClientInfo,
    JsonBody(body): JsonBody,
) -> HandlerResult {
    let Some(filename) = restore_filename(&body) else {
        return Ok(invalid_request());
    };

    // The restored document replaces the user file, so it is a settings write. It queues no
    // `settings.changed` row, as the capture's controller queues none.
    state
        .write(move |state| (None, restore_locked(state, &filename, &client.address)))
        .await?
}

/// The earliest backup timestamp at or after `state.now_utc()` whose filename is not already
/// in the backups directory, stepping one millisecond at a time (#1637): under the epoch
/// fallback every restore would otherwise copy over the same recovery file.
fn free_backup_timestamp(state: &AdminState) -> Result<DateTime<Utc>, ConfigError> {
    let backups = &state.paths().backups_dir;
    let mut at = state.now_utc();
    loop {
        let name = backup_filename(at);
        if !is_backup_filename(&name) {
            return Err(ConfigError::Write {
                path: backups.clone(),
                source: std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "no valid backup filename at this timestamp",
                ),
            });
        }
        if !backups.join(&name).exists() {
            return Ok(at);
        }
        let Some(next) = at.checked_add_signed(Duration::milliseconds(1)) else {
            return Err(ConfigError::Write {
                path: backups.clone(),
                source: std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "no free backup timestamp at the end of the representable range",
                ),
            });
        };
        at = next;
    }
}

/// The restore's file steps, in [`AdminState::write`] (#1214).
fn restore_locked(state: &AdminState, filename: &str, remote_address: &str) -> HandlerResult {
    let defaults = state.defaults_document()?;

    let restored = free_backup_timestamp(state).and_then(|at| {
        nostream_config::store::restore_backup(state.paths(), &defaults, filename, at)
    });
    match restored {
        Ok(_) => {
            let _ = state.append_settings_audit(serde_json::json!({
                "timestamp": crate::state::iso8601(state.clock().now_ms()),
                "action": "settings.restored",
                "filename": filename,
                "remoteAddress": remote_address,
            }));
            crate::controllers::post_login::record_audit(
                state,
                "settings.restored",
                remote_address,
                None,
            );
            Ok(json_response(
                StatusCode::OK,
                &serde_json::json!({ "ok": true, "filename": filename }),
            ))
        }
        // The refusal is the rendered `ConfigError` escaped once here, its only writer: the
        // joined paths carry operator keys, and a newline in one must not survive the decode
        // (`ConfigError`'s `Display` stays verbatim, ADR 0022 D4, #1473).
        Err(error) => Ok(error_message(
            StatusCode::BAD_REQUEST,
            &EscapedStr(&error.to_string()).to_string(),
        )),
    }
}
