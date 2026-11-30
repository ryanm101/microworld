//! Collector binary: connects to the real MQTT broker and Postgres
//! (see `deployments/observability/compose.yaml`), subscribes to every
//! world's telemetry topics, and archives what arrives. Parsing/decoding
//! logic lives in `lib.rs` and is unit-tested there; this file is wiring.

use collector::{decode_world_clock, decode_world_status, Archive, CollectorConfig, TopicKind};
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use std::time::Duration;

#[tokio::main]
async fn main() {
    let config = CollectorConfig::from_env();
    println!(
        "collector: connecting to mqtt://{}:{} and {}",
        config.mqtt_host, config.mqtt_port, config.database_url
    );

    let archive = std::sync::Arc::new(
        Archive::connect(&config.database_url)
            .await
            .expect("failed to connect to Postgres"),
    );

    // Both history tables otherwise grow forever — see
    // `Archive::enforce_retention`'s doc comment. Runs as its own task
    // rather than inline in the message loop so a slow retention sweep
    // (a full table scan + delete) never delays processing incoming
    // telemetry.
    {
        let archive = archive.clone();
        let keep_rows = config.retention_keep_rows;
        let interval = config.retention_interval;
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                if let Err(e) = archive.enforce_retention(keep_rows).await {
                    eprintln!("collector: retention sweep failed: {e}");
                }
            }
        });
    }

    let mut opts = MqttOptions::new(
        telemetry::unique_client_id("genesis-collector"),
        &config.mqtt_host,
        config.mqtt_port,
    );
    opts.set_keep_alive(Duration::from_secs(5));
    let (client, mut event_loop) = AsyncClient::new(opts, 16);
    client
        .subscribe("genesis/+/world/status", QoS::AtLeastOnce)
        .await
        .expect("failed to subscribe to world/status");
    client
        .subscribe("genesis/+/world/clock", QoS::AtLeastOnce)
        .await
        .expect("failed to subscribe to world/clock");

    loop {
        match event_loop.poll().await {
            Ok(Event::Incoming(Packet::Publish(publish))) => {
                handle_publish(&archive, &publish.topic, &publish.payload).await;
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("collector: mqtt connection error: {e}");
            }
        }
    }
}

/// Decodes and archives one incoming message. A malformed message or a
/// topic that doesn't match a known telemetry pattern is logged and
/// dropped, never allowed to crash the collector or corrupt the archive —
/// per this project's stance that telemetry loss is tolerable, telemetry
/// *corruption* is not.
async fn handle_publish(archive: &Archive, topic: &str, payload: &[u8]) {
    let (kind, _world_id) = match collector::parse_topic(topic) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("collector: dropping message on unrecognised topic: {e}");
            return;
        }
    };

    let result = match kind {
        TopicKind::WorldStatus => match decode_world_status(topic, payload) {
            Ok(status) => archive
                .insert_world_status(&status)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => {
                eprintln!("collector: dropping malformed world/status payload: {e}");
                return;
            }
        },
        TopicKind::WorldClock => match decode_world_clock(topic, payload) {
            Ok(clock) => archive
                .insert_world_clock(&clock)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => {
                eprintln!("collector: dropping malformed world/clock payload: {e}");
                return;
            }
        },
    };

    if let Err(e) = result {
        eprintln!("collector: failed to archive message on '{topic}': {e}");
    }
}
