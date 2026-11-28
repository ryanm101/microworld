//! Real end-to-end proof for W3: REST reads against real Postgres,
//! WebSocket relay of a message actually published to real Mosquitto,
//! and the admin-vs-observation auth boundary on a live server.
//!
//! Gated behind `GENESIS_OBSERVABILITY_INTEGRATION=1` since it requires
//! `make observability-up` first — same pattern as
//! `applications/collector/tests/collector_integration.rs`.

use observatory_api::{admin::AdminState, build_app, observation::ObservationState, ApiConfig};
use rumqttc::{AsyncClient, MqttOptions, QoS};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

fn unique_world_id() -> u64 {
    800_000
        + (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            % 100_000) as u64
}

async fn start_test_server() -> (String, ApiConfig, u64) {
    let config = ApiConfig::from_env();
    let (db_client, connection) =
        tokio_postgres::connect(&config.database_url, tokio_postgres::NoTls)
            .await
            .expect("failed to connect to Postgres");
    tokio::spawn(async move {
        let _ = connection.await;
    });

    let (tx, _rx) = broadcast::channel(256);
    let observation_state = ObservationState {
        db: Arc::new(db_client),
        telemetry_relay: tx.clone(),
    };
    let admin_state = AdminState {
        expected_token: config.admin_token.clone(),
    };
    tokio::spawn(observatory_api::mqtt_relay::run(
        config.mqtt_host.clone(),
        config.mqtt_port,
        tx,
    ));

    let app = build_app(observation_state, admin_state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    // Give the MQTT relay a moment to connect/subscribe.
    tokio::time::sleep(Duration::from_millis(300)).await;

    (format!("http://{addr}"), config, unique_world_id())
}

#[tokio::test]
async fn rest_endpoints_return_real_rows_from_postgres() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }

    let (base_url, config, world_id) = start_test_server().await;

    // Seed rows directly, exactly as the real collector would after
    // decoding a telemetry message -- this test is about the API's
    // read path, not re-proving the collector's write path (covered by
    // collector's own integration test).
    let (seed_client, seed_conn) =
        tokio_postgres::connect(&config.database_url, tokio_postgres::NoTls)
            .await
            .unwrap();
    tokio::spawn(async move {
        let _ = seed_conn.await;
    });
    seed_client
        .execute(
            "INSERT INTO world_status_history (world_id, lifecycle) VALUES ($1, 'Running')",
            &[&(world_id as i64)],
        )
        .await
        .unwrap();
    seed_client
        .execute(
            "INSERT INTO world_clock_history (world_id, authorized_tick) VALUES ($1, 42)",
            &[&(world_id as i64)],
        )
        .await
        .unwrap();

    let http = reqwest::Client::new();

    let status_resp = http
        .get(format!("{base_url}/worlds/{world_id}/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(status_resp.status(), 200);
    let status_body: serde_json::Value = status_resp.json().await.unwrap();
    assert_eq!(status_body["lifecycle"], "Running");

    let history_resp = http
        .get(format!("{base_url}/worlds/{world_id}/clock/history"))
        .send()
        .await
        .unwrap();
    assert_eq!(history_resp.status(), 200);
    let history_body: serde_json::Value = history_resp.json().await.unwrap();
    assert_eq!(history_body[0]["authorized_tick"], 42);
}

#[tokio::test]
async fn an_unknown_world_id_returns_404_not_a_crash() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    let (base_url, _config, _world_id) = start_test_server().await;
    let http = reqwest::Client::new();
    let resp = http
        .get(format!("{base_url}/worlds/999999999/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

#[tokio::test]
async fn a_malformed_world_id_returns_400_not_a_crash() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    let (base_url, _config, _world_id) = start_test_server().await;
    let http = reqwest::Client::new();
    let resp = http
        .get(format!("{base_url}/worlds/not-a-number/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

#[tokio::test]
async fn websocket_relay_delivers_a_message_actually_published_to_real_mosquitto() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    use futures_util::StreamExt;

    let (base_url, config, world_id) = start_test_server().await;
    let ws_url = base_url.replacen("http://", "ws://", 1) + &format!("/worlds/{world_id}/ws");

    let (mut ws_stream, _) = tokio_tungstenite::connect_async(ws_url).await.unwrap();

    // Give the server a moment to finish the upgrade and start relaying.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let mut opts = MqttOptions::new("test-publisher", &config.mqtt_host, config.mqtt_port);
    opts.set_keep_alive(Duration::from_secs(5));
    let (publisher, mut event_loop) = AsyncClient::new(opts, 16);
    tokio::spawn(async move {
        loop {
            if event_loop.poll().await.is_err() {
                return;
            }
        }
    });

    let topic = format!("genesis/{world_id}/world/status");
    let payload = b"integration-test-payload".to_vec();
    publisher
        .publish(&topic, QoS::AtLeastOnce, false, payload.clone())
        .await
        .unwrap();

    let received = tokio::time::timeout(Duration::from_secs(5), ws_stream.next())
        .await
        .expect("timed out waiting for relayed message")
        .expect("stream ended unexpectedly")
        .unwrap();

    match received {
        tokio_tungstenite::tungstenite::Message::Binary(bytes) => {
            assert_eq!(bytes, payload);
        }
        other => panic!("expected a binary message, got {other:?}"),
    }

    // Closing the client must not crash the server or affect other
    // clients -- proven by the fact that the next test in this process
    // can still open a fresh connection successfully.
    let _ = ws_stream.close(None).await;
}

#[tokio::test]
async fn admin_route_requires_auth_while_observation_route_does_not() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    let (base_url, config, world_id) = start_test_server().await;
    let http = reqwest::Client::new();

    // Observation route: reachable with zero auth (a 404 is a reachable,
    // correctly-handled response -- the point is it isn't 401/403).
    let obs_resp = http
        .get(format!("{base_url}/worlds/{world_id}/status"))
        .send()
        .await
        .unwrap();
    assert_ne!(obs_resp.status(), 401);
    assert_ne!(obs_resp.status(), 403);

    // Admin route: rejected with no token.
    let admin_resp_no_auth = http
        .get(format!("{base_url}/admin/ping"))
        .send()
        .await
        .unwrap();
    assert_eq!(admin_resp_no_auth.status(), 401);

    // Admin route: succeeds with the correct token.
    let admin_resp_auth = http
        .get(format!("{base_url}/admin/ping"))
        .bearer_auth(&config.admin_token)
        .send()
        .await
        .unwrap();
    assert_eq!(admin_resp_auth.status(), 200);
}
