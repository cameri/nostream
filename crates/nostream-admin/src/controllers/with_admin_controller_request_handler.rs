//! `withAdminController`: typed client errors become their statuses and the rest become the
//! capture's logged `500 {"error":"Internal Server Error"}`.
//!
//! Every controller returns [`HandlerResult`]; the wrapper is the [`IntoResponse`] of
//! [`HandlerError`], so no controller writes the failure body itself.

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::error::{AdminError, EscapedAdminError};

/// A controller failure, rendered as a typed client error or the capture's 500.
#[derive(Debug)]
pub struct HandlerError(pub AdminError);

impl From<AdminError> for HandlerError {
    fn from(error: AdminError) -> Self {
        Self(error)
    }
}

impl From<nostream_config::ConfigError> for HandlerError {
    fn from(error: nostream_config::ConfigError) -> Self {
        Self(AdminError::Config(error))
    }
}

impl From<nostream_storage::StorageError> for HandlerError {
    fn from(error: nostream_storage::StorageError) -> Self {
        Self(AdminError::Storage(error))
    }
}

impl IntoResponse for HandlerError {
    fn into_response(self) -> Response {
        match self.0 {
            AdminError::Invalid { reason } => {
                error_message(StatusCode::BAD_REQUEST, &reason.to_string())
            }
            AdminError::Unauthorised => error_message(StatusCode::UNAUTHORIZED, "Unauthorized"),
            error => {
                tracing::error!(
                    error = %EscapedAdminError(&error),
                    "admin request failed"
                );
                error_message(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
            }
        }
    }
}

/// A controller result.
pub type HandlerResult = Result<Response, HandlerError>;

/// `{"error": "<message>"}` with `content-type: application/json`.
pub fn error_message(status: StatusCode, message: &str) -> Response {
    json_response(status, &json!({ "error": message }))
}

/// A JSON body with `content-type: application/json`.
pub fn json_response(status: StatusCode, body: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

/// A JSON body with `content-type: application/json` and one extra header.
pub fn json_response_with_header(
    status: StatusCode,
    body: &Value,
    name: header::HeaderName,
    value: &str,
) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json"), (name, value)],
        body.to_string(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::fmt;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::error::{InternalFailure, InvalidRequest};

    #[derive(Clone, Default)]
    struct EventLog(Arc<Mutex<Vec<String>>>);

    struct FieldVisitor<'a>(&'a mut Vec<String>);

    impl tracing::field::Visit for FieldVisitor<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
            self.0.push(format!("{}={value:?}", field.name()));
        }
    }

    impl tracing::Subscriber for EventLog {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = Vec::new();
            event.record(&mut FieldVisitor(&mut fields));
            self.0.lock().unwrap().push(fields.join(" "));
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    impl EventLog {
        fn entries(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    fn recorded_error(error: AdminError) -> (Response, Vec<String>) {
        let log = EventLog::default();
        let response =
            tracing::subscriber::with_default(log.clone(), || HandlerError(error).into_response());
        (response, log.entries())
    }

    async fn body_text(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        String::from_utf8(bytes.to_vec()).expect("utf-8 body")
    }

    #[test]
    fn the_capture_s_messages_are_the_bodies() {
        let response = error_message(StatusCode::UNAUTHORIZED, "Unauthorized");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
    }

    #[tokio::test]
    async fn invalid_and_unauthorised_are_typed_client_errors_and_other_failures_log_500() {
        let (response, log) = recorded_error(AdminError::Invalid {
            reason: InvalidRequest::WindowHours { max: 720 },
        });
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
        assert!(log.is_empty(), "client errors do not log: {log:?}");
        assert_eq!(
            body_text(response).await,
            r#"{"error":"windowHours must be an integer between 1 and 720"}"#
        );

        let (response, log) = recorded_error(AdminError::Unauthorised);
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
        assert!(log.is_empty(), "client errors do not log: {log:?}");
        assert_eq!(body_text(response).await, r#"{"error":"Unauthorized"}"#);

        let (response, log) =
            recorded_error(AdminError::Internal(InternalFailure::ReVerificationFailed));
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
        assert_eq!(log.len(), 1, "the 500 path logs once: {log:?}");
        assert!(
            log[0].contains("admin request failed"),
            "the 500 log names the failure: {log:?}"
        );
        assert_eq!(
            body_text(response).await,
            r#"{"error":"Internal Server Error"}"#
        );
    }
}
