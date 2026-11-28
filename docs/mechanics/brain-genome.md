# Brain genome (`crates/brain/genome`)

A heritable description of a brain's architecture and hyperparameters
(SPEC-cognitive-evolution.md §24.3). Describes the code as it exists
today.

## What's actually implemented

- `BrainGenome` carries: `architecture` (reuses `brain_api::BrainArchitecture`
  — the same tag already used by `brain-linear`/`brain-feed-forward`/
  `brain-recurrent`/`brain-tabular`), `learning_rate`, `discount_factor`,
  `exploration_rate`, `memory_capacity`, `plasticity`, plus
  `neuron_genes: Vec<NeuronGene>` and `connection_genes: Vec<ConnectionGene>`.
- `NeuronGene { id, bias }` and `ConnectionGene { from_neuron, to_neuron,
  weight, enabled }` are minimal, NEAT-style placeholder shapes — enough
  for a future mutation operator to add/remove/reference genes by id,
  without this phase needing to interpret what a neuron "does" (that's
  each `crates/brain/*` architecture's own internal representation).
  A disabled connection is retained, not deleted, so a future mutation
  can re-enable it.
- `BrainGenome::new(candidate, bounds)` validates every scalar against a
  `BrainGenomeBounds` and rejects (doesn't clamp) anything out of range,
  including non-finite values (NaN/infinity).
- This is **representation only**. No mutation operator, no energy-cost
  calculation, and no recombination logic exist yet — those are Phases
  C5/C6/C7, which will operate *on* a `BrainGenome`, not implemented here.

## Why this is its own crate, not part of `crates/genome`

`crates/genome` (built in Phase B) is explicitly scoped to biological
trait genes (strength, endurance, fertility, ...) and its own doc
comment states acquired/cognitive state is never part of it. A brain
genome describes *what kind of mind* an individual has, not its body —
a different heritable concern, recombined and mutated independently.
Putting it in `crates/genome` would force that crate to depend on
`brain-api`, coupling an otherwise clean, narrowly-scoped crate to
cognition for no benefit. Placing it alongside `crates/brain/{api,linear,
feed_forward,recurrent}` keeps it next to the thing it describes.

## How to tweak this

| Behavior | Where |
|---|---|
| Valid range for `learning_rate`/`discount_factor`/`exploration_rate`/`plasticity` | `BrainGenomeBounds` fields, passed to `BrainGenome::new` — not global constants, so different experiments can use different bounds |
| Valid range for `memory_capacity` | `BrainGenomeBounds::{min,max}_memory_capacity` |
| What counts as "out of range" | `check_range` — currently rejects non-finite values unconditionally, in addition to the configured bounds |

## Interface-driven design: audited, no new trait introduced

`BrainGenome` is a plain data representation, not swappable behavior —
there's no second "brain genome" shape that would need to coexist with
this one in the same running world. No trait was introduced. Revisit if
a future phase needs more than one genome encoding at once.
