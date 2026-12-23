//! `PATCH <prefix>/admin/settings`: validate each path, merge the changes into the user
//! document, validate the merged result, write it with a backup, audit it, and enqueue the
//! `settings.changed` row. Mirrors `src/controllers/admin/patch-settings-controller.ts`.
//!
//! The sequence is [`apply`] — transport-free, over the admin state and the body's JSON object —
//! because the MCP server's `settings_set` tool performs the same write (R13). [`handle`] is the
//! HTTP edge: the extractors, then that call, then the response.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use serde_json::{Map, Value, json};

use crate::controllers::admin_auth_middleware::Session;
use crate::controllers::admin_json_body_middleware::{
    JsonBody, SettingsChange, SettingsPatch, invalid_request_body, settings_patch,
    validation_failed_body,
};
use crate::controllers::admin_rate_limit_middleware::AdminRateLimited;
use crate::controllers::request_context::ClientInfo;
use crate::controllers::with_admin_controller_request_handler::{HandlerResult, json_response};
use crate::error::{AdminError, InvalidRequest};
use crate::state::AdminState;

/// What one settings write produced: the controller's body, or its refusal with its status.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsWrite {
    /// The controller's `200` body, verbatim.
    Written(Value),
    /// The controller's `400` body, and the status every refusal carries.
    Refused { status: StatusCode, body: Value },
}

/// `getSettingsReloadBehavior`: while no daemon subsystem re-reads settings at runtime, every
/// write requires a relay restart (`restart-required`, ADR 0014 D8).
pub fn reload_behavior(_path: &str) -> &'static str {
    "restart-required"
}

fn redacted_change(change: &SettingsChange) -> Value {
    let value = serde_yaml::from_str::<serde_yaml::Value>(&change.value.to_string())
        .unwrap_or(serde_yaml::Value::Null);
    let redacted = nostream_config::redaction::redact_settings_value(&change.path, &value);
    serde_json::to_value(redacted).unwrap_or(Value::Null)
}

/// Applies the patch to the user document, then derives the merged document the save will
/// produce from it, so validation sees what the next read will.
fn apply_changes(
    user: &serde_yaml::Value,
    defaults: &serde_yaml::Value,
    changes: &[SettingsChange],
) -> Result<(serde_yaml::Value, serde_yaml::Value), AdminError> {
    let mut next_user = user.clone();
    for change in changes {
        let value = serde_yaml::from_str::<serde_yaml::Value>(&change.value.to_string()).map_err(
            |source| AdminError::Invalid {
                reason: InvalidRequest::YamlValue {
                    path: change.path.clone(),
                    source,
                },
            },
        )?;
        // `null` is a value, not an absent one: the capture's schema is
        // `z.custom(v => v !== undefined)` (`admin-settings-schema.ts:6`), so it reaches the
        // validator and answers `400 Validation failed … Expected string, got null`.
        next_user = nostream_config::path::set_by_path(&next_user, &change.path, value).map_err(
            |source| AdminError::Invalid {
                reason: InvalidRequest::SetPath {
                    path: change.path.clone(),
                    source,
                },
            },
        )?;
    }

    // The merged document is the deep merge of the defaults with the saved document, never the
    // old merged document with the value poked into it: a container write replaces the whole
    // block, and poking it drops the defaults' keys the next read restores (an operator's
    // `admin.notifications` without `events` or `retry`).
    let next_merged = nostream_config::merge(defaults, &next_user);

    Ok((next_user, next_merged))
}

/// The read → guard → merge → validate → save → audit → outbox sequence, transport-free.
///
/// `remote_address` is the HTTP caller's address, and the empty string for a caller that has
/// none: the audit's `remoteAddress` is then omitted rather than written blank.
pub async fn apply(
    state: &Arc<AdminState>,
    body: &Map<String, Value>,
    remote_address: &str,
) -> Result<SettingsWrite, AdminError> {
    let Some(SettingsPatch { changes, list_form }) = settings_patch(body) else {
        return Ok(SettingsWrite::Refused {
            status: StatusCode::BAD_REQUEST,
            body: invalid_request_body(),
        });
    };

    // The whole read → change → validate → write sequence is one write under the settings
    // write lock, so a concurrent save cannot land between this request's read and its write.
    let remote_address = remote_address.to_owned();
    state
        .write(
            move |state| match write_locked(state, &changes, list_form, &remote_address) {
                Ok((write, outbox_payload)) => (outbox_payload, Ok(write)),
                Err(error) => (None, Err(error)),
            },
        )
        .await?
}

/// The locked steps that touch files: read, guard, merge, validate, save, audit. They run in
/// [`AdminState::write`] (#1214); the `settings.changed` payload of a write comes back so
/// that it is enqueued under the same lock.
fn write_locked(
    state: &AdminState,
    changes: &[SettingsChange],
    list_form: bool,
    remote_address: &str,
) -> Result<(SettingsWrite, Option<Value>), AdminError> {
    let defaults = state.defaults_document()?;

    // The path guards, before anything is written: a write-protected path first, then the
    // schema check (Value 14).
    let mut issues = Vec::new();
    for change in changes {
        if nostream_config::redaction::is_write_protected_settings_path(&change.path) {
            issues.push(nostream_config::Issue::new(
                change.path.clone(),
                "Path is write-protected",
            ));
            continue;
        }
        match nostream_config::path::validate_path_against_defaults(&defaults, &change.path) {
            Ok(found) => issues.extend(found),
            Err(error) => issues.push(nostream_config::Issue::new(
                change.path.clone(),
                error.to_string(),
            )),
        }
    }
    if !issues.is_empty() {
        return Ok((
            SettingsWrite::Refused {
                status: StatusCode::BAD_REQUEST,
                body: validation_failed_body(&issues),
            },
            None,
        ));
    }

    let user = state.user_document()?;
    let Ok((next_user, next_merged)) = apply_changes(&user, &defaults, changes) else {
        return Ok((
            SettingsWrite::Refused {
                status: StatusCode::BAD_REQUEST,
                body: invalid_request_body(),
            },
            None,
        ));
    };

    // The paths of the request were checked above, but a change to a path that holds a
    // protected value, such as replacing `admin`, writes that value too. Compare what would
    // be saved with what is stored.
    let changed_protected =
        nostream_config::redaction::changed_write_protected_settings_paths(&user, &next_user);
    if !changed_protected.is_empty() {
        let issues: Vec<nostream_config::Issue> = changed_protected
            .into_iter()
            .map(|path| nostream_config::Issue::new(path, "Path is write-protected"))
            .collect();
        return Ok((
            SettingsWrite::Refused {
                status: StatusCode::BAD_REQUEST,
                body: validation_failed_body(&issues),
            },
            None,
        ));
    }

    let validation = nostream_config::validate_document_and_fit(&next_merged, &defaults);
    if !validation.is_empty() {
        return Ok((
            SettingsWrite::Refused {
                status: StatusCode::BAD_REQUEST,
                body: validation_failed_body(&validation),
            },
            None,
        ));
    }

    state.save_user_settings(&next_user)?;

    let updated: Vec<Value> = changes
        .iter()
        .map(|change| {
            json!({
                "path": change.path,
                "value": redacted_change(change),
                "reload": reload_behavior(&change.path),
            })
        })
        .collect();

    let audit_changes: Vec<Value> = updated
        .iter()
        .map(|change| json!({ "path": change["path"], "reload": change["reload"] }))
        .collect();
    let mut settings_audit = json!({
        "timestamp": crate::state::iso8601(state.clock().now_ms()),
        "action": "settings.updated",
        "changes": audit_changes,
    });
    let mut outbox_payload = json!({ "changes": updated });
    with_remote_address(&mut settings_audit, remote_address);
    with_remote_address(&mut outbox_payload, remote_address);
    let _ = state.append_settings_audit(settings_audit);
    crate::controllers::post_login::record_audit(state, "settings.updated", remote_address, None);

    let body = match updated.as_slice() {
        [only] if !list_form => json!({
            "ok": true,
            "path": only["path"],
            "value": only["value"],
            "reload": only["reload"],
        }),
        _ => json!({ "ok": true, "changes": updated }),
    };
    Ok((SettingsWrite::Written(body), Some(outbox_payload)))
}

/// Adds `remoteAddress` to a record, and leaves the key out when there is none — the same
/// convention [`record_audit`](crate::controllers::post_login::record_audit) uses, so a write
/// from a caller with no address (the MCP server's stdio client) records no address rather
/// than a blank one.
fn with_remote_address(document: &mut Value, remote_address: &str) {
    if !remote_address.is_empty() {
        document["remoteAddress"] = json!(remote_address);
    }
}

pub async fn handle(
    State(state): State<Arc<AdminState>>,
    _limited: AdminRateLimited,
    _session: Session,
    client: ClientInfo,
    JsonBody(body): JsonBody,
) -> HandlerResult {
    match apply(&state, &body, &client.address).await? {
        SettingsWrite::Written(body) => Ok(json_response(StatusCode::OK, &body)),
        SettingsWrite::Refused { status, body } => Ok(json_response(status, &body)),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn the_reload_class_is_the_capture_s() {
        for path in [
            "workers.count",
            "payments",
            "payments.enabled",
            "network.maxPayloadSize",
            "wot.enabled",
            "info.name",
        ] {
            assert_eq!(reload_behavior(path), "restart-required", "{path}");
        }
    }

    #[test]
    fn a_change_lands_in_both_documents() {
        let user: serde_yaml::Value = serde_yaml::from_str("info:\n  name: Old\n").unwrap();
        let defaults: serde_yaml::Value =
            serde_yaml::from_str("info:\n  name: Old\n  description: shipped\n").unwrap();
        let changes = vec![SettingsChange {
            path: "info.name".to_owned(),
            value: json!("New"),
        }];
        let (next_user, next_merged) = apply_changes(&user, &defaults, &changes).unwrap();
        assert_eq!(
            next_user["info"]["name"],
            serde_yaml::Value::String("New".to_owned())
        );
        assert_eq!(
            next_merged["info"]["name"],
            serde_yaml::Value::String("New".to_owned())
        );
        assert_eq!(
            next_merged["info"]["description"],
            serde_yaml::Value::String("shipped".to_owned())
        );
    }

    #[test]
    fn apply_changes_reports_the_typed_yaml_and_path_refusals() {
        let defaults: serde_yaml::Value = serde_yaml::from_str("info:\n  name: Old\n").unwrap();
        let malformed = json!("\u{7f}");
        let yaml_error = apply_changes(
            &defaults,
            &defaults,
            &[SettingsChange {
                path: "info.name".to_owned(),
                value: malformed,
            }],
        )
        .unwrap_err();
        assert!(matches!(
            &yaml_error,
            AdminError::Invalid {
                reason: InvalidRequest::YamlValue { path, .. }
            } if path == "info.name"
        ));
        assert!(
            yaml_error
                .to_string()
                .starts_with("admin request is invalid: info.name: ")
        );

        let user = serde_yaml::Value::String("not a mapping".to_owned());
        let path_error = apply_changes(
            &user,
            &defaults,
            &[SettingsChange {
                path: "info.name".to_owned(),
                value: json!("New"),
            }],
        )
        .unwrap_err();
        assert!(matches!(
            &path_error,
            AdminError::Invalid {
                reason: InvalidRequest::SetPath {
                    path,
                    source: nostream_config::path::PathError::SetKeyOnNonObject(_),
                }
            } if path == "info.name"
        ));
        assert_eq!(
            path_error.to_string(),
            "admin request is invalid: info.name: Cannot set key info on non-object path"
        );
    }
}
