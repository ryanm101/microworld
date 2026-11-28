# Structural Mutation (`crates/evolution`)

NEAT-inspired structural mutation operating on `brain_genome::BrainGenome`
(SPEC-cognitive-evolution.md §24.4). Describes the code as it exists today.

## What's actually implemented

Five pure, deterministic operators, each taking a genome and a seeded
`brain_api::Xorshift64Rng` and returning a new genome — same seed, same
output, every time:

- `add_neuron` — appends a `NeuronGene` with a fresh id (one past the
  current maximum, or `0` for an empty genome) and a random bias within
  `MutationConfig::neuron_bias_range`.
- `remove_neuron` — removes one randomly-chosen neuron gene, **and every
  connection gene referencing it** (as either endpoint). This keeps the
  genome internally consistent: a connection pointing at a neuron id
  that no longer exists would be a dangling reference. Safe no-op on an
  empty genome.
- `add_connection` — adds a `ConnectionGene` between two neurons chosen
  (with replacement — self-loops allowed) from the genome's existing
  neuron genes, `enabled: true`, random weight within
  `MutationConfig::connection_weight_range`. Safe no-op if there are no
  neurons to connect.
- `remove_connection` — flips one randomly-chosen *enabled* connection's
  `enabled` bit to `false`. This does **not** delete the gene — per
  `ConnectionGene`'s own NEAT-style design, a disabled connection is
  retained so a later mutation can re-enable it. Safe no-op if nothing
  is enabled.
- `mutate_hyperparameters` — perturbs `learning_rate`, `discount_factor`,
  `exploration_rate`, and `plasticity` by a random amount within
  `±hyperparameter_perturbation_magnitude`, and `memory_capacity` by a
  random amount within `±(memory_capacity_perturbation_fraction ×
  current value)`. Every perturbed value is **clamped** into
  `BrainGenomeBounds`, not left to produce an invalid genome — a
  mutation here can never fail `BrainGenome::new`'s validation.

## What's deliberately NOT implemented

The source spec also lists "change activation function" as a possible
mutation. `BrainGenome` has no activation-function field, because
`brain-feed-forward`/`brain-recurrent` currently hardcode `tanh` with no
per-genome choice to mutate. Adding a field nothing reads would be
tunability that doesn't exist — this mutation is deferred until an
architecture crate actually exposes a per-genome activation choice.

There is no single `mutate_all`/orchestrating entry point yet that
applies a probabilistic mix of these five operators per reproduction
event — that wiring belongs to whichever task actually drives
reproduction with evolving brains (not yet built; Phase B's
`reproduction::give_birth` only inherits the biological trait genome,
not a brain genome).

## How to tweak this

| Behavior | Config field | Default |
|---|---|---|
| New neuron's bias range | `MutationConfig::neuron_bias_range` | `(-1.0, 1.0)` |
| New connection's weight range | `MutationConfig::connection_weight_range` | `(-1.0, 1.0)` |
| Hyperparameter perturbation size | `MutationConfig::hyperparameter_perturbation_magnitude` | `0.05` |
| `memory_capacity` perturbation size | `MutationConfig::memory_capacity_perturbation_fraction` | `0.1` (±10%) |
| What values a mutated genome may land on | `brain_genome::BrainGenomeBounds` (not this crate's config) | see `docs/mechanics/brain-genome.md` |

## Interface-driven design: audited, no new trait introduced

Each operator is a plain function, not a trait method — there is
currently exactly one mutation algorithm per operation (one way to add a
neuron, one way to perturb a hyperparameter), and the project's
established pattern (see `docs/mechanics/ecology.md`,
`docs/mechanics/materials.md`) is to only introduce a trait when a real
need for *coexisting* alternative implementations exists. If a future
experiment wants, say, Gaussian-vs-uniform hyperparameter perturbation
to coexist in one running world, this is the seam to split.
