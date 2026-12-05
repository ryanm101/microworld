//! Individual biological state: bounded vitals, inherited traits, and
//! permanent death.
//!
//! Every mutating method on [`BiologicalState`] is guarded: once an
//! individual is dead, no further update is accepted. This isn't just
//! documentation — [`DeadIndividualError`] is returned, and callers that
//! ignore it will find the state genuinely unchanged.
//!
//! Hunger reaching an extreme does not *directly* kill —
//! [`metabolism::apply_metabolic_consequences`] is the explicit
//! translation of sustained hunger into a shrinking
//! [`BiologicalState::energy_capacity`] ceiling (SPEC-energy-and-
//! nutrition.md's two-tier model), and *that* reaching exactly `0.0` is
//! what kills, via [`BiologicalState::adjust_energy_capacity`]'s own
//! direct death trigger — not a flat per-tick health drain the way
//! `health` reaching zero from `Injury`/`Predation` is. `energy`
//! (current stamina, bounded by `energy_capacity`) and momentary
//! exhaustion no longer have any direct killing power at all: `Rest`
//! always eventually restores `energy` back up to whatever ceiling
//! `energy_capacity` currently allows (see
//! `simulation_core::apply_tick_biology`'s Rest-restoration step), so
//! the only way `energy` winding down to near-zero becomes fatal is
//! indirectly, through `energy_capacity` having already collapsed.
//! Callers running a tick loop should call `apply_metabolic_
//! consequences` once per tick per individual; see
//! `docs/mechanics/biology.md`. `temperature` reaching an extreme is
//! architecturally identical in spirit (still a direct `health` drain,
//! unaffected by this change):
//! [`thermal::apply_thermal_consequences`] is the same translation for
//! sustained hypothermia/hyperthermia, mirroring `metabolism`'s curve
//! shape (see that module's doc comment).

mod appearance;
mod cognitive_cost;
mod founders;
mod metabolism;
mod processing;
mod reward;
mod thermal;
mod thirst;
mod traits;

pub use appearance::{derive_appearance_signature, AppearanceSignature, APPEARANCE_SIGNATURE_DIM};
pub use cognitive_cost::{
    apply_cognitive_energy_cost, cognitive_energy_cost, CognitiveEnergyCostConfig,
};
pub use founders::{generate_founders, generate_founders_with, Founder};
pub use metabolism::{apply_metabolic_consequences, DeficitCurve, MetabolicConfig};
pub use processing::apply_processing_cost;
pub use reward::{calculate_reward, BiologicalDelta, RewardWeights, REWARD_MODEL_VERSION};
pub use thermal::{apply_thermal_consequences, ThermalConfig};
pub use thirst::{apply_thirst_consequences, ThirstConfig};
pub use traits::{LifespanRange, Traits};

/// An individual's biological sex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Sex {
    Female,
    Male,
}

/// Returned by any mutating method once an individual has died.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("individual is dead and cannot be updated further")]
pub struct DeadIndividualError;

/// Bounded biological state. Every 0.0..=1.0 field is clamped on every
/// write; `age_ticks` only ever increases.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BiologicalState {
    age_ticks: f32,
    sex: Sex,
    health: f32,
    hunger: f32,
    thirst: f32,
    energy: f32,
    temperature: f32,
    pain: f32,
    /// Positive reinforcement, symmetric to `pain`. Like `pain`, this
    /// has no built-in decay — it's purely caller-managed (consistent
    /// with `pain`'s existing precedent: nothing in this crate reduces
    /// pain automatically either). A tick loop that wants pleasure to
    /// fade over time must call `adjust_pleasure` with a negative delta
    /// itself; see `docs/mechanics/biology.md`.
    pleasure: f32,
    pregnant: bool,
    alive: bool,
    /// Resources this individual is physically carrying (e.g. a
    /// gathered quantity awaiting voluntary transfer to another
    /// individual, per SPEC-communication-social.md §27/C3.1). Unlike
    /// the vitals above, this is a quantity, not a normalized 0..=1
    /// value, so it has no upper clamp — only a floor at zero (can't
    /// carry a negative amount).
    ///
    /// Note: unlike the checkpoint-level `schema_version` discriminator
    /// `persistence` uses for backward compatibility (see B4.4), adding
    /// a field here changes this struct's `postcard` binary layout with
    /// no graceful fallback — `#[serde(default)]` does NOT help, since
    /// postcard is non-self-describing and can't detect/skip a missing
    /// trailing field (confirmed by test, not assumed). A checkpoint
    /// containing serialized population data from before this field
    /// existed would fail to deserialize. No such checkpoints exist yet
    /// in this project; if that changes, bump `persistence`'s
    /// `schema_version` the same way B4.4 did for the outer wrapper.
    carried_resources: f32,
    /// SPEC-energy-and-nutrition.md's food-governed ceiling on
    /// [`energy`](Self::energy): `0.0..=1.0`, `1.0` for a founder/
    /// newborn. Unlike `energy` (stamina — drained by activity, restored
    /// by `Rest`), this is governed by *food*: it depletes slowly on
    /// sustained hunger (see `metabolism::apply_metabolic_consequences`)
    /// and is restored by a successful `Ingest`, never by `Rest`.
    /// `energy` is clamped to `min(energy, energy_capacity)` on every
    /// write to either field (see [`adjust_energy`](Self::adjust_energy)/
    /// [`adjust_energy_capacity`](Self::adjust_energy_capacity)), so
    /// current energy can never exceed the real nutritional ceiling.
    /// Reaching exactly `0.0` is **fatal**, on that exact tick, the
    /// instant it happens — unlike `health`, which many independent
    /// mechanisms can drive to zero, this field has exactly one cause
    /// (sustained starvation), which is what makes
    /// `chronicle::infer_death_cause`'s `DeathCause::Starvation`
    /// unambiguous under this model (see that function's doc comment).
    ///
    /// Added after `carried_resources` under the same additive-field
    /// discipline that field's own doc comment describes — but this
    /// time real pre-existing checkpoints DO exist, so
    /// `persistence::checkpoint` actually exercises the versioned-
    /// fallback path this field's doc comment warns about, rather than
    /// just documenting the risk. See that crate's `BiologicalStateV1`
    /// shim and [`BiologicalState::from_checkpoint_fields`] for the
    /// real fallback-decode reconstruction path.
    energy_capacity: f32,
}

impl BiologicalState {
    /// A healthy newborn/founder at age zero: full health and energy,
    /// no hunger, thirst, or pain, body temperature at its ideal
    /// midpoint. Used both for a real newborn (genuinely age zero) and,
    /// historically, for a founder — see [`founder_with_age`]
    /// (Self::founder_with_age) for the real founder path, which starts
    /// at a realistic founding-adult age instead of zero under the
    /// human-scale timeline (`reproduction::FertilityConfig`'s gestation/
    /// maturity, `LifespanRange::default()`'s lifespan). Kept as the
    /// zero-arg entry point rather than migrating every existing call
    /// site (dozens, across tests unrelated to age realism) to the new
    /// one.
    pub fn founder(sex: Sex) -> Self {
        Self::founder_with_age(sex, 0.0)
    }

    /// Same as [`founder`](Self::founder), but at an explicit starting
    /// age — the real path `biology::founders::generate_founders_with_ages`
    /// uses to start a founding population as realistic adults (not
    /// newborns), since under a human-scale lifespan/maturity model a
    /// population that started every founder at age zero couldn't
    /// reproduce at all until `FertilityConfig::min_reproductive_age_ticks`
    /// had elapsed in-simulation — a real, avoidable dead zone, not a
    /// property of real founding populations.
    pub fn founder_with_age(sex: Sex, age_ticks: f32) -> Self {
        Self {
            age_ticks,
            sex,
            health: 1.0,
            hunger: 0.0,
            thirst: 0.0,
            energy: 1.0,
            temperature: 0.5,
            pain: 0.0,
            pleasure: 0.0,
            pregnant: false,
            alive: true,
            carried_resources: 0.0,
            energy_capacity: 1.0,
        }
    }

    /// Reconstructs a `BiologicalState` from its exact stored field
    /// values, bypassing every mutator's dead-individual guard.
    ///
    /// This is the one honest way to restore a checkpointed individual's
    /// exact vitals — including a retained corpse (`alive == false`) —
    /// which the public mutator API structurally cannot do: every
    /// mutator refuses to touch a dead individual by design (see this
    /// module's doc comment), so replaying a dead individual's history
    /// one `adjust_*` call at a time is not an option once the first
    /// call sets `alive = false`.
    ///
    /// Used only by `persistence`'s backward-compatible checkpoint
    /// decoding: a checkpoint written before `energy_capacity` existed
    /// decodes its biological state as a separate, frozen
    /// `BiologicalStateV1` shim (see that crate's `checkpoint` module),
    /// then calls this to rebuild today's `BiologicalState` from the
    /// shim's already-decoded field values plus an honest default for
    /// the one field that genuinely didn't exist yet
    /// (`energy_capacity: 1.0` — see that call site's own doc comment
    /// for why `1.0`, not `0.0` or the live `energy` value, is the
    /// honest default). Ordinary current-shape (de)serialization never
    /// calls this — `#[derive(Deserialize)]` already handles that case
    /// directly.
    #[allow(clippy::too_many_arguments)]
    pub fn from_checkpoint_fields(
        age_ticks: f32,
        sex: Sex,
        health: f32,
        hunger: f32,
        thirst: f32,
        energy: f32,
        temperature: f32,
        pain: f32,
        pleasure: f32,
        pregnant: bool,
        alive: bool,
        carried_resources: f32,
        energy_capacity: f32,
    ) -> Self {
        Self {
            age_ticks,
            sex,
            health,
            hunger,
            thirst,
            energy: energy.min(energy_capacity),
            temperature,
            pain,
            pleasure,
            pregnant,
            alive,
            carried_resources,
            energy_capacity,
        }
    }

    pub fn is_alive(&self) -> bool {
        self.alive
    }

    pub fn sex(&self) -> Sex {
        self.sex
    }

    pub fn age_ticks(&self) -> f32 {
        self.age_ticks
    }

    pub fn health(&self) -> f32 {
        self.health
    }

    pub fn hunger(&self) -> f32 {
        self.hunger
    }

    pub fn thirst(&self) -> f32 {
        self.thirst
    }

    pub fn energy(&self) -> f32 {
        self.energy
    }

    pub fn temperature(&self) -> f32 {
        self.temperature
    }

    pub fn pain(&self) -> f32 {
        self.pain
    }

    pub fn pleasure(&self) -> f32 {
        self.pleasure
    }

    pub fn is_pregnant(&self) -> bool {
        self.pregnant
    }

    pub fn carried_resources(&self) -> f32 {
        self.carried_resources
    }

    pub fn energy_capacity(&self) -> f32 {
        self.energy_capacity
    }

    fn guard(&self) -> Result<(), DeadIndividualError> {
        if self.alive {
            Ok(())
        } else {
            Err(DeadIndividualError)
        }
    }

    pub fn adjust_health(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.health = (self.health + delta).clamp(0.0, 1.0);
        if self.health <= 0.0 {
            self.alive = false;
        }
        Ok(())
    }

    pub fn adjust_hunger(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.hunger = (self.hunger + delta).clamp(0.0, 1.0);
        Ok(())
    }

    pub fn adjust_thirst(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.thirst = (self.thirst + delta).clamp(0.0, 1.0);
        Ok(())
    }

    /// `energy` ("current" stamina) is bounded above by
    /// [`energy_capacity`](Self::energy_capacity) — the food-governed
    /// ceiling, not a flat `1.0` — per SPEC-energy-and-nutrition.md:
    /// resting/activity can move `energy` anywhere within
    /// `0.0..=energy_capacity`, but can never push it past whatever the
    /// individual's real nutritional ceiling currently allows, even a
    /// large positive delta (e.g. a generous `Rest`) given to an
    /// individual whose capacity has already shrunk from starvation.
    pub fn adjust_energy(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.energy = (self.energy + delta).clamp(0.0, self.energy_capacity);
        Ok(())
    }

    /// Adjust the food-governed `energy_capacity` ceiling itself (see
    /// that field's doc comment) — distinct from
    /// [`adjust_energy`](Self::adjust_energy), which only ever moves
    /// *current* energy within whatever ceiling already exists. Only
    /// `metabolism::apply_metabolic_consequences` (depletion, from
    /// sustained hunger) and a successful `Ingest` (restoration) call
    /// this — `Rest` must never call it, per the spec's explicit "Never"
    /// clause (conflating the two would silently resurrect the exact
    /// starvation/exhaustion-ambiguity this model exists to remove).
    ///
    /// Re-clamps `energy` down to the new ceiling immediately
    /// (`energy.min(energy_capacity)`) — a ceiling that just shrank
    /// below the individual's current energy must take effect
    /// immediately, not lazily on the next unrelated `energy` write.
    ///
    /// Reaching exactly `0.0` kills the individual on this exact call —
    /// see [`energy_capacity`](Self::energy_capacity)'s doc comment for
    /// why this is deliberately a direct, second "reaching zero is
    /// fatal" trigger alongside `health`'s, not something layered on top
    /// of the `health` pathway.
    pub fn adjust_energy_capacity(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.energy_capacity = (self.energy_capacity + delta).clamp(0.0, 1.0);
        self.energy = self.energy.min(self.energy_capacity);
        if self.energy_capacity <= 0.0 {
            self.alive = false;
        }
        Ok(())
    }

    pub fn adjust_temperature(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.temperature = (self.temperature + delta).clamp(0.0, 1.0);
        Ok(())
    }

    pub fn adjust_pain(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.pain = (self.pain + delta).clamp(0.0, 1.0);
        Ok(())
    }

    pub fn adjust_pleasure(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.pleasure = (self.pleasure + delta).clamp(0.0, 1.0);
        Ok(())
    }

    pub fn set_pregnant(&mut self, pregnant: bool) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.pregnant = pregnant;
        Ok(())
    }

    /// Adjust carried resources by `delta` (positive to gather/receive,
    /// negative to consume/give). Floored at zero — never negative,
    /// and uncapped above (a quantity, not a normalized vital).
    pub fn adjust_carried_resources(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.carried_resources = (self.carried_resources + delta).max(0.0);
        Ok(())
    }

    /// Advance age. Also applies death-by-old-age once `age_ticks`
    /// reaches `lifespan_ticks` (an inherited trait, not stored here).
    pub fn advance_age(
        &mut self,
        delta_ticks: f32,
        lifespan_ticks: f32,
    ) -> Result<(), DeadIndividualError> {
        self.guard()?;
        assert!(delta_ticks >= 0.0, "age cannot move backwards");
        self.age_ticks += delta_ticks;
        if self.age_ticks >= lifespan_ticks {
            self.alive = false;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_founder_starts_healthy_with_no_hunger_thirst_or_pain() {
        let state = BiologicalState::founder(Sex::Female);
        assert!(state.is_alive());
        assert_eq!(state.health(), 1.0);
        assert_eq!(state.hunger(), 0.0);
        assert_eq!(state.thirst(), 0.0);
        assert_eq!(state.pain(), 0.0);
        assert_eq!(state.pleasure(), 0.0);
        assert_eq!(state.age_ticks(), 0.0);
        assert!(!state.is_pregnant());
    }

    #[test]
    fn pleasure_never_exceeds_one_even_with_a_huge_positive_delta() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_pleasure(100.0).unwrap();
        assert_eq!(state.pleasure(), 1.0);
    }

    #[test]
    fn pleasure_never_goes_below_zero_even_with_a_huge_negative_delta() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_pleasure(0.3).unwrap();
        state.adjust_pleasure(-100.0).unwrap();
        assert_eq!(state.pleasure(), 0.0);
    }

    #[test]
    fn pleasure_does_not_decay_on_its_own_same_as_pain() {
        // Documents the deliberate symmetry with `pain`: this crate
        // applies no automatic decay to either. A tick loop that wants
        // fading reinforcement must do it explicitly.
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_pleasure(0.4).unwrap();
        for _ in 0..100 {
            // no-op: nothing in this crate should touch pleasure here
        }
        assert_eq!(state.pleasure(), 0.4);
    }

    #[test]
    fn health_never_goes_below_zero_even_with_a_huge_negative_delta() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-100.0).unwrap();
        assert_eq!(state.health(), 0.0);
    }

    #[test]
    fn hunger_never_exceeds_one_even_with_a_huge_positive_delta() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_hunger(100.0).unwrap();
        assert_eq!(state.hunger(), 1.0);
    }

    #[test]
    fn health_reaching_zero_kills_the_individual() {
        let mut state = BiologicalState::founder(Sex::Female);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
    }

    #[test]
    fn reaching_lifespan_kills_the_individual_of_old_age() {
        let mut state = BiologicalState::founder(Sex::Female);
        state.advance_age(1000.0, 1000.0).unwrap();
        assert!(!state.is_alive());
    }

    #[test]
    fn a_dead_individual_rejects_every_further_update_and_state_stays_unchanged() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());

        let hunger_before = state.hunger();
        let result = state.adjust_hunger(0.5);
        assert_eq!(result, Err(DeadIndividualError));
        assert_eq!(
            state.hunger(),
            hunger_before,
            "state must not change when the update is rejected"
        );

        // Every other mutator must reject too, not just the one tested above.
        assert_eq!(state.adjust_thirst(0.1), Err(DeadIndividualError));
        assert_eq!(state.adjust_energy(0.1), Err(DeadIndividualError));
        assert_eq!(state.adjust_temperature(0.1), Err(DeadIndividualError));
        assert_eq!(state.adjust_pain(0.1), Err(DeadIndividualError));
        assert_eq!(state.adjust_pleasure(0.1), Err(DeadIndividualError));
        assert_eq!(state.set_pregnant(true), Err(DeadIndividualError));
        assert_eq!(state.advance_age(1.0, 1000.0), Err(DeadIndividualError));
    }

    #[test]
    fn bounded_fields_stay_in_range_under_many_pseudo_random_deltas() {
        let mut state = BiologicalState::founder(Sex::Female);
        let mut rng: u64 = 0x1234_5678;
        for _ in 0..10_000 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let delta = ((rng >> 40) as f32 / 1_000.0) - 8.0;
            let _ = state.adjust_hunger(delta);
            let _ = state.adjust_thirst(delta);
            let _ = state.adjust_energy(delta);
            let _ = state.adjust_temperature(delta);
            let _ = state.adjust_pain(delta);
            let _ = state.adjust_pleasure(delta);
            if !state.is_alive() {
                break;
            }
            assert!((0.0..=1.0).contains(&state.hunger()));
            assert!((0.0..=1.0).contains(&state.thirst()));
            assert!((0.0..=1.0).contains(&state.energy()));
            assert!((0.0..=1.0).contains(&state.temperature()));
            assert!((0.0..=1.0).contains(&state.pain()));
            assert!((0.0..=1.0).contains(&state.pleasure()));
        }
    }

    #[test]
    fn a_founder_starts_with_no_carried_resources() {
        let state = BiologicalState::founder(Sex::Female);
        assert_eq!(state.carried_resources(), 0.0);
    }

    #[test]
    fn carried_resources_never_goes_negative_even_with_a_huge_negative_delta() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_carried_resources(5.0).unwrap();
        state.adjust_carried_resources(-100.0).unwrap();
        assert_eq!(state.carried_resources(), 0.0);
    }

    #[test]
    fn carried_resources_has_no_upper_clamp_unlike_the_0_to_1_vitals() {
        // Deliberately different from hunger/thirst/etc.: carried
        // resources is a quantity, not a normalized vital, so it must
        // not be clamped to 1.0.
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_carried_resources(50.0).unwrap();
        assert_eq!(state.carried_resources(), 50.0);
    }

    #[test]
    fn a_dead_individual_rejects_carried_resource_updates_too() {
        let mut state = BiologicalState::founder(Sex::Female);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
        assert_eq!(
            state.adjust_carried_resources(1.0),
            Err(DeadIndividualError)
        );
    }

    #[test]
    fn a_founder_starts_with_full_energy_capacity() {
        let state = BiologicalState::founder(Sex::Male);
        assert_eq!(state.energy_capacity(), 1.0);
    }

    #[test]
    fn energy_can_never_exceed_a_reduced_energy_capacity() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_energy_capacity(-0.6).unwrap();
        assert!((state.energy_capacity() - 0.4).abs() < 1e-6);
        assert!(
            (state.energy() - 0.4).abs() < 1e-6,
            "energy must be re-clamped down the instant capacity shrinks below it"
        );

        // A huge positive delta still can't push energy past the
        // now-reduced ceiling.
        state.adjust_energy(100.0).unwrap();
        assert!((state.energy() - 0.4).abs() < 1e-6);
    }

    #[test]
    fn energy_capacity_never_exceeds_one_even_with_a_huge_positive_delta() {
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_energy_capacity(100.0).unwrap();
        assert_eq!(state.energy_capacity(), 1.0);
    }

    #[test]
    fn energy_capacity_reaching_exactly_zero_kills_the_individual() {
        let mut state = BiologicalState::founder(Sex::Female);
        state.adjust_energy_capacity(-1.0).unwrap();
        assert_eq!(state.energy_capacity(), 0.0);
        assert!(
            !state.is_alive(),
            "energy_capacity hitting exactly zero must be fatal, on this exact call"
        );
    }

    #[test]
    fn energy_capacity_above_zero_never_kills_even_when_energy_itself_is_zero() {
        // Decision #2 of SPEC-energy-and-nutrition.md: while capacity is
        // above zero, current energy reaching zero must not itself be
        // fatal — only capacity collapsing to exactly zero is.
        let mut state = BiologicalState::founder(Sex::Male);
        state.adjust_energy_capacity(-0.9).unwrap();
        assert!((state.energy_capacity() - 0.1).abs() < 1e-6);
        state.adjust_energy(-100.0).unwrap();
        assert_eq!(state.energy(), 0.0);
        assert!(
            state.is_alive(),
            "energy at zero, with capacity still above zero, must not be fatal"
        );
    }

    #[test]
    fn a_dead_individual_rejects_energy_capacity_updates_too() {
        let mut state = BiologicalState::founder(Sex::Female);
        state.adjust_health(-1.0).unwrap();
        assert!(!state.is_alive());
        assert_eq!(
            state.adjust_energy_capacity(0.1),
            Err(DeadIndividualError)
        );
    }

    #[test]
    fn from_checkpoint_fields_reconstructs_every_value_exactly() {
        let state = BiologicalState::from_checkpoint_fields(
            42.0, Sex::Female, 0.6, 0.3, 0.2, 0.5, 0.4, 0.1, 0.0, true, false, 7.5, 0.8,
        );
        assert_eq!(state.age_ticks(), 42.0);
        assert_eq!(state.sex(), Sex::Female);
        assert_eq!(state.health(), 0.6);
        assert_eq!(state.hunger(), 0.3);
        assert_eq!(state.thirst(), 0.2);
        assert_eq!(state.energy(), 0.5);
        assert_eq!(state.temperature(), 0.4);
        assert_eq!(state.pain(), 0.1);
        assert_eq!(state.pleasure(), 0.0);
        assert!(state.is_pregnant());
        assert!(!state.is_alive());
        assert_eq!(state.carried_resources(), 7.5);
        assert_eq!(state.energy_capacity(), 0.8);
    }

    #[test]
    fn from_checkpoint_fields_clamps_energy_to_the_given_capacity() {
        // A genuinely malformed/impossible input (energy above
        // capacity) must still come out honest, not silently
        // incoherent — same discipline every other mutator already
        // enforces for this exact invariant.
        let state = BiologicalState::from_checkpoint_fields(
            0.0, Sex::Male, 1.0, 0.0, 0.0, 0.9, 0.5, 0.0, 0.0, false, true, 0.0, 0.4,
        );
        assert_eq!(state.energy(), 0.4);
    }

    #[test]
    fn postcards_non_self_describing_format_cannot_default_a_missing_trailing_field() {
        // Documents a real limitation, not a feature: #[serde(default)]
        // does NOT give postcard backward compatibility the way it
        // would for a self-describing format (JSON, etc.) — postcard
        // has no field names on the wire, so it can't detect "this
        // struct now has one more field than the bytes contain" and
        // fall back to a default. It errors instead. This is why
        // `carried_resources` has no `#[serde(default)]` attribute:
        // keeping it would be misleading about what it actually does.
        #[derive(serde::Serialize)]
        struct OldBiologicalStateShape {
            age_ticks: f32,
            sex: Sex,
            health: f32,
            hunger: f32,
            thirst: f32,
            energy: f32,
            temperature: f32,
            pain: f32,
            pregnant: bool,
            alive: bool,
        }
        let old = OldBiologicalStateShape {
            age_ticks: 10.0,
            sex: Sex::Female,
            health: 1.0,
            hunger: 0.1,
            thirst: 0.1,
            energy: 1.0,
            temperature: 0.5,
            pain: 0.0,
            pregnant: false,
            alive: true,
        };
        let bytes = postcard::to_allocvec(&old).unwrap();
        let result: Result<BiologicalState, _> = postcard::from_bytes(&bytes);
        assert!(
            result.is_err(),
            "if this starts passing, postcard's behavior changed and the \
             doc comment on BiologicalState::carried_resources needs updating"
        );
    }
}
