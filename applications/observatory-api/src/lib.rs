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
pub mod chronicle;
pub mod config;
pub mod error;
pub mod mqtt_relay;
pub mod observation;
pub mod replay;

pub use config::ApiConfig;

use axum::Router;
use tower_http::cors::{Any, CorsLayer};

/// Builds the full app router: observation routes, read-only
/// historical replay, read-only chronicle (events/era/digest, Task
/// D6.2), and the separately-authenticated admin router shell, all
/// merged together. `chronicle::router` takes the same
/// `replay::ReplayState` the replay router does — see `chronicle.rs`'s
/// module doc for why that module deliberately does not define its own,
/// field-for-field-identical state type.
///
/// A permissive CORS layer (any origin, GET only) is applied across all
/// routes so a browser-based frontend (W4) served from a different
/// origin/port can read responses. This is purely about whether a
/// browser's JS is *allowed to read* a response — it grants no
/// additional capability and does not weaken the admin router's auth
/// boundary, which a non-browser client ignores CORS for anyway.
/// Dev-appropriate default; tighten `allow_origin` for a real
/// deployment if that ever matters.
pub fn build_app(
    observation_state: observation::ObservationState,
    admin_state: admin::AdminState,
    replay_state: replay::ReplayState,
) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([axum::http::Method::GET])
        .allow_headers(Any);

    observation::router(observation_state)
        .merge(replay::router(replay_state.clone()))
        .merge(chronicle::router(replay_state))
        .merge(admin::router(admin_state))
        .layer(cors)
}
