//! Observatory API binary: wires the read-only observation router
//! (REST + WebSocket relay) and the separately-authenticated admin
//! router shell together, connects to the real Postgres archive and
//! MQTT broker (see `deployments/observability/compose.yaml`), and
//! serves. Routing/auth logic lives in `lib.rs` and is unit-tested
//! there; this file is wiring.

use observatory_api::{
    admin::AdminState, build_app, observation::ObservationState, replay::ReplayState, ApiConfig,
};
use std::sync::Arc;
use tokio::sync::broadcast;

#[tokio::main]
async fn main() {
    let config = ApiConfig::from_env();
    println!(
        "observatory-api: connecting to {} and mqtt://{}:{}, binding {}",
        config.database_url, config.mqtt_host, config.mqtt_port, config.bind_addr
    );

    let (db_client, connection) =
        tokio_postgres::connect(&config.database_url, tokio_postgres::NoTls)
            .await
            .expect("failed to connect to Postgres");
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("observatory-api: postgres connection error: {e}");
        }
    });

    let (tx, _rx) = broadcast::channel(256);

    let observation_state = ObservationState {
        db: Arc::new(db_client),
        telemetry_relay: tx.clone(),
    };
    let admin_state = AdminState {
        expected_token: config.admin_token.clone(),
    };
    let replay_state = ReplayState {
        checkpoint_dir: std::path::PathBuf::from(&config.checkpoint_dir),
        topology: config.topology.clone(),
    };

    tokio::spawn(observatory_api::mqtt_relay::run(
        config.mqtt_host.clone(),
        config.mqtt_port,
        tx,
    ));

    let app = build_app(observation_state, admin_state, replay_state);
    let listener = tokio::net::TcpListener::bind(&config.bind_addr)
        .await
        .expect("failed to bind");
    axum::serve(listener, app).await.expect("server error");
}
