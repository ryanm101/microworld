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

/// Resource types (SPEC-survival-learning.md §17.1's list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ResourceKind {
    FreshWater,
    Fruit,
    Roots,
    Seeds,
    Vegetation,
    Wood,
    Stone,
    Flint,
    Fish,
    AnimalBiomass,
}

impl ResourceKind {
    /// Finite resources (mineral deposits) never regenerate; everything
    /// else is renewable, though "renewable" never means "unlimited" —
    /// see the module-level logistic-growth note.
    pub fn is_renewable(self) -> bool {
        !matches!(self, ResourceKind::Stone | ResourceKind::Flint)
    }

    /// Whether foraging this kind is active hunting (animal-based —
    /// scarcer on most terrain per `foraging_kinds_for`'s lower weights,
    /// but a bigger and faster-recovering energy payoff once found)
    /// rather than passive gathering (plant/water-based — more common,
    /// but a smaller, slower-recovering payoff). See `ForagingConfig`'s
    /// doc comment for how this pairs with per-kind energy value.
    pub fn is_hunted(self) -> bool {
        matches!(self, ResourceKind::AnimalBiomass | ResourceKind::Fish)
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
}
