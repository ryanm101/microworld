# Spec: Genesis — Primitive Survival & Learning MVP

This is **the product MVP**. `SPEC-infrastructure.md` is the plumbing this
runs on top of. If founders can't learn to survive and reproduce here,
nothing downstream (cognitive evolution, communication, materials) is worth
building.

## Objective

Populate the six regions (from `SPEC-infrastructure.md`) with biological
individuals who start with randomized genomes/traits and **zero acquired
knowledge** — no language, no geography knowledge, no survival knowledge.
They must sense their environment, act through primitive motor operations,
learn via tabular SARSA (with a random-action control for comparison),
consume finite/renewable resources, age, reproduce sexually with genetic
inheritance and mutation, and die permanently. Individuals may migrate
across physically valid geographical boundaries, carrying their identity
and learned state with them.

Success is empirical: learning agents must show statistically measurable
survival/reproduction improvement over the random-action control. Failure
to learn is a signal to investigate the environment/reward/observation
design, not evidence this spec is "done" either way — see Open Questions.

User: same solo developer, same Podman dev environment, no physical
hardware. Depends on `SPEC-infrastructure.md` for transport, consensus,
tick clock, and checkpoint/restore — this spec extends the checkpoint
payload and tick lifecycle, it doesn't reinvent them.

## Tech Stack

- Same workspace as `SPEC-infrastructure.md`: Rust, `std` via ESP-IDF
  (ESP32 target remains build-only), Podman containers for dev.
- New crates only — no new runtime dependencies beyond what's needed for
  RNG (`rand`/`rand_chacha` for seeded, persistable streams) and bounded
  collections (`hashbrown` or stdlib, TBD in Plan phase).
- No neural network crate, no NEAT, no communication/audio modeling —
  explicitly deferred (see Out of Scope).

## Commands

- Build: `make build` (extends existing workspace)
- Test: `make test`
- Lint: `make lint`
- Run a seeded survival experiment: `make experiment SEED=<n> TICKS=<n>`
- Compare learned vs. random control: `make experiment-compare SEED=<n>`

## Project Structure

```
crates/
  geography/        tile model, global coordinates, seeded terrain generation
  ecology/           finite/renewable resources, consumption, regeneration
  biology/            individual state machine: age/health/hunger/thirst/
                     energy/temperature/fertility/pregnancy; traits; death
  senses/              bounded sensory observation encoding (~64 values)
  motor/               primitive action set (MOVE/ROTATE/GRASP/RELEASE/
                     INGEST/REST/NO_OP) + world-side legality checks
  brain/
    random/            random-action control brain
    tabular/           SARSA, sparse bounded Q-table, state discretisation
  memory/              working memory, basic associative memory, bounded
                     spatial memory (no episodic/vocal yet — those land
                     with cognitive-evolution/communication specs)
  genome/              trait genes, recombination, mutation
  reproduction/        fertility, gestation, birth, genealogy
  migration/           boundary crossing, cross-border sensory exchange,
                     migration transaction lifecycle (extends consensus
                     from SPEC-infrastructure for ownership commits)
  experiment-api/     seeded experiment harness, provenance recording,
                     survival/learning metrics
applications/
  experiment-runner/  CLI driving `make experiment` / `make experiment-compare`
tests/
  unit/                per-crate
  integration/          multi-region population + migration scenarios
  scientific/           learned-vs-random comparative runs, multiple seeds
```

## Code Style

Consistent with `SPEC-infrastructure.md`. One addition specific to this
domain: no module may hand an individual semantic facts about the world
(`food_nearby: bool` is forbidden). Observations are always relative
direction/distance/signature values, never world-truth booleans.

```rust
pub struct Observation {
    pub internal: [f32; 8],   // hunger, thirst, energy, temperature, ...
    pub visual: [f32; 32],
    pub auditory: [f32; 16],  // present but unused until communication spec
    pub tactile: [f32; 8],
}

pub trait Brain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent;
    fn learn(&mut self, experience: &Experience);
    fn snapshot(&self) -> BrainSnapshot;
}
```

## Testing Strategy

- Unit tests: resource conservation (never negative), biological bounds
  validation, genome recombination/mutation determinism given a seed,
  state discretisation stability.
- Property-based tests (proptest): individual identity uniqueness; at
  most one active regional owner per individual; dead individuals never
  act; invalid migrations never commit; memory usage stays bounded.
- Integration tests: a region of 20 founders runs N ticks without panics,
  memory exhaustion, or resource invariant violations; cross-region
  migration preserves identity and learned Q-table state exactly.
- Scientific tests: run matched seeds for `random` vs. `tabular-sarsa`
  brains across multiple world seeds; report survival rate, average
  lifespan, and reproductive success with variance across seeds — this
  is evidence, not a pass/fail gate, and must be reported honestly even
  if learning doesn't outperform random in early iterations.

## Boundaries

- **Always:** keep all acquired knowledge empty at founder creation; keep
  observations non-semantic; validate all biological state transitions;
  run scientific comparison before claiming "learning works."
- **Ask first:** changing the reward model's weights/components; changing
  the sensory input budget (64 values) or its allocation; changing founder
  population size/mode away from `FIXED`/20 per region.
- **Never:** grant founders language, geography knowledge, tool knowledge,
  or any acquired survival knowledge; implement HUNT/FARM/BUILD-style
  high-level actions; add a scripted agent to the real founding population
  (test-only scripted agents are fine in `tests/`, never in
  `experiment-runner`'s default population); auto-balance population to
  ecological carrying capacity; respawn dead individuals.

## Success Criteria

1. Twenty founders per inhabited region exist with randomized genomes,
   zero acquired knowledge, and no language.
2. Individuals sense (bounded, non-semantic observations), act (primitive
   motor operations), and the world enforces physical legality of actions.
3. Resources are finite/renewable per §17's categories; consumption
   reduces availability; overconsumption can cause local depletion.
4. Individuals age, can die (of hunger/thirst/health/age), and death is
   permanent — no respawn.
5. Tabular SARSA agents learn: a scientific comparison against the
   random-action control shows statistically measurable improvement in
   survival rate and/or lifespan across multiple seeds, OR the experiment
   clearly documents that it does not and what was ruled out as the cause
   (reward design, state encoding, insufficient ticks).
6. Individuals reproduce sexually; offspring inherit recombined/mutated
   traits; offspring start with empty acquired memory/knowledge.
7. Individuals can migrate across physically valid geographic boundaries
   (not across oceans without future transport mechanisms); migration
   preserves identity and learned state; interrupted migrations never
   duplicate or lose an individual.
8. The full population (biology + brain + genome + memory) checkpoints
   and restores correctly via `SPEC-infrastructure.md`'s persistence layer.
9. `make build` still cross-compiles cleanly for the ESP32 target
   (build-only).

## Open Questions

- Exact state discretisation strategy for the sparse Q-table — resolve in
  Plan phase with a small spike before committing.
- Exact reward function weights (nutrition/hydration/health/pain/energy)
  — start with the source doc's proposed formula, tune empirically.
- Regional carrying capacity calibration (poor/moderate/rich targets from
  the source doc) — validate via the scientific test harness, not assumed.
- Whether basic associative/spatial memory lands fully in this spec or a
  minimal-but-extensible version — resolve in Plan phase; must not block
  on designing for cognitive-evolution/communication's future needs.
