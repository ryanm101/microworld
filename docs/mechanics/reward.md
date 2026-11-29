# Reward (`crates/biology/src/reward.rs`)

Reward signal for reinforcement learning, computed from biological
state deltas only. Describes the code as it exists today.

## What's actually implemented

- `BiologicalDelta::between(before, after)` computes six deltas between
  two `BiologicalState` snapshots of the same individual:
  `nutrition_change` (hunger decreasing), `hydration_change` (thirst
  decreasing), `health_change` (health increasing), `pain_reduction`
  (pain decreasing), `energy_change` (energy increasing), and
  `pleasure_change` (pleasure increasing). Every field is oriented so
  **positive always means biologically better**, even though some of
  the underlying vitals (hunger/thirst/pain) are "higher is worse."
- `calculate_reward(delta, weights)` is a plain weighted sum:
  `reward = w.nutrition * nutrition_change + w.hydration * hydration_change
  + w.health * health_change + w.pain * pain_reduction + w.energy * energy_change
  + w.pleasure * pleasure_change`. Nothing else feeds into it.
- This is the entire model. There's no term for exploration, social
  interaction, communication, or any other civilisation-objective
  signal — not because of a runtime check, but because
  `calculate_reward`'s only inputs are a `BiologicalDelta` (which itself
  can only be constructed from two `BiologicalState` snapshots) and a
  `RewardWeights`. Adding a non-biological reward term would require
  editing this file and widening `BiologicalDelta` itself — there's no
  way to smuggle one in through configuration.

## Configuration

`RewardWeights` — six `f32` fields (`nutrition`, `hydration`, `health`,
`pain`, `energy`, `pleasure`), each defaulting to `1.0` (equal weighting).
Construct one with different values to change how much each biological
consequence matters, per experiment:

```rust
let weights = RewardWeights { nutrition: 2.0, hydration: 2.0, ..Default::default() };
```

`RewardWeights` also carries a `version: u16` field
(`REWARD_MODEL_VERSION`, currently `2` — bumped from `1` when `pleasure`
was added as a sixth weighted component). Bump the constant whenever the
*set* of weighted components changes (not when you just retune a
number) — this is for experiment provenance (SPEC-survival-learning.md
§35.3 records reward configuration per experiment), so a later analysis
can tell "same five components, different weights" apart from "the
model itself changed."

## Interface-driven design: audited, no new trait introduced

A pluggable `RewardModel` trait (swap weighted-sum for some other
formula) was considered and declined for now: there's exactly one
consumer (the not-yet-built brain/learning loop) and one formula in the
spec. If a future experiment wants two different reward *formulas*
(not just different weights) coexisting in one running world, this is
the place to introduce that trait — `calculate_reward`'s signature
already isolates the formula from everything else, so the refactor
would be localized.
