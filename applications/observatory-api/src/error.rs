//! Single error type and single JSON error shape for every router in
//! this crate (observation, replay, admin). Every error response is
//! `{"error": {"code": "...", "message": "..."}}` with an appropriate
//! HTTP status — never a bare-text body, never an empty body, and
//! `Database`/internal errors never leak their internal detail to the
//! client (logged server-side instead).

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("'{value}' is not a valid {field}")]
    InvalidParameter { field: &'static str, value: String },
    #[error("no {resource} found for the given id(s)")]
    NotFound { resource: &'static str },
    #[error("missing or invalid admin credentials")]
    Unauthorized,
    #[error("database error: {0}")]
    Database(#[from] tokio_postgres::Error),
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Debug, Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: String,
}

impl ApiError {
    fn code(&self) -> &'static str {
        match self {
            ApiError::InvalidParameter { .. } => "INVALID_PARAMETER",
            ApiError::NotFound { .. } => "NOT_FOUND",
            ApiError::Unauthorized => "UNAUTHORIZED",
            ApiError::Database(_) => "INTERNAL_ERROR",
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            ApiError::InvalidParameter { .. } => StatusCode::BAD_REQUEST,
            ApiError::NotFound { .. } => StatusCode::NOT_FOUND,
            ApiError::Unauthorized => StatusCode::UNAUTHORIZED,
            ApiError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// The message sent to the client. `Database`'s real detail is
    /// never included here — only logged server-side by the caller.
    fn client_message(&self) -> String {
        match self {
            ApiError::Database(_) => "internal error".to_string(),
            other => other.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if let ApiError::Database(e) = &self {
            eprintln!("observatory-api: database error: {e}");
        }
        let status = self.status();
        let body = ErrorBody {
            error: ErrorDetail {
                code: self.code(),
                message: self.client_message(),
            },
        };
        (status, Json(body)).into_response()
    }
}

/// Parses a path/query parameter as `u64`, naming the field on failure
/// so the error message/consumer-facing `field` is accurate — not every
/// caller is a "world_id", unlike the single-field version this
/// replaced.
pub fn parse_u64(raw: &str, field: &'static str) -> Result<u64, ApiError> {
    raw.parse::<u64>().map_err(|_| ApiError::InvalidParameter {
        field,
        value: raw.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn body_json(resp: Response) -> serde_json::Value {
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn invalid_parameter_and_not_found_and_unauthorized_all_share_one_json_shape() {
        let cases: Vec<ApiError> = vec![
            ApiError::InvalidParameter {
                field: "world_id",
                value: "abc".into(),
            },
            ApiError::NotFound { resource: "world" },
            ApiError::Unauthorized,
        ];
        for err in cases {
            let resp = err.into_response();
            let value = body_json(resp).await;
            // Every error response has exactly this shape: a top-level
            // "error" object with "code" and "message" string fields.
            let error_obj = value.get("error").expect("missing top-level 'error' key");
            assert!(error_obj.get("code").unwrap().is_string());
            assert!(error_obj.get("message").unwrap().is_string());
        }
    }

    #[test]
    fn each_error_maps_to_the_expected_status_code() {
        assert_eq!(
            ApiError::InvalidParameter {
                field: "tick",
                value: "x".into()
            }
            .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            ApiError::NotFound { resource: "world" }.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(ApiError::Unauthorized.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn parse_u64_names_the_actual_field_that_failed() {
        let err = parse_u64("not-a-number", "region_id").unwrap_err();
        match err {
            ApiError::InvalidParameter { field, value } => {
                assert_eq!(field, "region_id");
                assert_eq!(value, "not-a-number");
            }
            other => panic!("expected InvalidParameter, got {other:?}"),
        }
    }
}
