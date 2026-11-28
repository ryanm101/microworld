//! Real MQTT-backed `TelemetrySink`, now that Mosquitto is available via
//! this project's Podman container deployment (see
//! `deployments/observability/compose.yaml`). Uses `rumqttc`'s synchronous
//! client to match `TelemetrySink::publish`'s synchronous signature.
//!
//! **Calling convention:** `MqttSink::connect` drives rumqttc's sync
//! `Client`, which internally spins up its own blocking event loop. Calling
//! it directly from inside an async fn running on a tokio runtime panics —
//! "Cannot start a runtime from within a runtime" — confirmed by this
//! crate's own integration test needing `tokio::task::spawn_blocking` to
//! call it from `applications/collector/tests/collector_integration.rs`.
//! Any async caller (a future async `region-node` telemetry path, for
//! instance) must construct and use `MqttSink` inside `spawn_blocking`,
//! not call it directly.

use crate::sink::{SinkConfig, TelemetryError, TelemetrySink};
use rumqttc::{Client, MqttOptions, QoS};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct MqttSinkConfig {
    pub broker_host: String,
    pub broker_port: u16,
    pub client_id: String,
    pub sink: SinkConfig,
}

impl Default for MqttSinkConfig {
    fn default() -> Self {
        Self {
            broker_host: "localhost".to_string(),
            broker_port: 1883,
            client_id: "genesis-telemetry".to_string(),
            sink: SinkConfig::default(),
        }
    }
}

/// A `TelemetrySink` that actually publishes to a real MQTT broker.
///
/// Connection failures surface as [`TelemetryError::PublishFailed`] rather
/// than panicking — per this project's stance that telemetry is
/// loss-tolerant: a caller should be able to swallow the error (as
/// `region-node::emit_telemetry` already does for `InMemorySink`) without
/// that ever being allowed to stall the real simulation tick barrier.
pub struct MqttSink {
    client: Client,
    config: MqttSinkConfig,
}

impl MqttSink {
    /// Connects to the broker now (not lazily) so construction failure is
    /// visible immediately rather than surfacing on the first `publish`.
    pub fn connect(config: MqttSinkConfig) -> Result<Self, TelemetryError> {
        let mut opts = MqttOptions::new(&config.client_id, &config.broker_host, config.broker_port);
        opts.set_keep_alive(Duration::from_secs(5));
        let (client, mut connection) = Client::new(opts, 16);

        // Drive the connection handshake far enough to know whether it
        // actually succeeded, instead of returning an object that only
        // fails later. rumqttc's sync `Client` requires its `Connection`
        // to be polled for anything (including the initial CONNACK) to
        // happen at all.
        for notification in connection.iter() {
            match notification {
                Ok(rumqttc::Event::Incoming(rumqttc::Packet::ConnAck(_))) => break,
                Ok(_) => continue,
                Err(e) => {
                    return Err(TelemetryError::PublishFailed {
                        reason: format!("broker connection failed: {e}"),
                    })
                }
            }
        }

        // The `Connection` must keep being polled in the background or
        // the client's outgoing publishes never actually flush to the
        // socket. Spawn a thread that just drains it for the sink's
        // lifetime; it owns no telemetry logic, only keeps the transport
        // alive.
        std::thread::spawn(move || {
            for notification in connection.iter() {
                if notification.is_err() {
                    break;
                }
            }
        });

        Ok(Self { client, config })
    }
}

impl TelemetrySink for MqttSink {
    fn publish(&mut self, topic: &str, payload: &[u8]) -> Result<(), TelemetryError> {
        if payload.len() > self.config.sink.max_payload_bytes {
            return Err(TelemetryError::PayloadTooLarge {
                actual: payload.len(),
                limit: self.config.sink.max_payload_bytes,
            });
        }
        self.client
            .publish(topic, QoS::AtLeastOnce, false, payload)
            .map_err(|e| TelemetryError::PublishFailed {
                reason: e.to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connecting_to_a_nonexistent_broker_fails_cleanly_not_by_hanging_or_panicking() {
        let config = MqttSinkConfig {
            broker_host: "127.0.0.1".to_string(),
            // Port chosen to be reliably unused in test environments.
            broker_port: 1,
            ..Default::default()
        };
        let result = MqttSink::connect(config);
        assert!(
            result.is_err(),
            "connecting to a closed port must fail, not hang"
        );
    }
}

// Real-broker integration test lives in `tests/mqtt_sink_integration.rs`,
// gated behind the `GENESIS_MQTT_INTEGRATION=1` env var (see that file's
// doc comment) since it requires `make observability-up` to have been run.
