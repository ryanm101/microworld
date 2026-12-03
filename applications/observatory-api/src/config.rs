//! Configuration from env vars, with the same localhost defaults
//! `deployments/observability/compose.yaml` exposes — never hardcoded
//! elsewhere. Mirrors `collector::CollectorConfig`'s pattern.

#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub bind_addr: String,
    pub database_url: String,
    pub mqtt_host: String,
    pub mqtt_port: u16,
    /// Placeholder bearer-token scheme for the admin router shell (W3.3).
    /// This is intentionally minimal — a real credential/session system
    /// is out of scope for this phase; see docs/mechanics/observatory-api.md.
    pub admin_token: String,
    /// Where regional checkpoint files live for historical replay (W5):
    /// `{checkpoint_dir}/world-{id}/region-{id}/tick-{tick}.bin`. No
    /// archive-upload pipeline exists yet (checkpoints are produced by
    /// `region-node`/`genesis-cli` locally per Phase A/B, not shipped
    /// anywhere centrally) — this points at wherever an operator has
    /// made them available, e.g. a mounted volume or a manual copy.
    pub checkpoint_dir: String,
    /// Which `migration::WorldTopology` the real region-node cluster
    /// this API observes is running — `"flat6"` (default) or
    /// `"diagram"`, same two names and same meaning as region-node's
    /// own `--topology=` flag (`applications/region-node/src/main.rs`'s
    /// `topology_from_name`). Required so `replay::get_world_map`'s
    /// region origin computation agrees with whichever origin function
    /// region-node itself used to compute the individual positions
    /// stored in the checkpoints this API reads — the two silently
    /// drifting apart is exactly the bug that motivated adding this
    /// field (a live `--topology=diagram` deployment rendered its real
    /// ten-region continent/island world tiled into the old flat
    /// grid's shape).
    pub topology: String,
}

impl ApiConfig {
    pub fn from_env() -> Self {
        Self {
            bind_addr: std::env::var("GENESIS_OBSERVATORY_BIND")
                .unwrap_or_else(|_| "127.0.0.1:8080".to_string()),
            database_url: std::env::var("GENESIS_DATABASE_URL").unwrap_or_else(|_| {
                "postgresql://genesis:genesis@localhost:5432/genesis_observatory".to_string()
            }),
            mqtt_host: std::env::var("GENESIS_MQTT_HOST").unwrap_or_else(|_| "localhost".into()),
            mqtt_port: std::env::var("GENESIS_MQTT_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(1883),
            admin_token: std::env::var("GENESIS_ADMIN_TOKEN")
                .unwrap_or_else(|_| "genesis-dev-admin-token".to_string()),
            checkpoint_dir: std::env::var("GENESIS_CHECKPOINT_DIR")
                .unwrap_or_else(|_| "./checkpoints".to_string()),
            topology: std::env::var("GENESIS_TOPOLOGY").unwrap_or_else(|_| "flat6".to_string()),
        }
    }
}
