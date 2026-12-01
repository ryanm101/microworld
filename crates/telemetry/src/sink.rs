//! `TelemetrySink`: this project's established platform-abstraction pattern
//! (mirrors `platform-api::Transport`/`Storage`) applied to telemetry
//! publication. A real MQTT-backed implementation lands in a follow-up pass
//! once Mosquitto is available (see `docs/decisions/web-observatory-stack.md`);
//! `InMemorySink` is the test double used until then.

use thiserror::Error;

/// Default cap on a single telemetry payload. Telemetry is loss-tolerant by
/// design (per the spec: "telemetry message loss may be tolerated and
/// repaired through resynchronisation") — rejecting an oversized payload
/// outright is preferable to fragmenting it like the P2P transport does,
/// since a dropped-and-resynced telemetry update costs nothing a caller
/// can't recover from on the next tick.
#[derive(Debug, Clone, Copy)]
pub struct SinkConfig {
    pub max_payload_bytes: usize,
}

impl Default for SinkConfig {
    fn default() -> Self {
        Self {
            max_payload_bytes: 4096,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TelemetryError {
    #[error("payload of {actual} bytes exceeds the {limit}-byte sink limit")]
    PayloadTooLarge { actual: usize, limit: usize },
    #[error("telemetry publish failed: {reason}")]
    PublishFailed { reason: String },
}

pub trait TelemetrySink {
    fn publish(&mut self, topic: &str, payload: &[u8]) -> Result<(), TelemetryError>;
}

/// Shared payload-size guard for every `TelemetrySink` implementation
/// (currently `InMemorySink` and `mqtt_sink::MqttSink`), so the
/// over-the-limit check and its `PayloadTooLarge` construction can't
/// silently drift apart between sinks.
pub(crate) fn check_payload_size(
    payload: &[u8],
    max_payload_bytes: usize,
) -> Result<(), TelemetryError> {
    if payload.len() > max_payload_bytes {
        return Err(TelemetryError::PayloadTooLarge {
            actual: payload.len(),
            limit: max_payload_bytes,
        });
    }
    Ok(())
}

/// Records every successfully published (topic, payload) pair, for use in
/// tests and until a real broker-backed sink exists.
#[derive(Debug, Default)]
pub struct InMemorySink {
    config: SinkConfig,
    pub published: Vec<(String, Vec<u8>)>,
}

impl InMemorySink {
    pub fn new(config: SinkConfig) -> Self {
        Self {
            config,
            published: Vec::new(),
        }
    }
}

impl TelemetrySink for InMemorySink {
    fn publish(&mut self, topic: &str, payload: &[u8]) -> Result<(), TelemetryError> {
        check_payload_size(payload, self.config.max_payload_bytes)?;
        self.published.push((topic.to_string(), payload.to_vec()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_within_the_limit_is_recorded() {
        let mut sink = InMemorySink::new(SinkConfig {
            max_payload_bytes: 10,
        });
        sink.publish("t", &[1, 2, 3]).unwrap();
        assert_eq!(sink.published, vec![("t".to_string(), vec![1, 2, 3])]);
    }

    #[test]
    fn an_oversized_payload_is_rejected_before_publish_not_silently_sent() {
        let mut sink = InMemorySink::new(SinkConfig {
            max_payload_bytes: 2,
        });
        let result = sink.publish("t", &[1, 2, 3]);
        assert_eq!(
            result,
            Err(TelemetryError::PayloadTooLarge {
                actual: 3,
                limit: 2
            })
        );
        assert!(
            sink.published.is_empty(),
            "a rejected payload must not appear in what was published"
        );
    }

    #[test]
    fn a_payload_exactly_at_the_limit_is_accepted() {
        let mut sink = InMemorySink::new(SinkConfig {
            max_payload_bytes: 3,
        });
        assert!(sink.publish("t", &[1, 2, 3]).is_ok());
    }
}
