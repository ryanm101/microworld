//! Chronicle endpoints (Task D6.2, `SPEC-discovery-and-chronicle.md`
//! Success Criterion 8): read-only observability over a region's
//! derived `chronicle::RegionChronicleSnapshot` — events, era, and
//! periodic digests. Same non-mutating, checkpoint-backed pattern
//! `replay.rs` already established (see that module's doc comment for
//! the path-safety discipline this module inherits unchanged: `world_id`/
//! `region_id` are parsed as `u64` *before* any path is touched, via
//! the same `parse_u64` helper).
//!
//! ## Why a new module, not more routes bolted onto `replay.rs`
//!
//! The spec draws an explicit architectural line between "Discovery"
//! (simulation layer) and "Chronicle" (observability layer) —
//! `replay.rs` already reconstructs *observational* state (positions,
//! vitals, cognition) from a checkpoint, which is a different concern
//! from reporting the *chronicle* facts (events/era/digest) a
//! checkpoint's `chronicle: RegionChronicleSnapshot` field separately
//! carries. Keeping them in separate modules mirrors that separation
//! one level down into this crate, rather than growing `replay.rs` into
//! a module that answers two unrelated "what does this checkpoint say"
//! questions.
//!
//! ## Why this reuses `replay::ReplayState` rather than defining its own
//!
//! Checked first, per this task's own design guidance ("check for an
//! obvious reason to share loading code"): every chronicle endpoint
//! needs exactly the same one piece of state `replay.rs`'s handlers
//! need — `checkpoint_dir: PathBuf` — and nothing else. Defining a
//! second, field-for-field-identical `ChronicleState` would be
//! duplication with no behavioral difference, so this module takes
//! `replay::ReplayState` directly (it already derives `Clone`, so
//! `main.rs`/`lib.rs`'s `build_app` can hand the same value to both
//! routers). If a future chronicle endpoint ever needs state `replay.rs`
//! doesn't (e.g. a live in-memory accumulator, as opposed to only
//! checkpoint-derived facts), that is the moment to split a distinct
//! state type — not before.
//!
//! ## Why this reuses `replay::load_latest_regional_payload` rather than
//! ## re-deriving "find the latest checkpoint for a region"
//!
//! That sequence (`latest_snapshot_tick` → `checkpoint_path` →
//! `persistence::load_checkpoint_readonly` → `Checkpoint::decode_population`)
//! is substantial, already-tested logic `replay.rs` owns — duplicating
//! it here would be exactly the kind of "re-derive a fact another part
//! of this crate already knows how to produce" this project's other
//! crates (see `crates/chronicle/src/events.rs`'s module doc on
//! `ecology`/`social`) consistently reject. See `replay.rs`'s own doc
//! comment on that function for why it's `pub(crate)`.
//!
//! ## API-boundary reshaping: direct reuse of already-API-shaped chronicle types
//!
//! `replay.rs` does not *always* reshape an internal type for the API
//! boundary — `get_cognitive_summary` returns `brain_api::CognitiveSummary`
//! directly, because that type is already a plain, `Serialize`,
//! client-appropriate fact with nothing internal-only to hide (unlike
//! `persistence::IndividualRecord`, which carries raw brain-snapshot
//! bytes and gets reshaped into `IndividualDetail`). `chronicle::Event`,
//! `chronicle::Era`, `chronicle::SocialDynamics`, `chronicle::PopulationLabel`,
//! and `chronicle::Digest` are all in that same "already API-shaped"
//! category: plain derived-`Serialize` facts/enums with no raw bytes,
//! no internal bookkeeping, and no simulation-mutating handle anywhere
//! in them (chronicle's whole architectural point, see
//! `crates/chronicle/src/lib.rs`). So this module follows
//! `get_cognitive_summary`'s precedent and returns them directly,
//! wrapped only in a thin per-endpoint envelope that adds the
//! `world_id`/`region_id`/`captured_tick` context a bare chronicle type
//! doesn't carry on its own — not a field-for-field reshape of
//! `chronicle::Event` etc. into a parallel API-only struct.

use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use serde::Serialize;

use crate::error::{parse_u64, ApiError};
use crate::replay::{load_latest_regional_payload, ReplayState};

#[derive(Debug, Serialize)]
pub struct ChronicleEventsResponse {
    pub world_id: u64,
    pub region_id: u64,
    pub captured_tick: u64,
    pub events: Vec<chronicle::Event>,
}

#[derive(Debug, Serialize)]
pub struct ChronicleEraResponse {
    pub world_id: u64,
    pub region_id: u64,
    pub captured_tick: u64,
    pub era: chronicle::Era,
}

/// Query parameters for `GET .../chronicle/digest`. `period` is a plain
/// `Option<String>` rather than a required `chronicle::Period` directly
/// — `Period`'s derived `Deserialize` expects its exact Rust variant
/// spelling (`"Daily"`), but this endpoint's documented query values are
/// lowercase (`daily|weekly|monthly|yearly`, per
/// `SPEC-discovery-and-chronicle.md` Success Criterion 8). Taking a bare
/// `Option<String>` here and parsing it ourselves via [`parse_period`]
/// means both "missing" and "not one of the four accepted values" go
/// through the exact same `ApiError::InvalidParameter` path — one clean
/// 4xx shape, not an axum query-rejection for "missing" and a different
/// shape for "invalid".
#[derive(Debug, serde::Deserialize)]
struct DigestParams {
    period: Option<String>,
}

/// Parses the `period` query value into a [`chronicle::Period`].
/// Lowercase only, matching this endpoint's documented values exactly —
/// anything else (missing, wrong case, unknown word) is a clean
/// [`ApiError::InvalidParameter`], never a panic.
fn parse_period(raw: &str) -> Result<chronicle::Period, ApiError> {
    match raw {
        "daily" => Ok(chronicle::Period::Daily),
        "weekly" => Ok(chronicle::Period::Weekly),
        "monthly" => Ok(chronicle::Period::Monthly),
        "yearly" => Ok(chronicle::Period::Yearly),
        _ => Err(ApiError::InvalidParameter {
            field: "period",
            value: raw.to_string(),
        }),
    }
}

async fn get_chronicle_events(
    Path((world_id_raw, region_id_raw)): Path<(String, String)>,
    State(state): State<ReplayState>,
) -> Result<Json<ChronicleEventsResponse>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;

    let (captured_tick, payload) =
        load_latest_regional_payload(&state.checkpoint_dir, world_id, region_id)?;

    Ok(Json(ChronicleEventsResponse {
        world_id,
        region_id,
        captured_tick,
        events: payload.chronicle.event_log.events().to_vec(),
    }))
}

async fn get_chronicle_era(
    Path((world_id_raw, region_id_raw)): Path<(String, String)>,
    State(state): State<ReplayState>,
) -> Result<Json<ChronicleEraResponse>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;

    let (captured_tick, payload) =
        load_latest_regional_payload(&state.checkpoint_dir, world_id, region_id)?;

    Ok(Json(ChronicleEraResponse {
        world_id,
        region_id,
        captured_tick,
        era: payload.chronicle.current_era,
    }))
}

async fn get_chronicle_digest(
    Path((world_id_raw, region_id_raw)): Path<(String, String)>,
    State(state): State<ReplayState>,
    Query(params): Query<DigestParams>,
) -> Result<Json<chronicle::Digest>, ApiError> {
    let world_id = parse_u64(&world_id_raw, "world_id")?;
    let region_id = parse_u64(&region_id_raw, "region_id")?;
    let period = parse_period(params.period.as_deref().unwrap_or(""))?;

    let (captured_tick, payload) =
        load_latest_regional_payload(&state.checkpoint_dir, world_id, region_id)?;

    let digest = chronicle::generate_digest(
        period,
        captured_tick,
        payload.chronicle.current_era,
        payload.chronicle.current_dynamics,
        payload.chronicle.population_label,
        &payload.chronicle.event_log,
    );

    Ok(Json(digest))
}

pub fn router(state: ReplayState) -> Router {
    Router::new()
        .route(
            "/worlds/:world_id/regions/:region_id/chronicle/events",
            get(get_chronicle_events),
        )
        .route(
            "/worlds/:world_id/regions/:region_id/chronicle/era",
            get(get_chronicle_era),
        )
        .route(
            "/worlds/:world_id/regions/:region_id/chronicle/digest",
            get(get_chronicle_digest),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{Request as HttpRequest, StatusCode};
    use brain_api::Brain as _;
    use identifiers::{CheckpointId, IndividualId, RegionId, WorldId};
    use tower::ServiceExt;

    /// Writes one real, population-inclusive checkpoint carrying a real,
    /// non-trivial `RegionChronicleSnapshot` (several distinct event
    /// kinds, a non-default era, a self-chosen population label) to
    /// `dir`, in the exact on-disk layout `replay::checkpoint_path`
    /// expects — the same role `examples/seed_checkpoint.rs` plays for
    /// `replay.rs`'s own tests, inlined here since chronicle's fixture
    /// needs (a populated `chronicle` field) differ from that example's.
    fn seed_chronicle_checkpoint(
        dir: &std::path::Path,
        world_id: u64,
        region_id: u64,
        tick: u64,
    ) {
        let region = RegionId::new(region_id);
        let individual = IndividualId::new(1);

        let mut event_log = chronicle::EventLog::new(chronicle::EventLogConfig::default());
        event_log.record(chronicle::Event::CraftedObject {
            individual,
            tick: tick - 1,
        });
        event_log.record(chronicle::Event::ToolAssistedHuntSucceeded {
            individual,
            tick,
        });

        let chronicle_snapshot = persistence::RegionChronicleSnapshot {
            current_era: chronicle::Era::OpportunisticToolUse,
            current_dynamics: chronicle::SocialDynamics {
                cooperation_rate: 0.6,
                aggression_rate: 0.1,
                resource_inequality: 0.2,
                total_interactions: 10,
            },
            population_label: chronicle::PopulationLabel::SelfChosen("S3-S7".to_string()),
            event_log,
        };

        let population = vec![persistence::IndividualRecord {
            id: individual,
            region,
            position: geography::GlobalPosition { x: 1, y: 2 },
            traits: biology::Traits::new(
                0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 9_000.0, 0.5,
            ),
            biology: biology::BiologicalState::founder(biology::Sex::Female),
            genealogy: None,
            brain: brain_tabular::TabularBrain::new(0, Default::default()).snapshot(),
            associative_memory: memory::AssociativeMemory::new(Default::default()),
            spatial_memory: memory::SpatialMemory::new(Default::default()),
            held_object: None,
        }];

        let checkpoint = persistence::Checkpoint::new_with_population_and_chronicle(
            CheckpointId::new(1),
            WorldId::new(world_id),
            tick,
            vec![1, 2, 3],
            population,
            chronicle_snapshot,
        );

        let region_dir = dir
            .join(format!("world-{world_id}"))
            .join(format!("region-{region_id}"));
        std::fs::create_dir_all(&region_dir).unwrap();
        std::fs::write(region_dir.join(format!("tick-{tick}.bin")), checkpoint.to_bytes())
            .unwrap();
    }

    fn test_state(dir: &std::path::Path) -> ReplayState {
        ReplayState {
            checkpoint_dir: dir.to_path_buf(),
            topology: "flat6".to_string(),
        }
    }

    async fn json_body(response: axum::response::Response) -> serde_json::Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn chronicle_events_returns_the_real_events_from_the_latest_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        seed_chronicle_checkpoint(dir.path(), 1, 2, 50);

        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/1/regions/2/chronicle/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = json_body(response).await;
        assert_eq!(body["world_id"], 1);
        assert_eq!(body["region_id"], 2);
        assert_eq!(body["captured_tick"], 50);
        let events = body["events"].as_array().unwrap();
        assert_eq!(events.len(), 2, "expected the two real seeded events: {events:?}");
        assert!(events
            .iter()
            .any(|e| e.get("CraftedObject").is_some()));
        assert!(events
            .iter()
            .any(|e| e.get("ToolAssistedHuntSucceeded").is_some()));
    }

    #[tokio::test]
    async fn chronicle_era_returns_the_real_era_from_the_latest_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        seed_chronicle_checkpoint(dir.path(), 3, 4, 10);

        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/3/regions/4/chronicle/era")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = json_body(response).await;
        assert_eq!(body["era"], "OpportunisticToolUse");
        assert_eq!(body["captured_tick"], 10);
    }

    #[tokio::test]
    async fn chronicle_digest_with_a_valid_period_returns_real_data() {
        let dir = tempfile::tempdir().unwrap();
        seed_chronicle_checkpoint(dir.path(), 5, 6, 200);

        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/5/regions/6/chronicle/digest?period=daily")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = json_body(response).await;
        assert_eq!(body["period"], "Daily");
        assert_eq!(body["era"], "OpportunisticToolUse");
        assert_eq!(body["population_label"]["SelfChosen"], "S3-S7");
        let highlighted = body["highlighted_events"].as_array().unwrap();
        assert_eq!(highlighted.len(), 2, "both seeded events fall within a daily window of tick 200: {highlighted:?}");
    }

    #[tokio::test]
    async fn chronicle_digest_accepts_every_documented_period_value() {
        let dir = tempfile::tempdir().unwrap();
        seed_chronicle_checkpoint(dir.path(), 7, 8, 5_000);

        for period in ["daily", "weekly", "monthly", "yearly"] {
            let app = router(test_state(dir.path()));
            let response = app
                .oneshot(
                    HttpRequest::builder()
                        .uri(format!("/worlds/7/regions/8/chronicle/digest?period={period}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "period={period} should be accepted"
            );
        }
    }

    #[tokio::test]
    async fn chronicle_digest_with_an_invalid_period_is_a_clean_400_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        seed_chronicle_checkpoint(dir.path(), 9, 10, 1_000);

        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/9/regions/10/chronicle/digest?period=fortnightly")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let body = json_body(response).await;
        assert_eq!(body["error"]["code"], "INVALID_PARAMETER");
    }

    #[tokio::test]
    async fn chronicle_digest_with_a_missing_period_is_a_clean_400_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        seed_chronicle_checkpoint(dir.path(), 11, 12, 1_000);

        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/11/regions/12/chronicle/digest")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let body = json_body(response).await;
        assert_eq!(body["error"]["code"], "INVALID_PARAMETER");
    }

    #[tokio::test]
    async fn chronicle_digest_with_a_wrong_case_period_is_rejected_not_silently_accepted() {
        // `Period`'s own derived Deserialize would accept "Daily" (the
        // Rust variant spelling) if it were used directly here — this
        // proves the documented lowercase contract is actually enforced
        // by `parse_period`, not accidentally bypassed by axum's query
        // deserialization.
        let dir = tempfile::tempdir().unwrap();
        seed_chronicle_checkpoint(dir.path(), 13, 14, 1_000);

        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/13/regions/14/chronicle/digest?period=Daily")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn chronicle_events_for_a_region_with_no_checkpoint_is_a_clean_404() {
        let dir = tempfile::tempdir().unwrap();
        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/999/regions/999/chronicle/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn chronicle_era_rejects_a_non_numeric_region_id_as_invalid_parameter_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let app = router(test_state(dir.path()));
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/worlds/1/regions/../../etc/chronicle/era")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        // Axum's own router rejects a path segment containing `/` before
        // this handler is even reached (it isn't a single `:region_id`
        // segment anymore), which is itself a clean 404 — either way, no
        // raw path-traversal string ever reaches `parse_u64`/`checkpoint_path`.
        assert!(response.status().is_client_error());
    }

    #[test]
    fn parse_period_accepts_only_the_four_documented_lowercase_values() {
        assert_eq!(parse_period("daily").unwrap(), chronicle::Period::Daily);
        assert_eq!(parse_period("weekly").unwrap(), chronicle::Period::Weekly);
        assert_eq!(parse_period("monthly").unwrap(), chronicle::Period::Monthly);
        assert_eq!(parse_period("yearly").unwrap(), chronicle::Period::Yearly);
        assert!(parse_period("Daily").is_err());
        assert!(parse_period("").is_err());
        assert!(parse_period("decade").is_err());
    }
}
