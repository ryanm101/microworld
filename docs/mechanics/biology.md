# Biology (`crates/biology`)

Individual biological state, inherited traits, founder generation, and
permanent death. Describes the code as it exists today.

## What's actually implemented

### `BiologicalState`

Six bounded `0.0..=1.0` fields (`health`, `hunger`, `thirst`, `energy`,
`temperature`, `pain`), plus `age_ticks` (monotonically increasing),
`sex`, `pregnant` (bool), and `alive` (bool).

- Every mutating method (`adjust_health`, `adjust_hunger`, etc.) clamps
  its field to `[0.0, 1.0]` and returns `Result<(), DeadIndividualError>`.
- Once `alive` is `false`, **every** mutator returns
  `Err(DeadIndividualError)` and changes nothing — there's a single
  `guard()` check at the top of every mutator, not a per-field special
  case, so this can't be forgotten for a new field later.
- Death triggers automatically in exactly two places:
  `adjust_health` sets `alive = false` once `health` reaches `0.0`;
  `advance_age(delta, lifespan_ticks)` sets `alive = false` once
  `age_ticks >= lifespan_ticks`. Hunger/thirst/pain reaching their
  extremes do **not** directly kill — only health does. Something
  further up the stack (not yet built) is expected to translate
  prolonged starvation/thirst/pain into health damage; this crate
  doesn't do that translation itself.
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
