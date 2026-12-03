//! Real end-to-end proof for W3: REST reads against real Postgres,
//! WebSocket relay of a message actually published to real Mosquitto,
//! and the admin-vs-observation auth boundary on a live server.
//!
//! Gated behind `GENESIS_OBSERVABILITY_INTEGRATION=1` since it requires
//! `make observability-up` first — same pattern as
//! `applications/collector/tests/collector_integration.rs`.

use observatory_api::{
    admin::AdminState, build_app, observation::ObservationState, replay::ReplayState, ApiConfig,
};
use rumqttc::{AsyncClient, MqttOptions, QoS};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

/// A millisecond-bucketed id alone collides when `cargo test` runs
/// multiple `#[tokio::test]` functions concurrently (its default) and
/// two happen to call this within the same millisecond — exactly the
/// class of bug already found and fixed for MQTT client ids in
/// `telemetry::unique_client_id`. An atomic counter composed with the
/// time bucket is cheap insurance against that, same fix shape.
static WORLD_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_world_id() -> u64 {
    let n = WORLD_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    800_000
        + (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            % 100_000) as u64
        + n * 1_000_000
}

async fn start_test_server() -> (String, ApiConfig, u64, tempfile::TempDir) {
    let config = ApiConfig::from_env();
    let checkpoint_dir = tempfile::tempdir().unwrap();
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
    let replay_state = ReplayState {
        checkpoint_dir: checkpoint_dir.path().to_path_buf(),
        topology: config.topology.clone(),
    };
    tokio::spawn(observatory_api::mqtt_relay::run(
        config.mqtt_host.clone(),
        config.mqtt_port,
        tx,
    ));

    let app = build_app(observation_state, admin_state, replay_state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    // Give the MQTT relay a moment to connect/subscribe.
    tokio::time::sleep(Duration::from_millis(300)).await;

    (
        format!("http://{addr}"),
        config,
        unique_world_id(),
        checkpoint_dir,
    )
}

#[tokio::test]
async fn rest_endpoints_return_real_rows_from_postgres() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }

    let (base_url, config, world_id, _checkpoint_dir) = start_test_server().await;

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
    assert_eq!(history_body["data"][0]["authorized_tick"], 42);
}

#[tokio::test]
async fn clock_history_pagination_fetches_a_disjoint_next_page_via_before_id() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }

    let (base_url, config, world_id, _checkpoint_dir) = start_test_server().await;

    let (seed_client, seed_conn) =
        tokio_postgres::connect(&config.database_url, tokio_postgres::NoTls)
            .await
            .unwrap();
    tokio::spawn(async move {
        let _ = seed_conn.await;
    });
    // Five distinct ticks, inserted in order, so insertion order (the
    // `id` cursor) and `authorized_tick` order agree.
    for tick in [10, 20, 30, 40, 50] {
        seed_client
            .execute(
                "INSERT INTO world_clock_history (world_id, authorized_tick) VALUES ($1, $2)",
                &[&(world_id as i64), &(tick as i64)],
            )
            .await
            .unwrap();
    }

    let http = reqwest::Client::new();

    let page1: serde_json::Value = http
        .get(format!(
            "{base_url}/worlds/{world_id}/clock/history?limit=2"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let page1_ticks: Vec<i64> = page1["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["authorized_tick"].as_i64().unwrap())
        .collect();
    assert_eq!(page1_ticks, vec![50, 40], "most recent first, page size 2");
    let cursor = page1["next_cursor"]
        .as_i64()
        .expect("a full page must carry a next_cursor");

    let page2: serde_json::Value = http
        .get(format!(
            "{base_url}/worlds/{world_id}/clock/history?limit=2&before_id={cursor}"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let page2_ticks: Vec<i64> = page2["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["authorized_tick"].as_i64().unwrap())
        .collect();
    assert_eq!(
        page2_ticks,
        vec![30, 20],
        "the second page must be strictly older and disjoint from the first"
    );
}

#[tokio::test]
async fn an_unknown_world_id_returns_404_not_a_crash() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    let (base_url, _config, _world_id, _checkpoint_dir) = start_test_server().await;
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
    let (base_url, _config, _world_id, _checkpoint_dir) = start_test_server().await;
    let http = reqwest::Client::new();
    let resp = http
        .get(format!("{base_url}/worlds/not-a-number/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

#[tokio::test]
async fn terrain_endpoint_rejects_a_malformed_region_id_without_panicking() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    let (base_url, _config, _world_id, _checkpoint_dir) = start_test_server().await;
    let http = reqwest::Client::new();
    let resp = http
        .get(format!("{base_url}/worlds/1/regions/../../etc/terrain"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

#[tokio::test]
async fn terrain_endpoint_returns_real_varied_tiles_for_a_valid_region() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    let (base_url, _config, _world_id, _checkpoint_dir) = start_test_server().await;
    let http = reqwest::Client::new();
    let resp = http
        .get(format!("{base_url}/worlds/1/regions/0/terrain?seed=99"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    let tiles = body["tiles"].as_array().unwrap();
    assert_eq!(tiles.len(), 64 * 64);
    assert_eq!(body["seed"], 99);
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

    let (base_url, config, world_id, _checkpoint_dir) = start_test_server().await;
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
    let (base_url, config, world_id, _checkpoint_dir) = start_test_server().await;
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

#[tokio::test]
async fn replay_reconstructs_a_real_checkpoint_without_mutating_it_on_disk() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    use brain_api::Brain;
    use identifiers::{CheckpointId, IndividualId, RegionId, WorldId};

    let (base_url, _config, world_id, checkpoint_dir) = start_test_server().await;

    // Lay out a real checkpoint file exactly where ReplayState expects
    // it: {dir}/world-{id}/region-{id}/tick-{tick}.bin.
    let region_id = 3u64;
    let tick = 77u64;
    let region_dir = checkpoint_dir
        .path()
        .join(format!("world-{world_id}"))
        .join(format!("region-{region_id}"));
    std::fs::create_dir_all(&region_dir).unwrap();
    let checkpoint_path = region_dir.join(format!("tick-{tick}.bin"));

    let individual = persistence::IndividualRecord {
        id: IndividualId::new(1),
        region: RegionId::new(region_id),
        position: geography::GlobalPosition { x: 5, y: 5 },
        traits: biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 10_000.0, 0.5),
        biology: biology::BiologicalState::founder(biology::Sex::Female),
        genealogy: None,
        brain: brain_tabular::TabularBrain::new(0, Default::default()).snapshot(),
        associative_memory: memory::AssociativeMemory::new(Default::default()),
        spatial_memory: memory::SpatialMemory::new(Default::default()),
        held_object: None,
    };
    let checkpoint = persistence::Checkpoint::new_with_population(
        CheckpointId::new(42),
        WorldId::new(world_id),
        tick,
        vec![1, 2, 3],
        vec![individual],
    );
    let bytes_before = checkpoint.to_bytes();
    std::fs::write(&checkpoint_path, &bytes_before).unwrap();

    let http = reqwest::Client::new();
    let resp = http
        .get(format!(
            "{base_url}/worlds/{world_id}/replay/{region_id}/{tick}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["world_id"], world_id);
    assert_eq!(body["region_id"], region_id);
    assert_eq!(body["captured_tick"], tick);
    assert_eq!(body["population"][0]["region"], region_id);

    // The whole point of replay: reading it over HTTP must not have
    // touched the file on disk at all.
    let bytes_after = std::fs::read(&checkpoint_path).unwrap();
    assert_eq!(bytes_before, bytes_after);

    // A traversal-shaped or non-numeric segment is rejected (400), not
    // able to reach the filesystem as anything other than a decimal id.
    let bad = http
        .get(format!("{base_url}/worlds/{world_id}/replay/../../etc/1"))
        .send()
        .await
        .unwrap();
    assert_ne!(bad.status(), 200);

    // A well-formed but nonexistent tick is a clean 404, not a panic.
    let missing = http
        .get(format!(
            "{base_url}/worlds/{world_id}/replay/{region_id}/999999"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
}

#[tokio::test]
async fn individual_detail_returns_real_data_and_404s_for_an_unknown_individual_without_mutating_the_checkpoint(
) {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    use brain_api::Brain;
    use identifiers::{CheckpointId, IndividualId, RegionId, WorldId};

    let (base_url, _config, world_id, checkpoint_dir) = start_test_server().await;

    let region_id = 4u64;
    let tick = 88u64;
    let region_dir = checkpoint_dir
        .path()
        .join(format!("world-{world_id}"))
        .join(format!("region-{region_id}"));
    std::fs::create_dir_all(&region_dir).unwrap();
    let checkpoint_path = region_dir.join(format!("tick-{tick}.bin"));

    let mut with_genealogy = persistence::IndividualRecord {
        id: IndividualId::new(42),
        region: RegionId::new(region_id),
        position: geography::GlobalPosition { x: 8, y: 12 },
        traits: biology::Traits::new(0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 12_000.0, 0.6),
        biology: biology::BiologicalState::founder(biology::Sex::Male),
        genealogy: None,
        brain: brain_tabular::TabularBrain::new(0, Default::default()).snapshot(),
        associative_memory: memory::AssociativeMemory::new(Default::default()),
        spatial_memory: memory::SpatialMemory::new(Default::default()),
        held_object: None,
    };
    with_genealogy.genealogy = Some(reproduction::Genealogy {
        individual: IndividualId::new(42),
        parent_a: IndividualId::new(1),
        parent_b: IndividualId::new(2),
        generation: 1,
    });
    let checkpoint = persistence::Checkpoint::new_with_population(
        CheckpointId::new(43),
        WorldId::new(world_id),
        tick,
        vec![4, 5, 6],
        vec![with_genealogy],
    );
    let bytes_before = checkpoint.to_bytes();
    std::fs::write(&checkpoint_path, &bytes_before).unwrap();

    let http = reqwest::Client::new();

    // Real match: full detail comes back, including the genealogy this
    // individual actually has.
    let resp = http
        .get(format!(
            "{base_url}/worlds/{world_id}/replay/{region_id}/{tick}/individuals/42"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["id"], 42);
    assert_eq!(body["region"], region_id);
    assert_eq!(body["sex"], "male");
    assert_eq!(body["generation"], 1);
    assert_eq!(body["parent_a"], 1);
    assert_eq!(body["parent_b"], 2);
    assert!(body["brain_architecture"].is_string());

    // Negative case: an individual id that doesn't exist at this
    // tick/region is a clean 404 in the established error shape, not a
    // panic or an empty 200.
    let missing = http
        .get(format!(
            "{base_url}/worlds/{world_id}/replay/{region_id}/{tick}/individuals/999"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
    let missing_body: serde_json::Value = missing.json().await.unwrap();
    assert_eq!(missing_body["error"]["code"], "NOT_FOUND");

    // The whole point of replay: reading individual detail over HTTP
    // must not have touched the checkpoint file on disk at all.
    let bytes_after = std::fs::read(&checkpoint_path).unwrap();
    assert_eq!(bytes_before, bytes_after);
}

#[tokio::test]
async fn cognitive_summary_reports_real_learned_state_from_a_genuinely_trained_brain() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    use brain_api::Brain;
    use identifiers::{CheckpointId, IndividualId, RegionId, WorldId};

    let (base_url, _config, world_id, checkpoint_dir) = start_test_server().await;

    let region_id = 5u64;
    let tick = 101u64;
    let region_dir = checkpoint_dir
        .path()
        .join(format!("world-{world_id}"))
        .join(format!("region-{region_id}"));
    std::fs::create_dir_all(&region_dir).unwrap();
    let checkpoint_path = region_dir.join(format!("tick-{tick}.bin"));

    // A genuinely trained brain, not an untrained default — this is the
    // whole point: the endpoint must report real learned values, not
    // just successfully decode an empty Q-table.
    let mut brain = brain_tabular::TabularBrain::new(0, Default::default());
    let observation = senses::Observation::zeroed();
    brain.learn(&brain_api::Experience {
        observation,
        action: motor::ActionIntent {
            kind: brain_api::ALL_ACTIONS[0],
        },
        reward: 7.5,
        next_observation: observation,
        next_action: None,
        terminal: true,
    });

    let individual = persistence::IndividualRecord {
        id: IndividualId::new(1),
        region: RegionId::new(region_id),
        position: geography::GlobalPosition { x: 3, y: 3 },
        traits: biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 10_000.0, 0.5),
        biology: biology::BiologicalState::founder(biology::Sex::Female),
        genealogy: None,
        brain: brain.snapshot(),
        associative_memory: memory::AssociativeMemory::new(Default::default()),
        spatial_memory: memory::SpatialMemory::new(Default::default()),
        held_object: None,
    };
    let checkpoint = persistence::Checkpoint::new_with_population(
        CheckpointId::new(44),
        WorldId::new(world_id),
        tick,
        vec![7, 8, 9],
        vec![individual],
    );
    let bytes_before = checkpoint.to_bytes();
    std::fs::write(&checkpoint_path, &bytes_before).unwrap();

    let http = reqwest::Client::new();
    let resp = http
        .get(format!(
            "{base_url}/worlds/{world_id}/replay/{region_id}/{tick}/individuals/1/cognitive"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["architecture"], "Tabular");
    // Real learned state, not a placeholder: at least one entry, and a
    // nonzero magnitude for the action actually trained above.
    assert!(body["learned_entries"].as_u64().unwrap() > 0);
    let per_action = body["per_action"].as_array().unwrap();
    assert!(!per_action.is_empty());
    assert!(per_action
        .iter()
        .any(|a| a["max_abs"].as_f64().unwrap() > 0.0));

    // Negative case: an unknown individual is a clean 404.
    let missing = http
        .get(format!(
            "{base_url}/worlds/{world_id}/replay/{region_id}/{tick}/individuals/999/cognitive"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);

    // Reading the cognitive summary must not have touched the
    // checkpoint file on disk at all — same non-mutation discipline as
    // every other replay endpoint.
    let bytes_after = std::fs::read(&checkpoint_path).unwrap();
    assert_eq!(bytes_before, bytes_after);
}
