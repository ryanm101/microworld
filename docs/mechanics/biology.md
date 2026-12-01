# Biology (`crates/biology`)

Individual biological state, inherited traits, founder generation, and
permanent death. Describes the code as it exists today.

## What's actually implemented

### `BiologicalState`

Seven bounded `0.0..=1.0` fields (`health`, `hunger`, `thirst`, `energy`,
`temperature`, `pain`, `pleasure`), plus `age_ticks` (monotonically
increasing), `sex`, `pregnant` (bool), and `alive` (bool).

`pleasure` is deliberately symmetric to `pain`: same clamp, same
`adjust_pleasure`/`adjust_pain` mutator shape, and — just like
`pain` — **no automatic decay**. Nothing in this crate reduces either
field over time; a tick loop that wants pleasure (or pain) to fade must
call the mutator with a negative delta itself. This was a conscious
choice to keep the two symmetric rather than introduce a decay-for-one-
but-not-the-other asymmetry.

- Every mutating method (`adjust_health`, `adjust_hunger`, etc.) clamps
  its field to `[0.0, 1.0]` and returns `Result<(), DeadIndividualError>`.
- Once `alive` is `false`, **every** mutator returns
  `Err(DeadIndividualError)` and changes nothing — there's a single
  `guard()` check at the top of every mutator, not a per-field special
  case, so this can't be forgotten for a new field later.
- Death triggers automatically in two direct places:
  `adjust_health` sets `alive = false` once `health` reaches `0.0`;
  `advance_age(delta, lifespan_ticks)` sets `alive = false` once
  `age_ticks >= lifespan_ticks`. Hunger/energy reaching their extremes
  do **not** directly kill — only health does.
- `metabolism::apply_metabolic_consequences(&mut state, &MetabolicConfig)`
  is the explicit translation from sustained starvation/exhaustion into
  health damage (and, transitively, death via `adjust_health`'s
  existing trigger). It's a separate function the tick-loop caller
  must invoke once per individual per tick — not something
  `BiologicalState` does automatically on every mutation — so that
  "how harsh is starvation" stays a tick-loop-level configuration
  choice, not baked into the vitals struct itself. Without calling it,
  an individual can only ever die of old age — this was a real,
  previously-shipped gap (B5.3 discovered that no 5,000-tick
  comparison run could produce a starvation death at all) until this
  function existed.
- `BiologicalState::founder(sex)` is the zero-knowledge baseline: full
  health/energy, zero hunger/thirst/pain, age zero, not pregnant, alive.

### `Traits`

Eleven inherited characteristics. Ten are normalized `0.0..=1.0` and
clamped as such unconditionally (`strength`, `endurance`,
`movement_speed`, `sensory_acuity`, `curiosity`, `aggression`,
`sociability`, `risk_tolerance`, `metabolic_efficiency`, `fertility`).
The eleventh, `lifespan_ticks`, is a tick count clamped to a
configurable range — see below.

### Founder generation (`founders.rs`)

`generate_founders(seed, region, count)` produces exactly `count`
`Founder`s, deterministic given `seed`. Each founder's traits and sex
come from a hand-rolled SplitMix64 PRNG seeded from
`seed XOR (region.value() * a fixed multiplier)`, advanced per-founder
by its index — so different founders in the same region get different,
reproducible values, and different regions never collide.
`Founder` has exactly four fields: `id`, `region`, `traits`, `biology`.
There is no field anywhere capable of holding language, geography
knowledge, or survival knowledge — "zero acquired knowledge" isn't an
assertion the code makes at runtime, it's a consequence of what the
type does and doesn't contain.

## Configuration

### `LifespanRange` — how long-lived the population is

```rust
pub struct LifespanRange {
    pub min_ticks: f32, // default 20,000
    pub max_ticks: f32, // default 100,000
}
```

To make a population shorter- or longer-lived, construct a custom
`LifespanRange` and pass it to `Traits::with_lifespan_range(..., &range)`
or `generate_founders_with(seed, region, count, &range)`. The plain
`Traits::new(...)` / `generate_founders(...)` functions always use
`LifespanRange::default()`.

### `MetabolicConfig` — how harsh starvation/exhaustion are

**Replaced, 2026-11-29**: the original model was flat-linear-then-
binary-threshold — zero damage below a single cutoff, a fixed amount
per tick above it. Calibrated against this project's only real-time
reference (the master design doc's illustrative "1 tick ≈ 10 minutes"),
that model's defaults implied death by starvation in ~4 simulated days
with zero food — several times faster than a real human can die of
pure starvation (roughly 1-3 weeks), and discontinuous (mild hunger and
severe hunger were either "nothing" or "the same flat rate," never
scaled by how bad things actually were). Replaced with a continuous,
accelerating curve:

```rust
pub struct DeficitCurve {
    pub damage_coefficient: f32,
    pub damage_exponent: f32,   // >1.0: mild deficit negligible, deep deficit compounds fast
}

pub struct MetabolicConfig {
    pub starvation_onset_hunger: f32,   // default 0.5 — below this, exactly zero damage
    pub starvation_curve: DeficitCurve, // default { coefficient: 0.0006, exponent: 4.0 }
    pub exhaustion_onset_energy: f32,   // default 0.3 — above this, exactly zero damage
    pub exhaustion_curve: DeficitCurve, // default { coefficient: 0.0015, exponent: 4.0 }
}
```

Damage per tick is `coefficient * depth^exponent`, where `depth` is how
far past the onset point you are, normalized 0..1 (0 = right at onset,
1 = hunger=1.0 or energy=0.0 — the extreme). At the defaults: hunger
just past `0.5` barely registers (depth≈0 → damage≈0); sustained
maximum hunger (depth=1.0 continuously) kills in ~1,650-2,000 ticks
including ramp-up from zero (~11-14 simulated days — inside the
realistic 1-3 week window). Sustained zero energy kills faster, in
~650-700 ticks of deep deficit (~4.5 simulated days) — faster than
starvation, not a matter of hours. Starvation and exhaustion are
independent curves, both can apply in the same tick.

To make starvation/exhaustion more or less forgiving: raise/lower the
onset point (how far into deficit before any damage starts at all,
exactly zero below it) or the curve's `damage_coefficient`/
`damage_exponent` (how fast death follows once it does, and how sharply
it accelerates). To make a *comparison run* less saturated (everyone
dying well before the run ends, or nobody ever reaching onset at all),
the more effective lever is usually the tick-loop's own hunger/energy
drift rate and tick count, not this config — see the calibration
reasoning in `applications/experiment-runner/src/lib.rs`'s
`DEFAULT_TICKS` doc comment (a real calibration sweep found a sharp
ecological-collapse cliff around tick 1,050 at the default drift
rate — the chosen value sits well inside the stable plateau before it,
not at its edge; that calibration predates this curve change and has
not yet been re-validated against it — see the dated memory note in
`project_food_and_energy_gap.md` for what still needs re-running).
`docs/experiments/survival-learning-comparison.md` reports the *result*
of running at the current calibration, not the calibration reasoning
itself.

### Energy restoration via real foraging (resolves a previously-documented gap)

As of this fix, `energy` is no longer a drain-only field. This project's
tick loops only ever subtracted from `energy` — nothing restored it, so
every individual eventually died of exhaustion regardless of brain
quality, independent of food. The real fix: successfully `Ingest`ing
from an actual food patch (`ecology::ForagingGrid::consume_at_with_kind`,
see `docs/mechanics/ecology.md`'s "Terrain-aware foraging" section) now
restores `energy` by `consumed * energy_restored_per_unit_food(kind)`
in addition to the existing hunger reduction.

The restored amount is split by `ecology::ResourceKind::is_hunted`:
hunted kinds (animal biomass, fish) restore more energy per unit than
gathered kinds (plants, water) — a real tradeoff, not a strictly
dominant option, since hunted kinds are already the lower-weight/rarer
choice on most terrain (see `foraging_kinds_for`). This is every tick
loop's *own* `energy_restored_per_unit_food` function (duplicated
per-crate/per-binary rather than shared through one dependency — see
`crates/simulation-core::energy_restored_per_unit_food`'s doc comment
for why), so there is no single place to retune this value; each
duplicate needs updating together if the split itself changes. As of
this doc's last update, every real tick loop in the workspace
(`crates/simulation-core` — i.e. `applications/region-node`'s live
path — and every `applications/experiment-runner` experiment, plus the
two capstone test files below) has been migrated onto
`consume_at_with_kind` and this per-kind split; none still use a flat,
kind-blind value. `BiologicalState::adjust_energy`'s own `0.0..=1.0`
clamp means over-restoring is harmless, so neither value needs to be
precisely tuned, just "generous enough that reaching food is clearly
worth it."

`crates/biology/tests/checkpoint_b3_brain_loop.rs` and
`tests/integration/tests/population.rs` (Phase B's original capstone
tick loops) each still run their own standalone implementation of this
logic rather than sharing `simulation_core`'s or
`experiment-runner`'s — that duplication itself is accepted, intentional
(each proves the real wiring independently, per their own module docs),
not a gap to close.

### `CognitiveEnergyCostConfig` — brain complexity's energy cost (added for SPEC-cognitive-evolution.md §24.8)

```rust
pub struct CognitiveEnergyCostConfig {
    pub baseline_cost: f32,                    // default 0.0001
    pub per_neuron_cost: f32,                  // default 0.00002
    pub per_connection_cost: f32,               // default 0.00001
    pub per_learning_operation_cost: f32,       // default 0.00005
    pub per_memory_capacity_unit_cost: f32,     // default 0.0000001
}
```

`cognitive_cost::apply_cognitive_energy_cost(&mut state, neuron_count,
active_connection_count, learning_operations, memory_capacity, &config)`
drains `energy` by a weighted sum of those four complexity counts plus
the flat baseline. This is the **same `energy` field** the exhaustion
check above already watches — a complex brain doesn't get its own
death path, it just burns energy faster, which composes with
`apply_metabolic_consequences`'s existing exhaustion-to-health-damage
coupling exactly like any other energy drain would (proven by
`cognitive_cost`'s `sustained_cognitive_cost_alone_can_drive_an_individual_to_exhaustion`
test — cognition alone, with zero other activity, is fatal through the
*existing* mechanism, not a new one).

This module deliberately takes plain `u32` counts, not a
`brain_genome::BrainGenome`, so `crates/biology` never depends on
`crates/brain/*` — the caller (whichever tick loop actually runs a
brain) is responsible for extracting `neuron_genes.len()`, the count of
*enabled* connections, etc. from its own genome/architecture. Per-tick
cost is in simulated energy units only, by design — nothing here reads
wall-clock time or anything hardware-dependent, so replacing the
physical silicon a brain runs on cannot change this number, per the
spec's explicit principle.

To make complex brains more/less expensive: raise/lower the relevant
`per_*_cost` coefficient. To make *any* brain, even a trivial one, cost
something just for existing: raise `baseline_cost`.

### Not configurable (hardcoded, on purpose, for now)

- The ten normalized trait fields always clamp to `[0.0, 1.0]` — this
  is a normalization convention (a trait score, not a real-world
  quantity like ticks), not a simulation parameter, so there's no range
  to tune.
- The founder-generation PRNG's internal mixing constants (SplitMix64's
  magic numbers) are not configuration — they're how the hash achieves
  good bit-mixing, equivalent to asking "what's the tunable parameter of
  SHA-256." Changing the *seed* already gives full control over the
  output; there's nothing else here that's meaningfully "tunable."

## Interface-driven design: audited, no new trait introduced

No mechanic in this crate is a good trait candidate right now.
Death-triggering conditions, trait bounds, and founder generation are
all single-implementation, world-wide rules, not something that needs
to vary per-instance within one running world the way `Brain` (coming
in a later phase) will. If a second, genuinely different *death
model* or *founder-generation strategy* is ever needed to coexist with
this one in the same world (not just a different configuration of the
same model), revisit this.
