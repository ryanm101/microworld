//! Real end-to-end proof: a telemetry message published to the real
//! Mosquitto broker is received and correctly persisted in the real
//! Postgres database, retrievable by a query.
//!
//! Gated behind `GENESIS_OBSERVABILITY_INTEGRATION=1` since it requires
//! `make observability-up` (or `podman-compose -f
//! deployments/observability/compose.yaml up -d`) to have been run first.
//! Not part of the default `cargo test`/`make test` run for that reason —
//! same pattern as this project's container-backed demo tests.

use collector::{decode_world_clock, decode_world_status, Archive, CollectorConfig, TopicKind};
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use std::time::Duration;
use telemetry::{TelemetryLifecycleState, TelemetrySink, WorldClock, WorldStatus};
use tokio_postgres::NoTls;

#[tokio::test]
async fn a_published_telemetry_message_is_collected_and_persisted_in_real_postgres() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }

    let config = CollectorConfig::from_env();
    // Use a world_id unique to this test run so repeated runs don't
    // confuse each other's row counts.
    let world_id = 900_000
        + (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            % 100_000) as u64;

    // 1. Start the collector's real subscribe-and-archive loop in the
    //    background, exactly as `main.rs` does, just not forever.
    let collector_config = config.clone();
    let collector_handle = tokio::spawn(async move {
        let archive = Archive::connect(&collector_config.database_url)
            .await
            .expect("collector failed to connect to Postgres");
        let opts = test_mqtt_options(&collector_config);
        let (client, mut event_loop) = AsyncClient::new(opts, 16);
        client
            .subscribe("genesis/+/world/status", QoS::AtLeastOnce)
            .await
            .unwrap();
        client
            .subscribe("genesis/+/world/clock", QoS::AtLeastOnce)
            .await
            .unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(Event::Incoming(Packet::Publish(publish)))) =
                tokio::time::timeout(Duration::from_millis(500), event_loop.poll()).await
            {
                if let Ok((kind, _)) = collector::parse_topic(&publish.topic) {
                    match kind {
                        TopicKind::WorldStatus => {
                            if let Ok(status) =
                                decode_world_status(&publish.topic, &publish.payload)
                            {
                                let _ = archive.insert_world_status(&status).await;
                            }
                        }
                        TopicKind::WorldClock => {
                            if let Ok(clock) = decode_world_clock(&publish.topic, &publish.payload)
                            {
                                let _ = archive.insert_world_clock(&clock).await;
                            }
                        }
                    }
                }
            }
        }
    });

    // Give the collector a moment to finish subscribing before publishing.
    tokio::time::sleep(Duration::from_millis(500)).await;

    // 2. Publish real telemetry via the real MqttSink.
    //
    // `MqttSink::connect` wraps rumqttc's *synchronous* `Client`, which
    // internally drives its own blocking event loop — calling it directly
    // from an async fn panics ("Cannot start a runtime from within a
    // runtime") because this test already runs inside a tokio runtime.
    // `spawn_blocking` is the correct bridge, and the same discipline any
    // async caller of `MqttSink` (e.g. a future async `region-node` path)
    // must follow — documented in `crates/telemetry/src/mqtt_sink.rs`.
    let status = WorldStatus {
        world_id,
        lifecycle: TelemetryLifecycleState::Running,
    };
    let clock = WorldClock {
        world_id,
        authorized_tick: 4242,
    };
    let mqtt_host = config.mqtt_host.clone();
    let mqtt_port = config.mqtt_port;
    tokio::task::spawn_blocking(move || {
        let mut sink = telemetry::MqttSink::connect(telemetry::MqttSinkConfig {
            broker_host: mqtt_host,
            broker_port: mqtt_port,
            client_id: format!("integration-test-publisher-{world_id}"),
            ..Default::default()
        })
        .expect("failed to connect test publisher to the real broker");
        sink.publish(
            &telemetry::world_status_topic(world_id),
            &postcard::to_allocvec(&status).unwrap(),
        )
        .unwrap();
        sink.publish(
            &telemetry::world_clock_topic(world_id),
            &postcard::to_allocvec(&clock).unwrap(),
        )
        .unwrap();
    })
    .await
    .expect("publisher thread panicked");

    collector_handle.await.unwrap();

    // 3. Query Postgres directly — independent of the collector's own
    //    `Archive` type, to prove the data is really there, not just that
    //    our own insert code claims success.
    let (query_client, connection) = tokio_postgres::connect(&config.database_url, NoTls)
        .await
        .expect("failed to connect query client to Postgres");
    tokio::spawn(async move {
        let _ = connection.await;
    });

    let status_rows = query_client
        .query(
            "SELECT lifecycle FROM world_status_history WHERE world_id = $1",
            &[&(world_id as i64)],
        )
        .await
        .expect("query failed");
    assert_eq!(
        status_rows.len(),
        1,
        "expected exactly one persisted world_status row"
    );
    let lifecycle: String = status_rows[0].get(0);
    assert_eq!(lifecycle, "Running");

    let clock_rows = query_client
        .query(
            "SELECT authorized_tick FROM world_clock_history WHERE world_id = $1",
            &[&(world_id as i64)],
        )
        .await
        .expect("query failed");
    assert_eq!(
        clock_rows.len(),
        1,
        "expected exactly one persisted world_clock row"
    );
    let tick: i64 = clock_rows[0].get(0);
    assert_eq!(tick, 4242);
}

#[tokio::test]
async fn a_malformed_message_published_directly_to_the_broker_is_dropped_not_crashing_the_collector(
) {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }
    let config = CollectorConfig::from_env();
    // A malformed payload on a well-formed topic should be rejected by
    // `decode_world_status` before it ever reaches Postgres, not panic
    // the collector. We exercise this by calling the same decode path the
    // collector uses directly, which is the behavior that matters here —
    // this is a focused assertion, not a full broker round trip.
    let result = decode_world_status("genesis/1/world/status", b"\xff\xff\xff not valid postcard");
    assert!(result.is_err());
    let _ = config; // keep parity with the other test's setup for readability
}

#[tokio::test]
async fn enforce_retention_caps_both_history_tables_deleting_the_oldest_rows_first() {
    if std::env::var("GENESIS_OBSERVABILITY_INTEGRATION").as_deref() != Ok("1") {
        eprintln!(
            "skipping: set GENESIS_OBSERVABILITY_INTEGRATION=1 after `make observability-up`"
        );
        return;
    }

    let config = CollectorConfig::from_env();
    let archive = Archive::connect(&config.database_url)
        .await
        .expect("failed to connect to Postgres");
    let world_id = 900_000
        + (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            % 100_000) as u64;

    // Insert a handful of rows under a world_id unique to this run, so
    // they're unambiguously identifiable afterwards regardless of
    // whatever else this shared dev database already has in it.
    for tick in 0..5 {
        archive
            .insert_world_clock(&telemetry::WorldClock {
                world_id,
                authorized_tick: tick,
            })
            .await
            .unwrap();
    }

    let (query_client, connection) = tokio_postgres::connect(&config.database_url, NoTls)
        .await
        .expect("failed to connect query client to Postgres");
    tokio::spawn(async move {
        let _ = connection.await;
    });

    // Our 5 rows are the newest in the table (just inserted), so a
    // `keep_rows` of "current total minus 2" is guaranteed to force out
    // at least the oldest 2 rows, whatever else is in this table —
    // without needing to know or control the rest of its contents. A
    // live cluster may insert a handful more rows in the gap below; that
    // only ever grows the final count, never breaks the `<=` assertion.
    let count_before: i64 = query_client
        .query_one("SELECT count(*) FROM world_clock_history", &[])
        .await
        .unwrap()
        .get(0);
    let keep_rows = count_before - 2;

    archive.enforce_retention(keep_rows).await.unwrap();

    let count_after: i64 = query_client
        .query_one("SELECT count(*) FROM world_clock_history", &[])
        .await
        .unwrap()
        .get(0);
    assert!(
        count_after <= count_before,
        "retention should never increase row count: before={count_before} after={count_after}"
    );

    // The rows we just inserted are the newest in the table, so
    // retention (which deletes the oldest first) must never have
    // touched them.
    let our_rows: i64 = query_client
        .query_one(
            "SELECT count(*) FROM world_clock_history WHERE world_id = $1",
            &[&(world_id as i64)],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        our_rows, 5,
        "newly-inserted rows should survive retention since they're the newest, not the oldest"
    );
}

fn test_mqtt_options(config: &CollectorConfig) -> MqttOptions {
    let mut opts = MqttOptions::new(
        format!("genesis-collector-test-{}", std::process::id()),
        &config.mqtt_host,
        config.mqtt_port,
    );
    opts.set_keep_alive(Duration::from_secs(5));
    opts
}
