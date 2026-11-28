//! Historical replay (W5): reconstructs observational state from a
//! regional checkpoint file, strictly read-only — see
//! `persistence::load_checkpoint_readonly`'s doc for the non-mutation
//! guarantee this builds on.
//!
//! There is no archive-upload pipeline yet (checkpoints are produced
//! locally by `region-node`/`genesis-cli`, not shipped anywhere
//! centrally per Phase A/B) — this reads from an operator-configured
//! directory (`ReplayState::checkpoint_dir`), not from Postgres.
//!
//! Path safety: `world_id`/`region_id`/`tick` are parsed as `u64`
//! *before* any path is constructed, then re-stringified from the
//! parsed integer — the raw client-supplied path segments are never
//! substituted into a filesystem path, so no input (e.g. `../../etc`)
//! can ever reach `std::fs::read` as anything other than a decimal
//! number.

use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use std::path::PathBuf;

use crate::observation::ApiError;

#[derive(Debug, Clone)]
pub struct ReplayState {
    pub checkpoint_dir: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct IndividualSummary {
    pub id: u64,
    pub region: u64,
    pub age_ticks: f32,
    pub health: f32,
    pub alive: bool,
    pub generation: u32,
}

#[derive(Debug, Serialize)]
pub struct ReplaySnapshot {
    pub world_id: u64,
    pub region_id: u64,
    pub captured_tick: u64,
    pub schema_version: u16,
    /// `None` for an infra-only checkpoint (no population to show).
    pub population: Option<Vec<IndividualSummary>>,
}

fn checkpoint_path(
    checkpoint_dir: &std::path::Path,
    world_id: u64,
    region_id: u64,
    tick: u64,
) -> PathBuf {
    checkpoint_dir
        .join(format!("world-{world_id}"))
        .join(format!("region-{region_id}"))
        .join(format!("tick-{tick}.bin"))
}

fn parse_u64(raw: &str, what: &'static str) -> Result<u64, ApiError> {
    raw.parse::<u64>()
        .map_err(|_| ApiError::InvalidWorldId(format!("{what} '{raw}' is not a valid id/tick")))
}

async fn get_replay_snapshot(
    Path((world_id_raw, region_id_raw, tick_raw)): Path<(String, String, String)>,
    State(state): State<ReplayState>,
) -> Result<Json<ReplaySnapshot>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;
    let tick = parse_u64(&tick_raw, "tick")?;

    let path = checkpoint_path(&state.checkpoint_dir, world_id, region_id, tick);
    let checkpoint =
        persistence::load_checkpoint_readonly(&path).map_err(|_| ApiError::NotFound(world_id))?;

    let population = checkpoint.decode_population().ok().map(|payload| {
        payload
            .population
            .iter()
            .map(|individual| IndividualSummary {
                id: individual.id.value(),
                region: individual.region.value(),
                age_ticks: individual.biology.age_ticks(),
                health: individual.biology.health(),
                alive: individual.biology.is_alive(),
                generation: individual
                    .genealogy
                    .as_ref()
                    .map(|g| g.generation)
                    .unwrap_or(0),
            })
            .collect()
    });

    Ok(Json(ReplaySnapshot {
        world_id,
        region_id,
        captured_tick: checkpoint.captured_tick,
        schema_version: checkpoint.schema_version,
        population,
    }))
}

pub fn router(state: ReplayState) -> Router {
    Router::new()
        .route(
            "/worlds/:world_id/replay/:region_id/:tick",
            get(get_replay_snapshot),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_path_only_ever_substitutes_parsed_integers() {
        let dir = std::path::Path::new("/data/checkpoints");
        let path = checkpoint_path(dir, 1, 2, 300);
        assert_eq!(
            path,
            std::path::PathBuf::from("/data/checkpoints/world-1/region-2/tick-300.bin")
        );
    }

    #[test]
    fn parse_u64_rejects_a_path_traversal_attempt_rather_than_accepting_it() {
        // This is the actual safety property: a traversal-shaped string
        // can never even reach `checkpoint_path` as region/world/tick,
        // because it's rejected at the parse step first.
        assert!(parse_u64("../../etc/passwd", "region_id").is_err());
        assert!(parse_u64("1; rm -rf /", "tick").is_err());
    }

    #[test]
    fn parse_u64_accepts_a_valid_integer() {
        assert_eq!(parse_u64("42", "tick").unwrap(), 42);
    }
}
