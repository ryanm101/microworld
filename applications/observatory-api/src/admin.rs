//! Admin router shell (W3.3). Structurally separate from `observation`:
//! `AdminState` holds only the expected bearer token — no database
//! handle, no MQTT handle, nothing a handler here could use to mutate
//! simulation state even if it tried. The real admin command handlers
//! (pause/resume/checkpoint/restore/...) belong to `genesis-cli`'s
//! domain from Phase A and are not duplicated here; this proves the
//! auth boundary is real, ahead of those handlers landing.
//!
//! The auth check is a `route_layer` applied directly to this
//! sub-router, before it is merged with `observation`'s router in
//! `main.rs`. A request to an observation route never passes through
//! this middleware at all — it isn't a shared handler branching on a
//! permission check, it's a different middleware stack entirely.

use axum::{
    extract::{Request, State},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::error::ApiError;

#[derive(Debug, Clone)]
pub struct AdminState {
    pub expected_token: String,
}

const AUTH_HEADER: &str = "authorization";
const BEARER_PREFIX: &str = "Bearer ";

async fn require_admin_token(
    State(state): State<AdminState>,
    req: Request,
    next: Next,
) -> Response {
    let presented = req
        .headers()
        .get(AUTH_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(BEARER_PREFIX));

    match presented {
        Some(token) if token == state.expected_token => next.run(req).await,
        // Same {"error": {"code", "message"}} JSON shape every other
        // error path in this crate uses — an empty 401 body would be
        // the one inconsistent error response in the whole API.
        _ => ApiError::Unauthorized.into_response(),
    }
}

async fn ping_handler() -> &'static str {
    "admin ok"
}

pub fn router(state: AdminState) -> Router {
    Router::new()
        .route("/admin/ping", get(ping_handler))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_admin_token,
        ))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request as HttpRequest, StatusCode};
    use tower::ServiceExt;

    fn test_state() -> AdminState {
        AdminState {
            expected_token: "secret-token".to_string(),
        }
    }

    #[tokio::test]
    async fn a_request_with_no_authorization_header_is_rejected() {
        let app = router(test_state());
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_request_with_the_wrong_token_is_rejected() {
        let app = router(test_state());
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/ping")
                    .header("authorization", "Bearer wrong-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_request_with_the_correct_token_succeeds() {
        let app = router(test_state());
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/ping")
                    .header("authorization", "Bearer secret-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn an_unauthorized_response_has_the_same_json_error_shape_as_other_routes() {
        use axum::body::to_bytes;

        let app = router(test_state());
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .expect("401 body must be the shared JSON error shape, not empty/plain-text");
        assert_eq!(value["error"]["code"], "UNAUTHORIZED");
        assert!(value["error"]["message"].is_string());
    }

    #[tokio::test]
    async fn a_malformed_authorization_header_without_the_bearer_prefix_is_rejected() {
        let app = router(test_state());
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/admin/ping")
                    .header("authorization", "secret-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}
