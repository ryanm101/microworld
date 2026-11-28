//! Read-only observation router (W3.1 REST + W3.2 WebSocket relay).
//!
//! `ObservationState` holds a `tokio_postgres::Client` (used only for
//! `SELECT`s in this module — no `execute`/`INSERT`/`UPDATE` call exists
//! anywhere here) and a `broadcast::Sender` fed by a separate MQTT
//! listener task (started in `main.rs`, not by this module), used only
//! to relay already-published telemetry to WebSocket clients. Neither
//! field can be used to mutate simulation state.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, Query, State,
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::broadcast;

#[derive(Debug, Clone)]
pub struct ObservationState {
    pub db: Arc<tokio_postgres::Client>,
    /// Fed by the MQTT listener task with `(topic, payload)` pairs.
    pub telemetry_relay: broadcast::Sender<(String, Vec<u8>)>,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("'{0}' is not a valid world id")]
    InvalidWorldId(String),
    #[error("no status recorded for world {0}")]
    NotFound(u64),
    #[error("database error: {0}")]
    Database(#[from] tokio_postgres::Error),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            ApiError::InvalidWorldId(_) => StatusCode::BAD_REQUEST,
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            // Internal detail is logged server-side, never leaked to the client.
            ApiError::Database(e) => {
                eprintln!("observatory-api: database error: {e}");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        let message = match &self {
            ApiError::Database(_) => "internal error".to_string(),
            other => other.to_string(),
        };
        (status, message).into_response()
    }
}

fn parse_world_id(raw: &str) -> Result<u64, ApiError> {
    raw.parse::<u64>()
        .map_err(|_| ApiError::InvalidWorldId(raw.to_string()))
}

#[derive(Debug, Serialize)]
pub struct WorldStatusResponse {
    pub world_id: u64,
    pub lifecycle: String,
}

async fn get_world_status(
    Path(world_id_raw): Path<String>,
    State(state): State<ObservationState>,
) -> Result<Json<WorldStatusResponse>, ApiError> {
    let world_id = parse_world_id(&world_id_raw)?;
    let row = state
        .db
        .query_opt(
            "SELECT lifecycle FROM world_status_history \
             WHERE world_id = $1 ORDER BY received_at DESC LIMIT 1",
            &[&(world_id as i64)],
        )
        .await?
        .ok_or(ApiError::NotFound(world_id))?;
    Ok(Json(WorldStatusResponse {
        world_id,
        lifecycle: row.get(0),
    }))
}

#[derive(Debug, Deserialize)]
struct HistoryParams {
    limit: Option<i64>,
}

const DEFAULT_HISTORY_LIMIT: i64 = 100;
const MAX_HISTORY_LIMIT: i64 = 1000;

#[derive(Debug, Serialize)]
pub struct ClockHistoryEntry {
    pub authorized_tick: i64,
}

async fn get_world_clock_history(
    Path(world_id_raw): Path<String>,
    Query(params): Query<HistoryParams>,
    State(state): State<ObservationState>,
) -> Result<Json<Vec<ClockHistoryEntry>>, ApiError> {
    let world_id = parse_world_id(&world_id_raw)?;
    let limit = params
        .limit
        .unwrap_or(DEFAULT_HISTORY_LIMIT)
        .clamp(1, MAX_HISTORY_LIMIT);
    let rows = state
        .db
        .query(
            "SELECT authorized_tick FROM world_clock_history \
             WHERE world_id = $1 ORDER BY received_at DESC LIMIT $2",
            &[&(world_id as i64), &limit],
        )
        .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| ClockHistoryEntry {
                authorized_tick: r.get(0),
            })
            .collect(),
    ))
}

async fn ws_handler(
    Path(world_id_raw): Path<String>,
    State(state): State<ObservationState>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let world_id = parse_world_id(&world_id_raw)?;
    Ok(
        ws.on_upgrade(move |socket| {
            relay_loop(socket, world_id, state.telemetry_relay.subscribe())
        }),
    )
}

/// Relays telemetry published for `world_id` to one WebSocket client.
/// A client disconnecting (send error) ends this task cleanly — it does
/// not panic, and does not affect the `broadcast` channel or any other
/// connected client, since `broadcast::Receiver`s are independent.
async fn relay_loop(
    mut socket: WebSocket,
    world_id: u64,
    mut rx: broadcast::Receiver<(String, Vec<u8>)>,
) {
    let prefix = format!("genesis/{world_id}/");
    loop {
        match rx.recv().await {
            Ok((topic, payload)) => {
                if !topic.starts_with(&prefix) {
                    continue;
                }
                if socket.send(Message::Binary(payload)).await.is_err() {
                    return; // client disconnected; nothing else to clean up
                }
            }
            Err(broadcast::error::RecvError::Closed) => return,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
        }
    }
}

pub fn router(state: ObservationState) -> Router {
    Router::new()
        .route("/worlds/:world_id/status", get(get_world_status))
        .route(
            "/worlds/:world_id/clock/history",
            get(get_world_clock_history),
        )
        .route("/worlds/:world_id/ws", get(ws_handler))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_world_id_accepts_a_valid_numeric_id() {
        assert_eq!(parse_world_id("42").unwrap(), 42);
    }

    #[test]
    fn parse_world_id_rejects_non_numeric_input() {
        assert!(parse_world_id("not-a-number").is_err());
    }

    #[test]
    fn parse_world_id_rejects_negative_input() {
        assert!(parse_world_id("-1").is_err());
    }

    #[test]
    fn history_limit_defaults_when_absent() {
        let params = HistoryParams { limit: None };
        let limit = params
            .limit
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT);
        assert_eq!(limit, DEFAULT_HISTORY_LIMIT);
    }

    #[test]
    fn history_limit_is_clamped_to_the_maximum() {
        let params = HistoryParams {
            limit: Some(999_999),
        };
        let limit = params
            .limit
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT);
        assert_eq!(limit, MAX_HISTORY_LIMIT);
    }

    #[test]
    fn history_limit_is_clamped_to_a_minimum_of_one() {
        let params = HistoryParams { limit: Some(0) };
        let limit = params
            .limit
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT);
        assert_eq!(limit, 1);
    }
}
