# Genome (`crates/genome`)

Sexual recombination and random mutation of heritable trait genes.
Describes the code as it exists today.

## What's actually implemented

- `Genome` holds the same 11 fields as `biology::Traits`, but
  **unclamped** — a genome can carry values outside `0.0..=1.0` (or
  outside the configured lifespan range) between recombination/mutation
  steps; only `Genome::to_traits()` clamps, via the exact same
  `Traits::with_lifespan_range` constructor founders already use.
- **There is no separate genotype storage.** `Genome::from_traits()`
  reads an existing individual's current phenotype (`Traits`) directly
  as its genome. This means any founder — built in `crates/biology`
  with no genome-specific code at all — already has everything needed
  to be a parent. Only *acquired* state (memory, learned brain weights)
  is excluded from the genome, by construction: `Genome` has no field
  that could hold them.
- `recombine(a, b, seed)` — **uniform crossover**: each of the 11 genes
  is independently taken from parent `a` or parent `b` with equal
  probability, decided by one `splitmix64` draw per gene. Deterministic:
  same `(a, b, seed)` always produces the same child.
- `mutate(genome, config, seed)` — per gene, independently: with
  probability `config.mutation_rate`, add a uniform random perturbation
  in `±config.max_perturbation`; otherwise leave the gene exactly
  unchanged (not "close to" unchanged). Deterministic given `seed`.
- The RNG is a hand-rolled `splitmix64`, duplicated from
  `biology::founders`'s copy rather than factored into a shared crate —
  this matches the existing project-wide convention (see also
  `brain-api`'s `Xorshift64Rng`) of each crate owning its own small
  deterministic generator rather than a shared `rand`-like dependency.

## Configuration

```rust
pub struct MutationConfig {
    pub mutation_rate: f32,     // default 0.05 — probability per gene
    pub max_perturbation: f32, // default 0.1  — max drift per mutated gene
}
```

- To make genetic drift faster/slower across generations, raise/lower
  `mutation_rate` (how *often* a gene changes) and/or `max_perturbation`
  (how *far* it changes when it does).
- `mutation_rate = 0.0` is a real, tested case: every gene is guaranteed
  unchanged, regardless of `max_perturbation`.
- There is no "mutation algorithm" switch (e.g. Gaussian vs. uniform) —
  perturbation is always uniform. See the interface-design note below
  for why this isn't a trait yet.
- Recombination has no config at all — uniform crossover is the only
  scheme implemented. Weighted/single-point crossover would be new
  functions, not a config flag, if ever added.

## Interface-driven design: audited, no new trait introduced

Two plausible seams: a `RecombinationStrategy` trait (uniform vs.
single-point vs. weighted crossover) and a `MutationDistribution` trait
(uniform vs. Gaussian perturbation). Declined for now, same bar as the
B1/B2 audits: no planned SPEC-survival-learning.md experiment needs two
recombination or mutation algorithms coexisting in the same running
world — genetic diversity experiments (§25) vary *parameters*
(`mutation_rate`/`max_perturbation`, already configurable), not
algorithms. If a future experiment genuinely needs, say, Gaussian
mutation running alongside uniform mutation in one world, introduce the
trait at that point — `mutate()`'s signature is already isolated enough
to become a trait method with no other code disturbed.
