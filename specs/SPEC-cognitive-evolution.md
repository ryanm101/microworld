# Spec: Genesis — Cognitive Evolution

Depends on `SPEC-survival-learning.md` (the `Brain` trait, tabular SARSA,
and the scientific comparison harness must already exist and show
founders can learn something with a trivial architecture before this
spec is worth building). Status: **not started** — only begin this once
`SPEC-survival-learning.md`'s success criteria are demonstrated, per the
source doc's own risk sequencing (§42 Risk 1/2).

## Objective

Let intelligence architecture itself evolve and vary across individuals
and generations, instead of every individual running the same fixed
tabular SARSA brain. Add linear, feed-forward, and recurrent neural brain
architectures; a brain genome (architecture + learning algorithm +
structural genes, heritable); NEAT-inspired structural mutation (add/
remove neuron or connection); a configurable biological energy cost tied
to brain complexity; and lifetime architecture conversion (an individual
can "upgrade" brains mid-life while preserving compatible acquired
knowledge where possible).

Default evolutionary mode: `NATURAL_EVOLUTION` (mutations occur through
reproduction/inheritance and are kept or lost via survival and
reproduction, not an explicit fitness-ranking function). `THRESHOLD` and
`HYBRID` modes remain supported for comparative experiments only.

User/environment: same as prior specs.

## Tech Stack

- Same Rust workspace/std-via-ESP-IDF target as before.
- No external ML/NEAT crate assumed — implement structural mutation and
  forward propagation directly (f32, tanh activation) to keep full control
  over the brain-energy-cost accounting and ESP32 memory budget.
- `openraft`/consensus unaffected — brain weights/genomes never replicate
  through Raft (per `SPEC-infrastructure.md`'s boundary), only migration/
  checkpoint payloads carry them.

## Commands

- `make build`, `make test`, `make lint` (extend existing workspace)
- `make experiment-cognitive SEED=<n>` — compares tabular vs. evolving
  neural population over N generations.

## Project Structure

```
crates/brain/
  linear/            single-layer linear approximation
  feed_forward/        multilayer feed-forward
  recurrent/            fixed reservoir + trainable output layer initially
genome/brain/           brain genome: architecture, learning_algorithm,
                       neuron_genes, connection_genes, learning_rate,
                       discount_factor, exploration_rate, memory_capacity,
                       plasticity, developmental_rules
evolution/
  structural_mutation/  add/remove neuron, add/remove connection,
                       change activation/learning-rate/memory-capacity genes
  energy_cost/           brain_energy = f(neuron_count, connections,
                       learning_operations, memory_capacity)
  lifetime_conversion/    brain swap: preserve brain, instantiate new
                       architecture, transfer compatible memory, distill
                       policy, validate, activate, continue learning
```

## Code Style

Brain architecture swaps and mutations are explicit, versioned operations
— never implicit side effects of a generic "upgrade" call. Example:

```rust
pub enum BrainArchitecture { Tabular, Linear, FeedForward, Recurrent }

pub struct BrainGenome {
    pub architecture: BrainArchitecture,
    pub learning_algorithm: LearningAlgorithm,
    pub neuron_genes: Vec<NeuronGene>,
    pub connection_genes: Vec<ConnectionGene>,
    pub learning_rate: f32,
    pub discount_factor: f32,
    pub exploration_rate: f32,
    pub memory_capacity: u32,
    pub plasticity: f32,
}
```

## Testing Strategy

- Unit tests: forward propagation correctness per architecture; mutation
  operators produce valid (non-corrupt, bounded) genomes; energy cost
  calculation is deterministic given a genome.
- Property-based tests: a mutated genome never produces an architecture
  that violates the declared compatibility matrix (not every learning
  algorithm supports every architecture); brain resource accounting never
  exceeds configured bounds.
- Scientific tests: `NATURAL_EVOLUTION` vs. fixed-tabular population
  comparison across seeds — report cognitive diversity/complexity metrics,
  not a single intelligence score (explicitly forbidden by the source
  spec, §35.2).
- Benchmark: parameter memory per architecture per individual, measured
  against the ESP32 PSRAM budget assumptions from `SPEC-infrastructure.md`
  — this spec must not be declared done without this measurement.

## Boundaries

- **Always:** keep brain genome separate from acquired weights/memory in
  both runtime structs and the checkpoint schema; charge a biological
  energy cost for every brain above tabular complexity; version every
  mutation operator.
- **Ask first:** changing the compatibility matrix (which algorithms work
  with which architectures); introducing a global fitness-ranking
  mechanism instead of survival/reproduction-based selection.
- **Never:** let replacing ESP32 hardware with faster silicon change a
  brain's simulated energy cost; let newborns inherit their parents'
  *acquired* weights/memory (only the genome); claim an "intelligence
  score" as a single success metric.

## Success Criteria

1. At least linear, feed-forward, and recurrent architectures work behind
   the same `Brain` trait as tabular SARSA.
2. Brain genomes are heritable and mutate via NEAT-inspired structural
   mutation (add/remove neuron/connection) under `NATURAL_EVOLUTION`.
3. Different individuals in the same population can carry different
   brain architectures simultaneously.
4. More complex brains incur a measured, configurable biological energy
   cost; this is demonstrated to affect survival outcomes.
5. An individual can convert architecture mid-life, with compatible
   memory/policy transfer, as an explicit versioned operation.
6. Checkpoint/restore round-trips full brain genome + acquired weights
   correctly (extends `SPEC-survival-learning.md`'s checkpoint payload).
7. Parameter memory per individual is measured and documented against
   the PSRAM budget; architectures exceeding budget are flagged, not
   silently allowed to run out of memory.

## Open Questions

- Mutation probability defaults — start conservative, tune via the
  scientific harness.
- Whether actor-critic and Hebbian learning land in this spec or a
  follow-up — the source doc treats them as available-but-optional; defer
  the decision to Plan phase once linear/feed-forward/recurrent are proven.
- Cognitive progression mode default confirmation (`NATURAL_EVOLUTION`) —
  carried over from the source spec's own recommendation; revisit only if
  evidence suggests otherwise.
