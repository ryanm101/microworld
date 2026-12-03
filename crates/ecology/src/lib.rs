//! Finite and renewable resource pools: consumption, logistic
//! regeneration, and depletion.
//!
//! Renewable resources regrow via logistic growth
//! (`dN/dt = r*N*(1 - N/capacity)`): a resource driven to exactly zero
//! has no stock left to grow from and so stays at zero forever. That is
//! deliberate — it is what "sustained overconsumption can drive a
//! renewable resource to local depletion" means physically, not a bug
//! to work around.

mod foraging;
pub use foraging::{foraging_kinds_for, ForageSignal, ForagingConfig, ForagingGrid};

mod raw_materials;
pub use raw_materials::{RawMaterialConfig, RawMaterialGrid};

mod fire;
pub use fire::{FireConfig, FireGrid};

mod predators;
pub use predators::{PredatorConfig, PredatorGrid};

/// Resource types (SPEC-survival-learning.md §17.1's list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ResourceKind {
    FreshWater,
    Fruit,
    Roots,
    Seeds,
    Vegetation,
    /// Fuel, not nutrition (SPEC-thermal-and-shelter.md Task T2.1).
    /// Placed via the same `ForagingGrid` placement-probability
    /// machinery every other kind uses (see `foraging_kinds_for`) — no
    /// second placement system — but structurally barred from `Ingest`
    /// via [`is_ingestible`](Self::is_ingestible), which is `false` only
    /// for `Wood`. The real consumer is a future fire-ignition mechanic
    /// (`ecology::FireGrid` / `Manipulate`), not hunger.
    Wood,
    Stone,
    Flint,
    Fish,
    AnimalBiomass,
    /// Already-dead animal matter (SPEC-discovery-and-chronicle.md):
    /// same rich energy/regeneration tier as live `AnimalBiomass`/`Fish`
    /// (see `is_hunted`) but never requires a tool to `Ingest` — see
    /// `requires_tool_to_acquire`, which is deliberately a *different*
    /// predicate from `is_hunted`. Scavenging a corpse never requires
    /// having killed it.
    Carrion,
}

impl ResourceKind {
    /// Finite resources (mineral deposits) never regenerate; everything
    /// else is renewable, though "renewable" never means "unlimited" —
    /// see the module-level logistic-growth note.
    pub fn is_renewable(self) -> bool {
        !matches!(self, ResourceKind::Stone | ResourceKind::Flint)
    }

    /// Whether this kind is animal-origin, rich food: scarcer on most
    /// terrain per `foraging_kinds_for`'s lower weights, but a bigger
    /// and faster-recovering energy payoff once found, versus passive
    /// gathering (plant/water-based — more common, smaller, slower-
    /// recovering payoff). See `ForagingConfig`'s doc comment for how
    /// this pairs with per-kind energy value.
    ///
    /// Deliberately **not** the same predicate as
    /// [`requires_tool_to_acquire`](Self::requires_tool_to_acquire):
    /// `Carrion` is animal-origin rich food (`is_hunted` is `true`) but
    /// never requires a tool (`requires_tool_to_acquire` is `false`) —
    /// conflating the two would make scavenging a corpse require having
    /// killed it, which is physically backwards.
    pub fn is_hunted(self) -> bool {
        matches!(
            self,
            ResourceKind::AnimalBiomass | ResourceKind::Fish | ResourceKind::Carrion
        )
    }

    /// Whether acquiring this kind requires having actually killed live
    /// prey — the real precondition `Ingest`'s tool-gate checks
    /// (SPEC-discovery-and-chronicle.md Success Criterion 2). `true`
    /// only for live `AnimalBiomass`/`Fish`; `false` for `Carrion`
    /// (already dead — scavenging, not hunting) and every gathered
    /// kind (never required a tool in the first place).
    pub fn requires_tool_to_acquire(self) -> bool {
        matches!(self, ResourceKind::AnimalBiomass | ResourceKind::Fish)
    }

    /// Whether this kind can ever be the target of `Ingest` — i.e.
    /// whether it is food/drink at all. `true` for every kind except
    /// `Wood`. This is the real, structural "never food" boundary for
    /// `Wood` (SPEC-thermal-and-shelter.md Task T2.1's design decision):
    /// `Wood` is placed through `ForagingGrid`'s existing placement-
    /// probability machinery, the same as every other `ResourceKind`,
    /// rather than invented as a second, `RawMaterialGrid`-shaped
    /// system — `RawMaterialGrid` holds `materials::MaterialProperties`
    /// objects, not `ResourceKind`s, so `Wood` does not fit that type
    /// shape without an awkward conversion. Keeping `Wood` a normal
    /// `ResourceKind` and gating it here instead is the same discipline
    /// `requires_tool_to_acquire` already uses for the hunting gate:
    /// one predicate, checked by whoever drives `Ingest`
    /// (`simulation_core::apply_tick_biology`, a later wiring task),
    /// not a parallel storage system. `RawMaterialGrid`'s own
    /// structural-separation test proves raw materials can never reach
    /// `Ingest` by type-level unreachability; `Wood` instead proves it
    /// by this predicate always being consulted before any hunger/
    /// energy consequence is applied — see
    /// `wood_is_never_ingestible_while_every_other_kind_is` below.
    pub fn is_ingestible(self) -> bool {
        !matches!(self, ResourceKind::Wood)
    }
}

/// A single resource stock at some location, bounded by `capacity`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ResourcePool {
    pub kind: ResourceKind,
    quantity: f32,
    capacity: f32,
    regeneration_rate: f32,
}

impl ResourcePool {
    pub fn new(kind: ResourceKind, quantity: f32, capacity: f32, regeneration_rate: f32) -> Self {
        assert!(capacity > 0.0, "capacity must be positive");
        assert!(
            regeneration_rate >= 0.0,
            "regeneration rate cannot be negative"
        );
        Self {
            kind,
            quantity: quantity.clamp(0.0, capacity),
            capacity,
            regeneration_rate,
        }
    }

    pub fn quantity(&self) -> f32 {
        self.quantity
    }

    pub fn capacity(&self) -> f32 {
        self.capacity
    }

    /// Consume up to `amount`. Returns the amount actually removed, which
    /// is capped at whatever stock remains — requesting more than is
    /// available never drives quantity negative, it just consumes
    /// everything that's left.
    pub fn consume(&mut self, amount: f32) -> f32 {
        assert!(amount >= 0.0, "cannot consume a negative amount");
        let actual = amount.min(self.quantity);
        self.quantity -= actual;
        actual
    }

    /// Advance one tick of regeneration. A no-op for finite resources,
    /// and a no-op once a renewable resource has reached exactly zero —
    /// see the module doc for why that's the correct depletion behavior.
    pub fn regenerate(&mut self) {
        if !self.kind.is_renewable() || self.quantity <= 0.0 {
            return;
        }
        let growth = self.regeneration_rate * self.quantity * (1.0 - self.quantity / self.capacity);
        self.quantity = (self.quantity + growth).clamp(0.0, self.capacity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renewable_pool() -> ResourcePool {
        ResourcePool::new(ResourceKind::Vegetation, 50.0, 100.0, 0.1)
    }

    #[test]
    fn consuming_more_than_available_never_drives_quantity_negative() {
        let mut pool = renewable_pool();
        let consumed = pool.consume(1_000.0);
        assert_eq!(
            consumed, 50.0,
            "should only return what was actually available"
        );
        assert_eq!(pool.quantity(), 0.0);
    }

    #[test]
    fn quantity_stays_non_negative_under_a_long_sequence_of_overdraws() {
        // Property-style check across many pseudo-random consumption
        // amounts rather than one hand-picked case.
        let mut pool = renewable_pool();
        let mut state: u64 = 0xA5A5_A5A5;
        for _ in 0..10_000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let amount = ((state >> 40) as f32 / 1000.0) % 30.0;
            pool.consume(amount);
            pool.regenerate();
            assert!(
                pool.quantity() >= 0.0,
                "quantity went negative: {}",
                pool.quantity()
            );
            assert!(
                pool.quantity() <= pool.capacity(),
                "quantity exceeded capacity: {}",
                pool.quantity()
            );
        }
    }

    #[test]
    fn sustained_overconsumption_drives_a_renewable_resource_to_permanent_local_depletion() {
        let mut pool = renewable_pool();
        // Consume every tick, faster than it could ever regrow, until it
        // hits exactly zero.
        for _ in 0..1_000 {
            pool.consume(1_000.0);
            pool.regenerate();
            if pool.quantity() == 0.0 {
                break;
            }
        }
        assert_eq!(
            pool.quantity(),
            0.0,
            "resource should have been driven to zero"
        );

        // Negative-style check: once at zero, it must NOT spontaneously
        // regenerate no matter how many more ticks pass — depletion here
        // is permanent, not "regenerates forever regardless of stock".
        for _ in 0..1_000 {
            pool.regenerate();
        }
        assert_eq!(
            pool.quantity(),
            0.0,
            "a renewable resource driven to zero must stay at zero, not resurrect from nothing"
        );
    }

    #[test]
    fn a_renewable_resource_with_remaining_stock_does_regenerate() {
        let mut pool = ResourcePool::new(ResourceKind::Fruit, 10.0, 100.0, 0.2);
        pool.regenerate();
        assert!(
            pool.quantity() > 10.0,
            "stock above zero should grow, got {}",
            pool.quantity()
        );
    }

    #[test]
    fn finite_resources_never_regenerate_even_with_remaining_stock() {
        let mut pool = ResourcePool::new(ResourceKind::Stone, 10.0, 100.0, 0.9);
        for _ in 0..100 {
            pool.regenerate();
        }
        assert_eq!(pool.quantity(), 10.0, "finite resources must never regrow");
    }

    #[test]
    fn regeneration_never_exceeds_capacity() {
        let mut pool = ResourcePool::new(ResourceKind::Vegetation, 95.0, 100.0, 0.9);
        for _ in 0..1_000 {
            pool.regenerate();
        }
        assert!(pool.quantity() <= 100.0);
    }

    #[test]
    fn carrion_is_hunted_tier_but_never_requires_a_tool() {
        // The whole point of Carrion: same rich energy/regen tier as
        // live prey, but scavenging a corpse never requires having
        // killed it. These must NOT be the same predicate.
        assert!(ResourceKind::Carrion.is_hunted());
        assert!(!ResourceKind::Carrion.requires_tool_to_acquire());
    }

    #[test]
    fn live_prey_is_both_hunted_tier_and_requires_a_tool() {
        assert!(ResourceKind::AnimalBiomass.is_hunted());
        assert!(ResourceKind::AnimalBiomass.requires_tool_to_acquire());
        assert!(ResourceKind::Fish.is_hunted());
        assert!(ResourceKind::Fish.requires_tool_to_acquire());
    }

    #[test]
    fn gathered_kinds_are_neither_hunted_tier_nor_tool_requiring() {
        for kind in [
            ResourceKind::FreshWater,
            ResourceKind::Fruit,
            ResourceKind::Roots,
            ResourceKind::Seeds,
            ResourceKind::Vegetation,
            ResourceKind::Wood,
            ResourceKind::Stone,
            ResourceKind::Flint,
        ] {
            assert!(!kind.is_hunted(), "{kind:?} should not be hunted-tier");
            assert!(
                !kind.requires_tool_to_acquire(),
                "{kind:?} should never require a tool"
            );
        }
    }

    #[test]
    fn carrion_is_renewable_like_every_other_biological_resource() {
        // Only mineral deposits (Stone/Flint) are finite — Carrion is
        // biological, same as every other food kind, and should
        // regenerate (a new corpse can appear again) rather than being
        // a one-shot finite resource like ore.
        assert!(ResourceKind::Carrion.is_renewable());
    }

    #[test]
    fn wood_is_never_ingestible_while_every_other_kind_is() {
        // T2.1's structural "never food" boundary: Wood is fuel, never
        // nutrition, even though it is placed via the same ForagingGrid
        // placement-probability machinery every food kind uses. Every
        // other kind must remain ingestible — exhaustive match, no
        // wildcard, same discipline the other ResourceKind predicate
        // tests already use.
        assert!(!ResourceKind::Wood.is_ingestible());
        for kind in [
            ResourceKind::FreshWater,
            ResourceKind::Fruit,
            ResourceKind::Roots,
            ResourceKind::Seeds,
            ResourceKind::Vegetation,
            ResourceKind::Stone,
            ResourceKind::Flint,
            ResourceKind::Fish,
            ResourceKind::AnimalBiomass,
            ResourceKind::Carrion,
        ] {
            assert!(kind.is_ingestible(), "{kind:?} should be ingestible");
        }
    }
}
