//! Collector: subscribes to Genesis telemetry over MQTT, archives it to
//! Postgres. Topic parsing and payload decoding are kept separate from the
//! network/DB I/O so the logic that matters is unit-testable without a
//! real broker or database — the slow, real-infrastructure path is
//! exercised separately by `tests/collector_integration.rs`.

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicKind {
    WorldStatus,
    WorldClock,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CollectorError {
    #[error("topic '{0}' does not match any known telemetry topic pattern")]
    UnrecognisedTopic(String),
    #[error("failed to decode payload for topic '{topic}': {reason}")]
    DecodeFailed { topic: String, reason: String },
}

/// Parses `genesis/{world_id}/world/status` or `.../world/clock` into its
/// kind and world_id. A malformed/unrecognised topic is rejected outright
/// — never guessed at or defaulted — so a future unrelated topic on the
/// same broker can never be silently misinterpreted as telemetry.
pub fn parse_topic(topic: &str) -> Result<(TopicKind, u64), CollectorError> {
    let parts: Vec<&str> = topic.split('/').collect();
    if parts.len() == 4 && parts[0] == "genesis" && parts[2] == "world" {
        if let Ok(world_id) = parts[1].parse::<u64>() {
            match parts[3] {
                "status" => return Ok((TopicKind::WorldStatus, world_id)),
                "clock" => return Ok((TopicKind::WorldClock, world_id)),
                _ => {}
            }
        }
    }
    Err(CollectorError::UnrecognisedTopic(topic.to_string()))
}

pub fn decode_world_status(
    topic: &str,
    payload: &[u8],
) -> Result<telemetry::WorldStatus, CollectorError> {
    postcard::from_bytes(payload).map_err(|e| CollectorError::DecodeFailed {
        topic: topic.to_string(),
        reason: e.to_string(),
    })
}

pub fn decode_world_clock(
    topic: &str,
    payload: &[u8],
) -> Result<telemetry::WorldClock, CollectorError> {
    postcard::from_bytes(payload).map_err(|e| CollectorError::DecodeFailed {
        topic: topic.to_string(),
        reason: e.to_string(),
    })
}

/// Thin wrapper over a real Postgres connection. Construction and every
/// method here require a live database — covered by the integration test,
/// not unit tests (there is nothing meaningful to unit-test about a SQL
/// `INSERT` without executing it against a real server).
pub struct Archive {
    client: tokio_postgres::Client,
}

impl Archive {
    pub async fn connect(database_url: &str) -> Result<Self, tokio_postgres::Error> {
        let (client, connection) =
            tokio_postgres::connect(database_url, tokio_postgres::NoTls).await?;
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                eprintln!("postgres connection error: {e}");
            }
        });
        Ok(Self { client })
    }

    pub async fn insert_world_status(
        &self,
        status: &telemetry::WorldStatus,
    ) -> Result<(), tokio_postgres::Error> {
        self.client
            .execute(
                "INSERT INTO world_status_history (world_id, lifecycle) VALUES ($1, $2)",
                &[
                    &(status.world_id as i64),
                    &format!("{:?}", status.lifecycle),
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn insert_world_clock(
        &self,
        clock: &telemetry::WorldClock,
    ) -> Result<(), tokio_postgres::Error> {
        self.client
            .execute(
                "INSERT INTO world_clock_history (world_id, authorized_tick) VALUES ($1, $2)",
                &[&(clock.world_id as i64), &(clock.authorized_tick as i64)],
            )
            .await?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct CollectorConfig {
    pub mqtt_host: String,
    pub mqtt_port: u16,
    pub database_url: String,
}

impl CollectorConfig {
    /// Reads configuration from env vars, with the same defaults the
    /// `deployments/observability/compose.yaml` stack exposes on
    /// localhost — never hardcoded elsewhere.
    pub fn from_env() -> Self {
        Self {
            mqtt_host: std::env::var("GENESIS_MQTT_HOST")
                .unwrap_or_else(|_| "localhost".to_string()),
            mqtt_port: std::env::var("GENESIS_MQTT_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(1883),
            database_url: std::env::var("GENESIS_DATABASE_URL").unwrap_or_else(|_| {
                "postgresql://genesis:genesis@localhost:5432/genesis_observatory".to_string()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_world_status_topic() {
        assert_eq!(
            parse_topic("genesis/42/world/status"),
            Ok((TopicKind::WorldStatus, 42))
        );
    }

    #[test]
    fn parses_a_world_clock_topic() {
        assert_eq!(
            parse_topic("genesis/42/world/clock"),
            Ok((TopicKind::WorldClock, 42))
        );
    }

    #[test]
    fn rejects_a_topic_with_a_non_numeric_world_id() {
        assert!(parse_topic("genesis/not-a-number/world/status").is_err());
    }

    #[test]
    fn rejects_a_topic_with_an_unknown_suffix() {
        assert!(parse_topic("genesis/42/world/something-else").is_err());
    }

    #[test]
    fn rejects_a_topic_that_does_not_match_the_genesis_prefix_at_all() {
        assert!(parse_topic("completely/unrelated/topic").is_err());
    }

    #[test]
    fn decoding_a_well_formed_world_status_payload_succeeds() {
        let original = telemetry::WorldStatus {
            world_id: 1,
            lifecycle: telemetry::TelemetryLifecycleState::Running,
        };
        let bytes = postcard::to_allocvec(&original).unwrap();
        let decoded = decode_world_status("genesis/1/world/status", &bytes).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn decoding_a_malformed_world_status_payload_is_rejected_not_panicking() {
        let garbage = vec![0xFF, 0xFF, 0xFF];
        let result = decode_world_status("genesis/1/world/status", &garbage);
        assert!(
            result.is_err(),
            "a malformed payload must be rejected, never silently accepted or panic"
        );
    }

    #[test]
    fn decoding_a_truncated_world_clock_payload_is_rejected() {
        let original = telemetry::WorldClock {
            world_id: 1,
            authorized_tick: 100,
        };
        let bytes = postcard::to_allocvec(&original).unwrap();
        let truncated = &bytes[..bytes.len() - 1];
        assert!(decode_world_clock("genesis/1/world/clock", truncated).is_err());
    }

    #[test]
    fn config_from_env_falls_back_to_documented_defaults_when_unset() {
        // Deliberately not setting the env vars here; this test asserts the
        // defaults, not whatever happens to be in this process's actual
        // environment, so it only touches vars this test itself controls.
        std::env::remove_var("GENESIS_MQTT_HOST");
        std::env::remove_var("GENESIS_MQTT_PORT");
        std::env::remove_var("GENESIS_DATABASE_URL");
        let config = CollectorConfig::from_env();
        assert_eq!(config.mqtt_host, "localhost");
        assert_eq!(config.mqtt_port, 1883);
        assert_eq!(
            config.database_url,
            "postgresql://genesis:genesis@localhost:5432/genesis_observatory"
        );
    }
}
