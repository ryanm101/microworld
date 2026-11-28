# Reproduction (`crates/reproduction`)

Fertility, gestation, birth, genealogy. Describes the code as it exists
today.

## What's actually implemented

- `can_conceive(...)` is a pure predicate (no mutation): rejects a dead
  parent, an already-pregnant mother, or either parent's
  `Traits::fertility` below `FertilityConfig::min_fertility_trait`.
- `Pregnancy` records only `mother`, `father`, `conceived_tick` — the
  child's genome is computed once, at birth, not accumulated tick by
  tick during gestation.
- `give_birth(...)`, once `Pregnancy::is_ready_to_give_birth` (elapsed
  ticks ≥ `FertilityConfig::gestation_ticks`):
  1. Reads both parents' *current phenotype* as a genome
     (`genome::Genome::from_traits`).
  2. `genome::recombine` (uniform crossover) then `genome::mutate`.
  3. Converts the mutated genome back to `Traits`
     (clamping/lifespan-range handled by `genome::to_traits`).
  4. Determines sex via one more deterministic RNG draw (50/50).
  5. Returns a `Newborn` — id, region, traits, a fresh
     `BiologicalState::founder(sex)`, and `Genealogy` (parent ids,
     generation = parent's generation + 1, tracked by the caller).
- **Memory/brain are structurally impossible to inherit.** `give_birth`
  has no parameter of any memory or brain type, and `Newborn` has no
  such field — there is no code path through which a parent's *acquired*
  state could reach a child. A newborn's memory/brain, once attached by
  whoever drives the simulation loop, can only come from fresh
  construction (`AssociativeMemory::new(...)`, etc.), which starts
  empty. `whatever_memory_a_caller_attaches_to_a_newborn_starts_genuinely_empty`
  in the test suite demonstrates this against the real `memory` crate,
  not a mock.
- Everything is deterministic given a seed — same pregnancy + parents +
  seed always produces the same child (same traits, same sex).

## Configuration

```rust
pub struct FertilityConfig {
    pub min_fertility_trait: f32, // default 0.3
    pub gestation_ticks: u64,     // default 2,000
}
```

- To make reproduction easier/harder to trigger, lower/raise
  `min_fertility_trait`.
- To make pregnancies shorter/longer, lower/raise `gestation_ticks`.
- Mutation rate/strength during recombination is `genome`'s
  `MutationConfig`, passed into `give_birth` — see
  `docs/mechanics/genome.md`, not duplicated here.

## What's NOT implemented yet (honest gaps, not oversights)

- No automatic "who mates with whom" logic — pairing two individuals
  and deciding *when* to attempt conception is the caller's job (likely
  a future brain-driven action or spawning-layer concern), not this
  crate's. This crate only answers "given these two, right now, can
  they conceive / is this pregnancy ready to give birth." The B5.2
  population integration test (`tests/integration/tests/population.rs`)
  exercises one deliberately simple placeholder policy — each eligible
  unpregnant female pairs with the first eligible male found in the
  same region that tick — purely to prove the wiring; it is not a
  claimed mechanic and should not be read as the intended long-term
  mate-selection behavior.
- No energy/resource cost charged for pregnancy or birth yet — the
  source spec (§25) says "reproduction must consume biological
  resources"; wiring that cost into `ecology`/`biology` is a follow-up,
  not done here.
- No population-level carrying-capacity feedback into fertility — per
  spec §17.3, that's deliberately not automatic.

## Interface-driven design: audited, no new trait introduced

Reproduction has exactly one implemented mechanism (uniform-crossover
genome recombination, fixed fertility-threshold gating). No planned
experiment in `SPEC-survival-learning.md` needs two reproduction
*mechanisms* coexisting in one world — genetic-diversity experiments
vary `FertilityConfig`/`genome::MutationConfig` parameters, not the
algorithm. Revisit if that changes.
