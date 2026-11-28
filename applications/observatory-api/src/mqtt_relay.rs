//! Background task: subscribes to the real MQTT broker and forwards
//! every message to the `broadcast` channel that `observation::ws_handler`
//! relays to WebSocket clients. This task only reads from MQTT — it
//! never publishes, so it cannot be used to inject fake telemetry or
//! issue commands.

use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use std::time::Duration;
use tokio::sync::broadcast;

pub async fn run(mqtt_host: String, mqtt_port: u16, sender: broadcast::Sender<(String, Vec<u8>)>) {
    // Unique per call, not a static literal: see `telemetry::unique_client_id`'s
    // doc comment for why a hardcoded id here caused a real reconnect storm
    // whenever more than one connection to the broker existed at once (e.g.
    // this integration test suite's several `#[tokio::test]` functions each
    // starting their own relay).
    let mut opts = MqttOptions::new(
        telemetry::unique_client_id("genesis-observatory-api"),
        mqtt_host,
        mqtt_port,
    );
    opts.set_keep_alive(Duration::from_secs(5));
    let (client, mut event_loop) = AsyncClient::new(opts, 16);
    if let Err(e) = client
        .subscribe("genesis/+/world/+", QoS::AtLeastOnce)
        .await
    {
        eprintln!("observatory-api: failed to subscribe to telemetry topics: {e}");
        return;
    }

    loop {
        match event_loop.poll().await {
            Ok(Event::Incoming(Packet::Publish(publish))) => {
                // No receivers connected yet is not an error -- just drop.
                let _ = sender.send((publish.topic, publish.payload.to_vec()));
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("observatory-api: mqtt connection error: {e}");
            }
        }
    }
}
