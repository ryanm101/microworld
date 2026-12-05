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

use crate::error::{parse_u64, ApiError};

#[derive(Debug, Clone)]
pub struct ReplayState {
    pub checkpoint_dir: PathBuf,
    /// Mirrors `ApiConfig::topology` — see that field's own doc
    /// comment for why `get_world_map`'s region-origin computation
    /// must agree with it.
    pub topology: String,
}

/// Resolves `topology` ("flat6"/"diagram") into the real origin
/// function to use — the same two names and same panic-on-unknown
/// discipline `region-node`'s own `topology_from_name` already uses.
fn resolved_region_origin(topology: &str, region: identifiers::RegionId) -> geography::GlobalPosition {
    match topology {
        "flat6" => geography::region_origin(region),
        "diagram" => geography::diagram_region_origin(region),
        other => panic!("GENESIS_TOPOLOGY must be 'flat6' or 'diagram', got '{other}'"),
    }
}

/// A tile position in the shared global coordinate space (see
/// `geography::GlobalPosition`), reshaped for the API boundary rather
/// than leaking the internal crate's type directly.
#[derive(Debug, Serialize)]
pub struct Position {
    pub x: i64,
    pub y: i64,
}

impl From<geography::GlobalPosition> for Position {
    fn from(p: geography::GlobalPosition) -> Self {
        Position { x: p.x, y: p.y }
    }
}

#[derive(Debug, Serialize)]
pub struct IndividualSummary {
    pub id: u64,
    pub region: u64,
    pub position: Position,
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

/// Full detail for one individual at a replayed tick — everything a
/// checkpoint actually captures, reshaped for display. Memory contents
/// are deliberately omitted (not useful to render as-is; a future pass
/// can add a summarized view if that's ever wanted).
#[derive(Debug, Serialize)]
pub struct IndividualDetail {
    pub id: u64,
    pub region: u64,
    pub position: Position,
    pub alive: bool,
    pub sex: &'static str,
    pub age_ticks: f32,
    pub health: f32,
    pub hunger: f32,
    pub thirst: f32,
    pub energy: f32,
    pub temperature: f32,
    pub pain: f32,
    pub carried_resources: f32,
    pub traits: TraitSummary,
    pub brain_architecture: String,
    pub generation: u32,
    pub parent_a: Option<u64>,
    pub parent_b: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct TraitSummary {
    pub strength: f32,
    pub endurance: f32,
    pub movement_speed: f32,
    pub sensory_acuity: f32,
    pub curiosity: f32,
    pub aggression: f32,
    pub sociability: f32,
    pub risk_tolerance: f32,
    pub metabolic_efficiency: f32,
    pub lifespan_ticks: f32,
    pub fertility: f32,
}

/// Pure lookup, unit-testable without any HTTP/filesystem scaffolding:
/// finds the individual with the given id in a decoded population, or
/// `None` if the tick/region has no such individual.
fn find_individual(
    population: &[persistence::IndividualRecord],
    individual_id: u64,
) -> Option<IndividualDetail> {
    population
        .iter()
        .find(|record| record.id.value() == individual_id)
        .map(|record| IndividualDetail {
            id: record.id.value(),
            region: record.region.value(),
            position: record.position.into(),
            alive: record.biology.is_alive(),
            sex: match record.biology.sex() {
                biology::Sex::Male => "male",
                biology::Sex::Female => "female",
            },
            age_ticks: record.biology.age_ticks(),
            health: record.biology.health(),
            hunger: record.biology.hunger(),
            thirst: record.biology.thirst(),
            energy: record.biology.energy(),
            temperature: record.biology.temperature(),
            pain: record.biology.pain(),
            carried_resources: record.biology.carried_resources(),
            traits: TraitSummary {
                strength: record.traits.strength,
                endurance: record.traits.endurance,
                movement_speed: record.traits.movement_speed,
                sensory_acuity: record.traits.sensory_acuity,
                curiosity: record.traits.curiosity,
                aggression: record.traits.aggression,
                sociability: record.traits.sociability,
                risk_tolerance: record.traits.risk_tolerance,
                metabolic_efficiency: record.traits.metabolic_efficiency,
                lifespan_ticks: record.traits.lifespan_ticks,
                fertility: record.traits.fertility,
            },
            brain_architecture: format!("{:?}", record.brain.architecture),
            generation: record.genealogy.as_ref().map(|g| g.generation).unwrap_or(0),
            parent_a: record.genealogy.as_ref().map(|g| g.parent_a.value()),
            parent_b: record.genealogy.as_ref().map(|g| g.parent_b.value()),
        })
}

/// Decodes a [`brain_api::BrainSnapshot`] into a human-observable
/// summary by dispatching to the owning architecture's own `summarize`
/// — this module doesn't know or duplicate any architecture's wire
/// format, it only routes to the crate that does. `Random` has no
/// learned state at all, so it's handled here directly rather than by
/// fabricating a fake summary in `brain-random`.
fn summarize_brain(
    snapshot: &brain_api::BrainSnapshot,
) -> Result<brain_api::CognitiveSummary, ApiError> {
    use brain_api::BrainArchitecture;
    let result = match snapshot.architecture {
        BrainArchitecture::Random => {
            return Ok(brain_api::CognitiveSummary {
                architecture: BrainArchitecture::Random,
                learned_entries: None,
                per_action: Vec::new(),
            })
        }
        BrainArchitecture::Tabular => brain_tabular::TabularBrain::summarize(snapshot),
        BrainArchitecture::Linear => {
            brain_linear::LinearBrain::summarize(snapshot).map_err(|e| match e {
                brain_linear::FromSnapshotError::WrongArchitecture { found } => {
                    brain_tabular::FromSnapshotError::WrongArchitecture { found }
                }
                other => brain_tabular::FromSnapshotError::Decode {
                    message: other.to_string(),
                },
            })
        }
        BrainArchitecture::FeedForward => brain_feed_forward::FeedForwardBrain::summarize(snapshot)
            .map_err(|e| match e {
                brain_feed_forward::FromSnapshotError::WrongArchitecture { found } => {
                    brain_tabular::FromSnapshotError::WrongArchitecture { found }
                }
                other => brain_tabular::FromSnapshotError::Decode {
                    message: other.to_string(),
                },
            }),
        BrainArchitecture::Recurrent => brain_recurrent::RecurrentBrain::summarize(snapshot)
            .map_err(|e| match e {
                brain_recurrent::FromSnapshotError::WrongArchitecture { found } => {
                    brain_tabular::FromSnapshotError::WrongArchitecture { found }
                }
                other => brain_tabular::FromSnapshotError::Decode {
                    message: other.to_string(),
                },
            }),
    };
    result.map_err(|_| ApiError::NotFound {
        resource: "cognitive-summary",
    })
}

pub(crate) fn checkpoint_path(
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

/// Tick number of the most-recently-written `tick-<N>.bin` for a
/// region, or `None` if the region's snapshot directory doesn't exist
/// yet or has nothing in it — callers treat that as 404, not an error,
/// since "simulation hasn't written a snapshot yet" is an expected,
/// routine state.
///
/// Recency is judged by file modification time, not by the tick number
/// in the filename. A simulation reset restarts region-node's tick
/// counter at 0 while deliberately preserving this directory (so the
/// Historic view keeps the previous run's data) — so a lower tick
/// number does not mean an older file. Picking the highest tick number
/// instead would keep resolving "latest" to a stale pre-reset snapshot
/// until the new run's tick count numerically exceeds it, which can
/// take a long time, even though real "latest" data has been sitting
/// right there the whole time.
pub(crate) fn latest_snapshot_tick(
    checkpoint_dir: &std::path::Path,
    world_id: u64,
    region_id: u64,
) -> Option<u64> {
    let dir = checkpoint_dir
        .join(format!("world-{world_id}"))
        .join(format!("region-{region_id}"));
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let tick: u64 = e
                .file_name()
                .to_str()?
                .strip_prefix("tick-")?
                .strip_suffix(".bin")?
                .parse()
                .ok()?;
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, tick))
        })
        // Secondary tie-break by tick number: two writes landing within
        // the same mtime granularity window would otherwise fall back
        // to `read_dir`'s OS-defined enumeration order (not write
        // order — e.g. ext4 commonly orders by a filename hash), which
        // can disagree between this function and
        // `region-node::prune_old_snapshots` reading the same
        // directory. Tick numbers are monotonic within a single run, so
        // this is a safe, deterministic secondary signal, not a
        // regression back to "pick by tick number" (that only decides
        // ties genuine mtime ordering couldn't).
        .max_by_key(|(modified, tick)| (*modified, *tick))
        .map(|(_, tick)| tick)
}

/// Loads and decodes a region's most-recent checkpoint into its
/// [`persistence::RegionalPayload`] — the one shared "find latest tick,
/// build its path, load it, decode its population+chronicle payload"
/// sequence every handler in this file that only cares about "the
/// current state of this region" already needed (see
/// `get_world_map`/`get_replay_snapshot`/`get_individual_detail`/
/// `get_cognitive_summary`, all of which inline some or all of this
/// same sequence). `chronicle.rs`'s endpoints (Task D6.2) need exactly
/// this same sequence — load the latest checkpoint for a region, no
/// specific tick requested — so this is `pub(crate)` specifically so
/// that module can call it instead of duplicating
/// `checkpoint_path`/`latest_snapshot_tick`/`load_checkpoint_readonly`/
/// `decode_population` a second time.
///
/// Unlike `get_world_map`'s per-region loop (which silently skips a
/// region whose latest checkpoint fails to load/decode, so one bad
/// region never blanks the whole map), a single-region endpoint has no
/// "other regions" to fall back to, so every failure here is a real
/// `ApiError::NotFound` the caller propagates — "no snapshot yet" and
/// "latest snapshot isn't a population checkpoint" are both treated as
/// the same honest 404, not a 500, since both are routine states (a
/// region that hasn't started, or an infra-only checkpoint) rather than
/// a server malfunction.
pub(crate) fn load_latest_regional_payload(
    checkpoint_dir: &std::path::Path,
    world_id: u64,
    region_id: u64,
) -> Result<(u64, persistence::RegionalPayload), ApiError> {
    let tick = latest_snapshot_tick(checkpoint_dir, world_id, region_id).ok_or(
        ApiError::NotFound {
            resource: "checkpoint",
        },
    )?;
    let path = checkpoint_path(checkpoint_dir, world_id, region_id, tick);
    let checkpoint =
        persistence::load_checkpoint_readonly(&path).map_err(|_| ApiError::NotFound {
            resource: "checkpoint",
        })?;
    let payload = checkpoint
        .decode_population()
        .map_err(|_| ApiError::NotFound {
            resource: "checkpoint",
        })?;
    Ok((tick, payload))
}

#[derive(Debug, Serialize)]
struct LatestTick {
    tick: u64,
}

async fn get_latest_tick(
    Path((world_id_raw, region_id_raw)): Path<(String, String)>,
    State(state): State<ReplayState>,
) -> Result<Json<LatestTick>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;
    latest_snapshot_tick(&state.checkpoint_dir, world_id, region_id)
        .map(|tick| Json(LatestTick { tick }))
        .ok_or(ApiError::NotFound {
            resource: "checkpoint",
        })
}

/// Every region id with at least one snapshot for this world, discovered
/// by listing `{checkpoint_dir}/world-{id}/` subdirectories named
/// `region-<id>` — there is no separate registry of "which regions
/// exist" anywhere else (each region-node process is an independent,
/// opt-in snapshot writer; see `applications/region-node`'s
/// `--replay-snapshot-dir`). Sorted for a stable, predictable map
/// rendering order.
fn discover_regions(checkpoint_dir: &std::path::Path, world_id: u64) -> Vec<u64> {
    let dir = checkpoint_dir.join(format!("world-{world_id}"));
    let mut regions: Vec<u64> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_prefix("region-")?
                .parse::<u64>()
                .ok()
        })
        .collect();
    regions.sort_unstable();
    regions
}

#[derive(Debug, Serialize)]
pub struct RegionMapSummary {
    pub region_id: u64,
    /// Where this region's local (0,0) tile sits in the shared global
    /// grid (`geography::region_origin`) — the frontend uses this to
    /// place each region's terrain/individuals on one combined map
    /// without needing to know the layout math itself.
    pub origin: Position,
    pub latest_tick: u64,
    pub living_count: usize,
    pub total_count: usize,
    pub individuals: Vec<IndividualSummary>,
}

#[derive(Debug, Serialize)]
pub struct WorldMap {
    pub world_id: u64,
    pub regions: Vec<RegionMapSummary>,
}

/// One combined snapshot across every region that currently has replay
/// data, each at its own latest tick (regions don't necessarily share
/// exactly the same latest tick, since snapshot-writing and pruning
/// happen independently per region-node process). A region that exists
/// on disk but whose latest checkpoint fails to load/decode is silently
/// skipped rather than failing the whole map — one corrupt/mid-write
/// file must never blank out every other region's data.
async fn get_world_map(
    Path(world_id_raw): Path<String>,
    State(state): State<ReplayState>,
) -> Result<Json<WorldMap>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;

    let regions = discover_regions(&state.checkpoint_dir, world_id)
        .into_iter()
        .filter_map(|region_id| {
            let tick = latest_snapshot_tick(&state.checkpoint_dir, world_id, region_id)?;
            let path = checkpoint_path(&state.checkpoint_dir, world_id, region_id, tick);
            let checkpoint = persistence::load_checkpoint_readonly(&path).ok()?;
            let payload = checkpoint.decode_population().ok()?;
            let individuals = individual_summaries(&payload.population);
            let living_count = individuals.iter().filter(|i| i.alive).count();
            let total_count = individuals.len();
            let origin =
                resolved_region_origin(&state.topology, identifiers::RegionId::new(region_id))
                    .into();
            Some(RegionMapSummary {
                region_id,
                origin,
                latest_tick: tick,
                living_count,
                total_count,
                individuals,
            })
        })
        .collect();

    Ok(Json(WorldMap { world_id, regions }))
}

fn individual_summaries(population: &[persistence::IndividualRecord]) -> Vec<IndividualSummary> {
    population
        .iter()
        .map(|individual| IndividualSummary {
            id: individual.id.value(),
            region: individual.region.value(),
            position: individual.position.into(),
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
        persistence::load_checkpoint_readonly(&path).map_err(|_| ApiError::NotFound {
            resource: "checkpoint",
        })?;

    let population = checkpoint
        .decode_population()
        .ok()
        .map(|payload| individual_summaries(&payload.population));

    Ok(Json(ReplaySnapshot {
        world_id,
        region_id,
        captured_tick: checkpoint.captured_tick,
        schema_version: checkpoint.schema_version,
        population,
    }))
}

async fn get_individual_detail(
    Path((world_id_raw, region_id_raw, tick_raw, individual_id_raw)): Path<(
        String,
        String,
        String,
        String,
    )>,
    State(state): State<ReplayState>,
) -> Result<Json<IndividualDetail>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;
    let tick = parse_u64(&tick_raw, "tick")?;
    let individual_id = parse_u64(&individual_id_raw, "individual_id")?;

    let path = checkpoint_path(&state.checkpoint_dir, world_id, region_id, tick);
    let checkpoint =
        persistence::load_checkpoint_readonly(&path).map_err(|_| ApiError::NotFound {
            resource: "checkpoint",
        })?;
    let payload = checkpoint
        .decode_population()
        .map_err(|_| ApiError::NotFound {
            resource: "individual",
        })?;

    find_individual(&payload.population, individual_id)
        .map(Json)
        .ok_or(ApiError::NotFound {
            resource: "individual",
        })
}

async fn get_cognitive_summary(
    Path((world_id_raw, region_id_raw, tick_raw, individual_id_raw)): Path<(
        String,
        String,
        String,
        String,
    )>,
    State(state): State<ReplayState>,
) -> Result<Json<brain_api::CognitiveSummary>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;
    let tick = parse_u64(&tick_raw, "tick")?;
    let individual_id = parse_u64(&individual_id_raw, "individual_id")?;

    let path = checkpoint_path(&state.checkpoint_dir, world_id, region_id, tick);
    let checkpoint =
        persistence::load_checkpoint_readonly(&path).map_err(|_| ApiError::NotFound {
            resource: "checkpoint",
        })?;
    let payload = checkpoint
        .decode_population()
        .map_err(|_| ApiError::NotFound {
            resource: "individual",
        })?;

    let record = payload
        .population
        .iter()
        .find(|record| record.id.value() == individual_id)
        .ok_or(ApiError::NotFound {
            resource: "individual",
        })?;

    summarize_brain(&record.brain).map(Json)
}

pub fn router(state: ReplayState) -> Router {
    Router::new()
        .route("/worlds/:world_id/map", get(get_world_map))
        .route(
            "/worlds/:world_id/replay/:region_id/latest",
            get(get_latest_tick),
        )
        .route(
            "/worlds/:world_id/replay/:region_id/:tick",
            get(get_replay_snapshot),
        )
        .route(
            "/worlds/:world_id/replay/:region_id/:tick/individuals/:individual_id",
            get(get_individual_detail),
        )
        .route(
            "/worlds/:world_id/replay/:region_id/:tick/individuals/:individual_id/cognitive",
            get(get_cognitive_summary),
        )
        .route(
            "/worlds/:world_id/regions/:region_id/terrain",
            get(get_terrain),
        )
        .with_state(state)
}

/// Terrain is never persisted in a checkpoint — `geography::generate_region`
/// is a pure, deterministic function of `(seed, region)`, so a real running
/// world's terrain would come from its world seed, the same way any other
/// deterministic-from-seed state in this project works. **No world seed is
/// persisted anywhere in the real deployed system today** (`region-node`'s
/// consensus state has no such field — it doesn't run simulation content at
/// all yet), so this endpoint takes an explicit `?seed=` query parameter
/// rather than pretending to read "the" world's real seed from state that
/// doesn't exist. This is deterministic terrain visualization grounded in a
/// seed you choose, not a claim that it's the actual terrain of a live
/// world — an honest scoping, not a shortcut.
const DEFAULT_TERRAIN_SEED: u64 = 1;

#[derive(Debug, serde::Deserialize)]
struct TerrainParams {
    seed: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct TerrainTile {
    pub x: i64,
    pub y: i64,
    pub terrain: String,
    pub elevation: f32,
}

#[derive(Debug, Serialize)]
pub struct TerrainGrid {
    pub region_id: u64,
    pub seed: u64,
    pub size: u32,
    pub tiles: Vec<TerrainTile>,
}

fn terrain_grid_for(region_id: u64, seed: u64, topology: &str) -> TerrainGrid {
    let region = identifiers::RegionId::new(region_id);
    let origin = resolved_region_origin(topology, region);
    let map = geography::generate_region_at(
        seed,
        region,
        origin,
        &geography::NoiseConfig::default(),
        &geography::TerrainThresholds::default(),
    );
    let mut tiles = Vec::with_capacity((geography::REGION_SIZE * geography::REGION_SIZE) as usize);
    for local_y in 0..geography::REGION_SIZE {
        for local_x in 0..geography::REGION_SIZE {
            let tile = map.tile_at(local_x, local_y);
            tiles.push(TerrainTile {
                x: tile.position.x,
                y: tile.position.y,
                terrain: format!("{:?}", tile.terrain),
                elevation: tile.elevation,
            });
        }
    }
    TerrainGrid {
        region_id,
        seed,
        size: geography::REGION_SIZE,
        tiles,
    }
}

async fn get_terrain(
    Path((world_id_raw, region_id_raw)): Path<(String, String)>,
    axum::extract::Query(params): axum::extract::Query<TerrainParams>,
    State(state): State<ReplayState>,
) -> Result<Json<TerrainGrid>, ApiError> {
    let _world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;
    let seed = params.seed.unwrap_or(DEFAULT_TERRAIN_SEED);
    Ok(Json(terrain_grid_for(region_id, seed, &state.topology)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_grid_is_deterministic_given_the_same_seed_and_region() {
        let a = terrain_grid_for(2, 42, "flat6");
        let b = terrain_grid_for(2, 42, "flat6");
        assert_eq!(a.tiles.len(), b.tiles.len());
        for (ta, tb) in a.tiles.iter().zip(b.tiles.iter()) {
            assert_eq!(ta.x, tb.x);
            assert_eq!(ta.y, tb.y);
            assert_eq!(ta.terrain, tb.terrain);
            assert_eq!(ta.elevation, tb.elevation);
        }
    }

    #[test]
    fn terrain_grid_has_the_full_region_size_and_real_variation() {
        let grid = terrain_grid_for(0, 7, "flat6");
        assert_eq!(
            grid.tiles.len(),
            (geography::REGION_SIZE * geography::REGION_SIZE) as usize
        );

        // Negative case: this must be real varied terrain, not every
        // tile collapsed to the same type/elevation (which would mean
        // the generator was effectively a no-op or mis-wired).
        let distinct_terrains: std::collections::HashSet<_> =
            grid.tiles.iter().map(|t| t.terrain.clone()).collect();
        assert!(
            distinct_terrains.len() > 1,
            "expected real terrain variation, got only {distinct_terrains:?}"
        );
        let distinct_elevations: std::collections::HashSet<_> =
            grid.tiles.iter().map(|t| t.elevation.to_bits()).collect();
        assert!(
            distinct_elevations.len() > 1,
            "expected real elevation variation, got a flat/placeholder grid"
        );
    }

    #[test]
    fn terrain_grid_differs_for_different_seeds() {
        let a = terrain_grid_for(0, 1, "flat6");
        let b = terrain_grid_for(0, 2, "flat6");
        assert_ne!(
            a.tiles.iter().map(|t| t.elevation).collect::<Vec<_>>(),
            b.tiles.iter().map(|t| t.elevation).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn terrain_tiles_are_placed_at_the_requested_topologys_origin_not_the_flat_grid() {
        // Region 6 ("G") sits at flat6 origin (0, 64) but diagram origin
        // (0, 192) (crates/geography's diagram_region_origin) — these
        // must actually differ for this test to prove anything.
        let flat = terrain_grid_for(6, 1, "flat6");
        let diagram = terrain_grid_for(6, 1, "diagram");
        let flat_origin = flat
            .tiles
            .iter()
            .map(|t| (t.x, t.y))
            .min()
            .expect("non-empty grid");
        let diagram_origin = diagram
            .tiles
            .iter()
            .map(|t| (t.x, t.y))
            .min()
            .expect("non-empty grid");
        assert_ne!(
            flat_origin, diagram_origin,
            "flat6 and diagram must place region 6's tiles at different origins"
        );
        assert_eq!(
            diagram_origin,
            (
                geography::diagram_region_origin(identifiers::RegionId::new(6)).x,
                geography::diagram_region_origin(identifiers::RegionId::new(6)).y
            ),
            "diagram-topology terrain tiles must be placed at diagram_region_origin, \
             matching the same origin get_world_map uses for this region's box/individuals"
        );
    }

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
    fn latest_snapshot_tick_returns_the_most_recently_written_tick() {
        let dir = tempfile::tempdir().unwrap();
        let region_dir = dir.path().join("world-1").join("region-2");
        std::fs::create_dir_all(&region_dir).unwrap();
        for tick in [10, 30, 20] {
            std::fs::write(region_dir.join(format!("tick-{tick}.bin")), b"x").unwrap();
            // Forces a distinguishable mtime per write — this
            // filesystem's mtime resolution is coarser than a tight
            // write loop, so without this, writes can land in the same
            // tick and the "most recent" choice becomes arbitrary.
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // tick-20 is written last, after tick-30, so it's the real
        // "latest" even though 30 is the larger number.
        assert_eq!(latest_snapshot_tick(dir.path(), 1, 2), Some(20));
    }

    #[test]
    fn latest_snapshot_tick_prefers_a_fresh_low_tick_over_a_stale_high_tick_from_a_previous_run() {
        // Reproduces a real bug: this directory is deliberately preserved
        // across a simulation reset (so the Historic view keeps the
        // previous run's data), but the new run's tick counter restarts
        // at 0. Picking the highest tick NUMBER used to keep resolving
        // "latest" to the old run's much higher tick number forever.
        let dir = tempfile::tempdir().unwrap();
        let region_dir = dir.path().join("world-1").join("region-2");
        std::fs::create_dir_all(&region_dir).unwrap();
        std::fs::write(region_dir.join("tick-999999.bin"), b"stale run").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(region_dir.join("tick-0.bin"), b"fresh run").unwrap();
        assert_eq!(latest_snapshot_tick(dir.path(), 1, 2), Some(0));
    }

    #[test]
    fn latest_snapshot_tick_breaks_an_exact_mtime_tie_by_tick_number_not_read_dir_order() {
        // Reproduces a real gap an adversarial review found: without a
        // deterministic secondary key, two files sharing an mtime (easy
        // on filesystems/writers with coarser-than-expected timestamp
        // resolution) fall back to `read_dir`'s OS-defined enumeration
        // order, not write order — this function and
        // `region-node::prune_old_snapshots` reading the same directory
        // could then disagree about which file is "latest." Forces an
        // exact tie via `set_modified` rather than hoping a tight write
        // loop produces one, so this test is deterministic regardless
        // of the underlying filesystem's real timestamp granularity.
        let dir = tempfile::tempdir().unwrap();
        let region_dir = dir.path().join("world-1").join("region-2");
        std::fs::create_dir_all(&region_dir).unwrap();
        let low_path = region_dir.join("tick-10.bin");
        let high_path = region_dir.join("tick-20.bin");
        std::fs::write(&low_path, b"x").unwrap();
        std::fs::write(&high_path, b"x").unwrap();
        let tied_time = std::fs::metadata(&low_path).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&high_path)
            .unwrap()
            .set_modified(tied_time)
            .unwrap();
        assert_eq!(
            std::fs::metadata(&low_path).unwrap().modified().unwrap(),
            std::fs::metadata(&high_path).unwrap().modified().unwrap(),
            "precondition: both files must have the exact same mtime for this test to mean anything"
        );
        assert_eq!(latest_snapshot_tick(dir.path(), 1, 2), Some(20));
    }

    #[test]
    fn latest_snapshot_tick_is_none_when_the_region_directory_does_not_exist() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(latest_snapshot_tick(dir.path(), 1, 2), None);
    }

    #[test]
    fn latest_snapshot_tick_ignores_malformed_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let region_dir = dir.path().join("world-1").join("region-2");
        std::fs::create_dir_all(&region_dir).unwrap();
        std::fs::write(region_dir.join("not-a-snapshot.txt"), b"x").unwrap();
        std::fs::write(region_dir.join("tick-abc.bin"), b"x").unwrap();
        assert_eq!(latest_snapshot_tick(dir.path(), 1, 2), None);
    }

    #[test]
    fn discover_regions_finds_every_region_subdirectory_sorted() {
        let dir = tempfile::tempdir().unwrap();
        let world_dir = dir.path().join("world-1");
        for region in ["region-3", "region-1", "region-2"] {
            std::fs::create_dir_all(world_dir.join(region)).unwrap();
        }
        assert_eq!(discover_regions(dir.path(), 1), vec![1, 2, 3]);
    }

    #[test]
    fn discover_regions_is_empty_when_the_world_has_no_regions_yet() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(discover_regions(dir.path(), 1), Vec::<u64>::new());
    }

    #[test]
    fn discover_regions_ignores_non_region_entries() {
        let dir = tempfile::tempdir().unwrap();
        let world_dir = dir.path().join("world-1");
        std::fs::create_dir_all(world_dir.join("region-5")).unwrap();
        std::fs::write(world_dir.join("not-a-region.txt"), b"x").unwrap();
        assert_eq!(discover_regions(dir.path(), 1), vec![5]);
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

    fn sample_individual(id: u64) -> persistence::IndividualRecord {
        use brain_api::Brain;
        persistence::IndividualRecord {
            id: identifiers::IndividualId::new(id),
            region: identifiers::RegionId::new(7),
            position: geography::GlobalPosition {
                x: id as i64,
                y: id as i64 * 2,
            },
            traits: biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 9_000.0, 0.5),
            biology: biology::BiologicalState::founder(biology::Sex::Female),
            genealogy: None,
            brain: brain_tabular::TabularBrain::new(0, Default::default()).snapshot(),
            associative_memory: memory::AssociativeMemory::new(Default::default()),
            spatial_memory: memory::SpatialMemory::new(Default::default()),
            held_object: None,
        }
    }

    #[test]
    fn find_individual_returns_detail_for_a_real_match() {
        let population = vec![sample_individual(1), sample_individual(2)];
        let detail = find_individual(&population, 2).expect("individual 2 must be found");
        assert_eq!(detail.id, 2);
        assert_eq!(detail.region, 7);
        assert_eq!(detail.sex, "female");
        assert!(detail.alive);
    }

    #[test]
    fn find_individual_returns_none_for_an_id_not_present_at_this_tick() {
        // The negative case: an individual that doesn't exist in this
        // population must be a clean `None`, not a panic or a wrong
        // match — this is what the handler turns into a 404.
        let population = vec![sample_individual(1), sample_individual(2)];
        assert!(find_individual(&population, 999).is_none());
    }

    #[test]
    fn find_individual_reports_genealogy_when_present() {
        let mut individual = sample_individual(5);
        individual.genealogy = Some(reproduction::Genealogy {
            individual: identifiers::IndividualId::new(5),
            parent_a: identifiers::IndividualId::new(10),
            parent_b: identifiers::IndividualId::new(11),
            generation: 3,
        });
        let population = vec![individual];
        let detail = find_individual(&population, 5).unwrap();
        assert_eq!(detail.generation, 3);
        assert_eq!(detail.parent_a, Some(10));
        assert_eq!(detail.parent_b, Some(11));
    }

    #[test]
    fn find_individual_reports_zero_generation_and_no_parents_for_a_founder() {
        let population = vec![sample_individual(1)];
        let detail = find_individual(&population, 1).unwrap();
        assert_eq!(detail.generation, 0);
        assert_eq!(detail.parent_a, None);
        assert_eq!(detail.parent_b, None);
    }

    #[test]
    fn summarize_brain_decodes_real_learned_tabular_state() {
        let mut brain = brain_tabular::TabularBrain::new(0, Default::default());
        use brain_api::Brain as _;
        brain.learn(&brain_api::Experience {
            observation: senses::Observation::zeroed(),
            action: motor::ActionIntent {
                kind: brain_api::ALL_ACTIONS[0],
            },
            reward: 5.0,
            next_observation: senses::Observation::zeroed(),
            next_action: None,
            terminal: true,
        });
        let snapshot = brain.snapshot();

        let summary = summarize_brain(&snapshot).expect("tabular snapshot should decode");
        assert_eq!(summary.architecture, brain_api::BrainArchitecture::Tabular);
        assert!(summary.learned_entries.unwrap() > 0);
    }

    #[test]
    fn summarize_brain_reports_no_learned_state_for_random_without_fabricating_any() {
        let snapshot = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Random,
            payload: Vec::new(),
        };
        let summary =
            summarize_brain(&snapshot).expect("random has no learned state, not an error");
        assert_eq!(summary.architecture, brain_api::BrainArchitecture::Random);
        assert_eq!(summary.learned_entries, None);
        assert!(summary.per_action.is_empty());
    }

    #[test]
    fn summarize_brain_returns_not_found_for_a_corrupted_payload_rather_than_panicking() {
        let snapshot = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Tabular,
            payload: vec![0xFF, 0xFF, 0xFF],
        };
        let result = summarize_brain(&snapshot);
        assert!(matches!(
            result,
            Err(ApiError::NotFound {
                resource: "cognitive-summary"
            })
        ));
    }
}
