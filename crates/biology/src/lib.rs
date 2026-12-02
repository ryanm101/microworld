//! Individual biological state: bounded vitals, inherited traits, and
//! permanent death.
//!
//! Every mutating method on [`BiologicalState`] is guarded: once an
//! individual is dead, no further update is accepted. This isn't just
//! documentation — [`DeadIndividualError`] is returned, and callers that
//! ignore it will find the state genuinely unchanged.
//!
//! Hunger/energy reaching an extreme does not *directly* kill —
//! [`metabolism::apply_metabolic_consequences`] is the explicit
//! translation of sustained starvation/exhaustion into health damage,
//! which does. Callers running a tick loop should call it once per
//! tick per individual; see `docs/mechanics/biology.md`. `temperature`
//! reaching an extreme is architecturally identical:
//! [`thermal::apply_thermal_consequences`] is the same translation for
//! sustained hypothermia/hyperthermia, mirroring `metabolism`'s exact
//! curve shape (see that module's doc comment).

mod appearance;
mod cognitive_cost;
mod founders;
mod metabolism;
mod processing;
mod reward;
mod thermal;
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
}

impl BiologicalState {
    /// A healthy newborn/founder: full health and energy, no hunger,
    /// thirst, or pain, body temperature at its ideal midpoint.
    pub fn founder(sex: Sex) -> Self {
        Self {
            age_ticks: 0.0,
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

    pub fn adjust_energy(&mut self, delta: f32) -> Result<(), DeadIndividualError> {
        self.guard()?;
        self.energy = (self.energy + delta).clamp(0.0, 1.0);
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
