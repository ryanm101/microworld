//! Chronicle: the read-only observability layer
//! (`SPEC-discovery-and-chronicle.md`, "Chronicle (observability
//! layer)"). Watches simulation/social state for population-level
//! milestones, classifies the population's era and social dynamics,
//! and narrates/digests it into a periodic "newspaper." It changes
//! nothing — see the invariant below, which is the single most
//! important property of this crate.
//!
//! ## Architectural invariant
//!
//! **Chronicle can read simulation state; it can never write it.** No
//! detected milestone, era, name, or Observer narration may gate,
//! unlock, or influence any simulation mechanic, brain reward, or
//! action legality (`SPEC-discovery-and-chronicle.md` Boundaries,
//! "Never: let chronicle output affect...").
//!
//! Rust cannot assert "no function in this crate takes `&mut` to a
//! simulation-state type" at compile time across a crate boundary, so
//! this is enforced two ways instead:
//!
//! 1. **Dependency restraint (the load-bearing guarantee through
//!    D2.1; now a *partial* guarantee, see below).** Through Task
//!    D2.1, `crates/chronicle` depended on nothing but `identifiers`/
//!    `serde`, so it could not even *name* a simulation-state type,
//!    let alone take `&mut` to one. Task D2.2 added a real,
//!    deliberate dependency on `biology` — real event detection
//!    (`events.rs`) needs `&biology::BiologicalState` and
//!    `&biology::Traits::lifespan_ticks` to infer `DeathCause`
//!    honestly (see that file's module doc), and reusing the real
//!    getters is more honest than chronicle inventing a parallel copy
//!    of the same fields. `crates/chronicle` still does **not** depend
//!    on `simulation-core`, `region-node`, or `consensus` — see
//!    `Cargo.toml` — because those own/mutate live simulation state (or
//!    infrastructure consensus) rather than merely define data types
//!    chronicle reads by `&`; that remaining restriction is still
//!    load-bearing for them. For `biology` specifically, the dependency
//!    restraint alone no longer proves the invariant (this crate *can*
//!    now name `BiologicalState`) — point 2's checklist is what
//!    actually carries the weight from here on.
//! 2. **Code-review checklist (load-bearing from D2.2 onward, now that
//!    this crate depends on `biology`, which defines a real
//!    simulation-state type).** Before merging any change to
//!    `crates/chronicle`:
//!    - [ ] Every `pub fn` in this crate takes simulation-state
//!      parameters by `&`, never `&mut`, and never an owned mutable
//!      handle back into a simulation type (`RegionPopulation`,
//!      `BiologicalState`, `SimIndividual`, etc). (`events.rs`'s
//!      `IndividualSnapshot` holds `BiologicalState` *by value*, which
//!      is fine — it's `Copy` and owned by the snapshot, not a mutable
//!      handle back into a caller's live individual.)
//!    - [ ] No `pub fn` in this crate returns a `&mut` or owned mutable
//!      handle into caller-held simulation state.
//!    - [ ] No chronicle output (`Event`, era, population name,
//!      Observer narration) is read back by any simulation-layer crate
//!      (`biology`, `motor`, `brain-*`, `reproduction`, `region-node`'s
//!      tick loop) to influence behavior.
//!
//! The `architectural_tests` module below now checks the *narrower but
//! still real* claim: that this crate's dependency set stays within
//! the documented, deliberately-chosen list (`identifiers`, `biology`,
//! `serde`) and never grows to include `simulation-core`,
//! `region-node`, or `consensus` — by inspecting this crate's own
//! `Cargo.toml` at build time rather than merely asserting it in prose.
//! It is no longer a *complete* proof of the invariant on its own (see
//! point 1 above) — the checklist is what closes the gap.
//!
//! **Task D3.1 (`SustainableHarvestObserved` detection) deliberately
//! added no dependency on `ecology`.** It was the obvious candidate —
//! the pattern being detected ("the same individual returning to the
//! same patch repeatedly without ever driving it to exactly zero") is
//! physically about `ecology::ForagingGrid`/`ResourcePool` state — but
//! investigating `crates/ecology/src/foraging.rs` directly showed the
//! caller invoking `ForagingGrid::consume_at_with_kind(x, y, amount)`
//! already knows which `IndividualId` is harvesting (it supplies `x`/
//! `y` itself) and can derive whether that visit drove the patch to
//! exactly zero from that function's own real, already-tested
//! `ResourcePool::consume` semantics — ecology never needs to echo
//! "who harvested" back to a caller that already knew. So `events.rs`'s
//! `PatchId`/`HarvestVisit`/`SustainableHarvestTracker` are plain,
//! chronicle-owned shapes with zero names borrowed from `ecology` (see
//! `events.rs`'s "Sustainable-harvest detection (Task D3.1)" module doc
//! section for the full reasoning) — the dependency list below is
//! unchanged by this task, which is itself mechanical evidence the
//! claim holds.

mod character;
mod digest;
mod era;
mod events;
mod leadership;
mod narrator;
mod naming;

pub use events::{
    detect_events, infer_death_cause, DeathCause, Event, EventLog, EventLogConfig,
    HarvestVisit, IndividualSnapshot, LeadershipChangeReason, PatchId, SustainableHarvestTracker,
    SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD, SUSTAINABLE_HARVEST_VISIT_THRESHOLD,
};
pub use era::{
    classify_tool_use_fraction, Era, EraWindowConfig, ResourceUsageFact, ResourceUsageWindow,
    ERA_WINDOW_CAPACITY, REGULAR_TOOL_USE_FRACTION_THRESHOLD,
};
pub use character::{measure_social_dynamics, InteractionCounts, SocialDynamics};
pub use leadership::{
    ImitationFact, LeadershipWindow, LeadershipWindowConfig, LEADERSHIP_WINDOW_CAPACITY,
};
pub use digest::{
    generate_digest, Digest, Period, DAILY_TICKS, MONTHLY_TICKS, WEEKLY_TICKS, YEARLY_TICKS,
};
pub use naming::{
    population_label, PopulationLabel, SelfNamingWindow, SelfNamingWindowConfig,
    SignalAssociationFact, SELF_CHOSEN_NAME_SIGNAL_COUNT,
    SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD, SELF_NAMING_MINIMUM_INDEPENDENT_INDIVIDUALS,
    SELF_NAMING_WINDOW_CAPACITY,
};
pub use narrator::{
    narrate, narrate_dynamics, narrate_era, narrate_events, Narration,
    AGGRESSION_COMMON_THRESHOLD, COOPERATION_COMMON_THRESHOLD, NO_NOTABLE_EVENTS_SENTENCE,
    STRATIFIED_INEQUALITY_THRESHOLD,
};

#[cfg(test)]
mod architectural_tests {
    //! The architectural constraint test required by Task D2.1,
    //! written before any detection logic exists (there is none yet —
    //! see `events.rs`'s module doc comment). Since this crate takes
    //! zero dependency on any simulation-state-defining crate (see
    //! `Cargo.toml` and this file's "Architectural invariant" section),
    //! the strongest concrete check available right now is exactly
    //! that: assert the dependency restraint holds, by inspecting this
    //! crate's own compiled dependency set at build time via `Cargo.toml`
    //! parsing, rather than merely asserting it in prose.

    /// Parses the actual declared dependency names out of
    /// `crates/chronicle/Cargo.toml`'s `[dependencies]` table,
    /// deliberately excluding comment lines — a check against this
    /// crate's prose explaining *why* a dependency is forbidden would
    /// otherwise trip on the forbidden crate's name appearing in that
    /// very explanation.
    fn declared_dependencies() -> Vec<&'static str> {
        let manifest = include_str!("../Cargo.toml");
        let dependencies_section = manifest
            .split("[dependencies]")
            .nth(1)
            .expect("Cargo.toml must have a [dependencies] section");
        dependencies_section
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once(['=', ' ']).map(|(name, _)| name.trim()))
            .collect()
    }

    #[test]
    fn chronicle_cargo_toml_does_not_depend_on_any_simulation_owning_crate() {
        // `biology` is deliberately *not* in this list as of Task
        // D2.2 — see lib.rs's "Architectural invariant" section point
        // 1. `simulation-core`/`region-node`/`consensus` remain forbidden
        // because they own/mutate live simulation state or infrastructure
        // consensus, not merely define data types chronicle reads by `&`.
        // `openraft` is added by Task D4.3 (`narrator.rs`'s Observer) for
        // the identical reason, one layer lower: even a hypothetical
        // future dependency on the underlying Raft library directly,
        // bypassing `crates/consensus` itself, would still be reaching
        // for node/term election as a stand-in for population
        // leadership — see `narrator.rs`'s module doc.
        let declared = declared_dependencies();
        for forbidden in ["simulation-core", "region-node", "consensus", "openraft"] {
            assert!(
                !declared.contains(&forbidden),
                "crates/chronicle/Cargo.toml must not depend on `{forbidden}` — \
                 chronicle may only ever read simulation state, and the absence \
                 of this dependency is part of what makes that checkable \
                 mechanically (see lib.rs's \"Architectural invariant\" section)"
            );
        }
    }

    #[test]
    fn chronicle_depends_only_on_the_documented_minimal_crates() {
        // `identifiers` for IndividualId/RegionId, `biology` for
        // `&BiologicalState`/`&Traits::lifespan_ticks` (Task D2.2's
        // real, deliberate addition — see `events.rs`'s module doc),
        // and `serde` for (de)serializing Event/EventLog are the only
        // dependencies this crate authorizes. If this list ever needs
        // to grow further, it must grow deliberately and this test
        // updated in the same change, not silently.
        let declared = declared_dependencies();
        let mut sorted = declared.clone();
        sorted.sort_unstable();
        assert_eq!(
            sorted,
            vec!["biology", "identifiers", "serde"],
            "unexpected dependency set in crates/chronicle/Cargo.toml: {declared:?}"
        );
    }
}
