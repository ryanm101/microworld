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
    response::Response,
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::error::{parse_u64, ApiError};

#[derive(Debug, Clone)]
pub struct ObservationState {
    pub db: Arc<tokio_postgres::Client>,
    /// Fed by the MQTT listener task with `(topic, payload)` pairs.
    pub telemetry_relay: broadcast::Sender<(String, Vec<u8>)>,
}

fn parse_world_id(raw: &str) -> Result<u64, ApiError> {
    parse_u64(raw, "world_id")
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
        .ok_or(ApiError::NotFound { resource: "world" })?;
    Ok(Json(WorldStatusResponse {
        world_id,
        lifecycle: row.get(0),
    }))
}

#[derive(Debug, Deserialize)]
struct HistoryParams {
    limit: Option<i64>,
    /// Keyset-pagination cursor: when present, only rows strictly
    /// older (lower `id`) than this are returned. `id` (not
    /// `authorized_tick` or `received_at`) is used as the cursor
    /// because it's the one column guaranteed unique and strictly
    /// insertion-ordered — a timestamp could theoretically collide,
    /// and `authorized_tick` is simulation data, not an ingestion
    /// sequence. Fetch the next page with
    /// `?before_id=<next_cursor from the previous response>`.
    before_id: Option<i64>,
}

const DEFAULT_HISTORY_LIMIT: i64 = 100;
const MAX_HISTORY_LIMIT: i64 = 1000;

#[derive(Debug, Serialize)]
pub struct ClockHistoryEntry {
    pub id: i64,
    pub authorized_tick: i64,
}

#[derive(Debug, Serialize)]
pub struct ClockHistoryResponse {
    pub data: Vec<ClockHistoryEntry>,
    /// Pass as `before_id` to fetch the next (older) page. `None` once
    /// the oldest recorded tick has been reached.
    pub next_cursor: Option<i64>,
}

async fn get_world_clock_history(
    Path(world_id_raw): Path<String>,
    Query(params): Query<HistoryParams>,
    State(state): State<ObservationState>,
) -> Result<Json<ClockHistoryResponse>, ApiError> {
    let world_id = parse_world_id(&world_id_raw)?;
    let limit = params
        .limit
        .unwrap_or(DEFAULT_HISTORY_LIMIT)
        .clamp(1, MAX_HISTORY_LIMIT);
    let rows = match params.before_id {
        Some(before_id) => {
            state
                .db
                .query(
                    "SELECT id, authorized_tick FROM world_clock_history \
                     WHERE world_id = $1 AND id < $2 ORDER BY id DESC LIMIT $3",
                    &[&(world_id as i64), &before_id, &limit],
                )
                .await?
        }
        None => {
            state
                .db
                .query(
                    "SELECT id, authorized_tick FROM world_clock_history \
                     WHERE world_id = $1 ORDER BY id DESC LIMIT $2",
                    &[&(world_id as i64), &limit],
                )
                .await?
        }
    };
    let data: Vec<ClockHistoryEntry> = rows
        .into_iter()
        .map(|r| ClockHistoryEntry {
            id: r.get(0),
            authorized_tick: r.get(1),
        })
        .collect();
    // Returning exactly `limit` rows doesn't prove more exist, but it's
    // the standard keyset-pagination heuristic: the client re-requests
    // with this cursor and gets an empty `data` (next_cursor: None)
    // once truly exhausted, which is cheap and always correct, just
    // potentially one extra round trip at the very end.
    let next_cursor = if data.len() as i64 == limit {
        data.last().map(|e| e.id)
    } else {
        None
    };
    Ok(Json(ClockHistoryResponse { data, next_cursor }))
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
        let params = HistoryParams {
            limit: None,
            before_id: None,
        };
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
            before_id: None,
        };
        let limit = params
            .limit
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT);
        assert_eq!(limit, MAX_HISTORY_LIMIT);
    }

    #[test]
    fn history_limit_is_clamped_to_a_minimum_of_one() {
        let params = HistoryParams {
            limit: Some(0),
            before_id: None,
        };
        let limit = params
            .limit
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT);
        assert_eq!(limit, 1);
    }

    #[test]
    fn next_cursor_is_the_oldest_returned_id_when_a_full_page_comes_back() {
        let data = [
            ClockHistoryEntry {
                id: 10,
                authorized_tick: 100,
            },
            ClockHistoryEntry {
                id: 9,
                authorized_tick: 99,
            },
        ];
        let limit = 2i64;
        let next_cursor = if data.len() as i64 == limit {
            data.last().map(|e| e.id)
        } else {
            None
        };
        assert_eq!(next_cursor, Some(9));
    }

    #[test]
    fn next_cursor_is_none_when_fewer_rows_than_the_limit_come_back() {
        let data = [ClockHistoryEntry {
            id: 10,
            authorized_tick: 100,
        }];
        let limit = 2i64;
        let next_cursor = if data.len() as i64 == limit {
            data.last().map(|e| e.id)
        } else {
            None
        };
        assert_eq!(next_cursor, None);
    }
}
