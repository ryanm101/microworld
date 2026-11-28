# Experiment Provenance (`crates/experiment-api`)

Captures what must match for two runs to be a fair comparison. Does not
run experiments itself — B5.3's `experiment-runner` does that and uses
this crate to stamp each run.

## What's actually implemented

`ExperimentProvenance` (`src/lib.rs`) is a plain, `PartialEq`-comparable,
`postcard`-serializable record:

- `provenance_version: u16` — format version of this struct itself.
- `world_seed: u64`.
- `region_seeds: Vec<u64>` — one per region, in configured order (never
  sorted or hashed — SPEC-infrastructure.md §31 forbids hash-map
  iteration order as a determinism source, so this crate doesn't
  introduce one either).
- `brain_architecture: brain_api::BrainArchitecture` (`Random`/`Tabular`).
- `reward_model_version: u16` — read live from
  `biology::REWARD_MODEL_VERSION`, not copied/hardcoded, so this record
  can never silently drift from the reward model it's describing.
- `founders_per_region: u32`.

`ExperimentProvenance::capture(world_seed, region_seeds,
brain_architecture, founders_per_region)` builds one. Two calls with the
same four arguments produce `==` records (direct `PartialEq`, not a
hash or digest comparison) — proven by
`identical_seed_and_config_produce_identical_provenance`.

## How to tweak this

- **To track a new config knob** (e.g. a mutation rate once Phase B's
  genome work exposes one worth comparing across runs): add a field to
  `ExperimentProvenance`, thread it through `capture`'s signature, and
  bump `PROVENANCE_VERSION`. Existing tests will keep passing; the
  version bump is the signal to anyone diffing an old record against a
  new one that the shape changed.
- **To change what reward-model version gets captured:** nothing to do
  here — it's read live from `biology::REWARD_MODEL_VERSION`. Bump that
  constant in `crates/biology/src/reward.rs` and this crate picks it up
  automatically, by construction (see
  `captures_the_current_reward_model_version_not_a_hardcoded_guess`).
- There is currently no field for mutation configuration, hardware
  platform, or an explicit "experiment identifier" string (all named as
  relevant in SPEC-survival-learning.md's source material §35.3) —
  they're not yet implemented, not silently covered by something else.
  Add them the same way as above, when Phase B4's genome mutation
  config or B5.3's runner actually needs to compare across them.

## Interface-driven design: audited, no new trait introduced

This is a data-recording concern — there's exactly one way to capture
provenance, not several coexisting strategies a running world would
choose between. No swappable-implementation case exists (unlike
`Brain`/`Transport`/`Storage`, which exist because multiple concrete
implementations genuinely coexist). If a second, incompatible
provenance scheme is ever needed side-by-side with this one, that's the
signal to revisit.

## B5.3 addition: the scientific comparison runner

`applications/experiment-runner` consumes this crate's provenance
struct to tag each comparison run (random vs. tabular SARSA), and adds
its own small statistics module (`mean`, `sample_std_dev`,
`welch_t_statistic` in `experiment_runner::lib`) — unit-tested against
hand-computed values, not trusted on sight. `welch_t_statistic`
deliberately returns the raw t-statistic, not a p-value: with only
`DEFAULT_SEED_COUNT` (5) seeds, computing a p-value would imply more
statistical power than this run actually has. Read it as a rough
"|t| > ~2 is suggestive" signal, not a significance test.

The runner calls `biology::apply_metabolic_consequences` (with
`biology::MetabolicConfig`) once per individual per tick — the real,
shared mechanic translating sustained starvation/exhaustion into
health damage and, transitively, death. This used to be a one-off
copy scoped to this crate alone; it was moved into `crates/biology`
itself (see `docs/mechanics/biology.md`) once the coordinator's
hardening pass found that scoping meant the mechanic was never
genuinely exercised anywhere else, and a related real bug (dead
mothers producing phantom births) was discovered along the way. Every
tick loop in the project now calls the same real function —
`tests/integration`'s B5.2 capstone and
`crates/biology/tests/checkpoint_b3_brain_loop.rs` included.

`DEFAULT_TICKS` is calibrated to 1,000, not an arbitrary round number
— see its doc comment in `experiment_runner::lib` for the calibration
sweep that found a sharp ecological-collapse cliff around tick 1,050.

See `docs/experiments/survival-learning-comparison.md` for what this
produced: a real, measured, honestly-reported finding that current
tabular SARSA performs *worse* than the random control under these
parameters — not the hoped-for improvement, and not swept under the
rug.
