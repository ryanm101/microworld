//! Observatory API (SPEC-web-observatory.md, phase W3): read-only REST +
//! WebSocket relay over the observatory's Postgres archive and MQTT
//! broker, plus a separately-authenticated admin router shell.
//!
//! Structural read/write separation: `observation` and `admin` are
//! separate modules, separate state types, separate axum middleware
//! stacks, merged into one `Router` only in `main.rs`/`build_app`. A
//! request to an observation route never passes through the admin
//! router's auth middleware (and couldn't act as an admin command even
//! if it did, since `observation::ObservationState` has no field that
//! can mutate anything). This is checked directly in `tests/`, not just
//! asserted here.

pub mod admin;
pub mod config;
pub mod mqtt_relay;
pub mod observation;
pub mod replay;

pub use config::ApiConfig;

use axum::Router;

/// Builds the full app router: observation routes, read-only
/// historical replay, and the separately-authenticated admin router
/// shell, all merged together.
pub fn build_app(
    observation_state: observation::ObservationState,
    admin_state: admin::AdminState,
    replay_state: replay::ReplayState,
) -> Router {
    observation::router(observation_state)
        .merge(replay::router(replay_state))
        .merge(admin::router(admin_state))
}
