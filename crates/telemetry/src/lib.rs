//! Observation-plane telemetry types and publication trait for Genesis.
//!
//! Architectural read-only boundary: this crate has **zero dependency on
//! `crates/consensus`** (check `Cargo.toml` — there is no `consensus = {...}`
//! line, and `cargo tree -p telemetry` shows no `consensus` edge). That is
//! deliberate, not incidental: it is structurally impossible for this crate
//! to construct a `ManagementCommand` or otherwise express a write/mutation
//! into simulation state, because it never has access to that type at all.
//! A caller that needs to *observe* consensus state (e.g. `region-node`)
//! depends on both crates and converts; this crate never depends on
//! `consensus` in the other direction.

pub mod message;
pub mod mqtt_sink;
pub mod sink;
pub mod topic;

pub use message::{TelemetryLifecycleState, WorldClock, WorldStatus};
pub use mqtt_sink::{unique_client_id, MqttSink, MqttSinkConfig};
pub use sink::{InMemorySink, SinkConfig, TelemetryError, TelemetrySink};
pub use topic::{world_clock_topic, world_status_topic};
