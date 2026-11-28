# Communication (`crates/communication`)

Arbitrary vocal signals, their physical propagation, and (as of C2)
wiring a perceived signal into an individual's own learned memory.
Describes the code as it exists today — C1+C2 in
`tasks/todo-communication-social.md`; social interaction primitives and
the signals-on-vs-off falsifiability harness are follow-up work (C3+),
not built yet.

## What's actually implemented

- `SignalId(u8)`: an index into a world's `SignalRepertoire` — nothing
  more. There is no `enum Meaning { Danger, Food }` anywhere in this
  crate, by design: `SignalId(3)` names sound #3, not what it refers
  to. If a signal comes to predict anything, that association lives
  entirely in an individual's own `memory::AssociativeMemory`, learned
  from experience — never declared here (enforced by a dedicated test,
  `a_vocal_signal_carries_no_semantic_payload`).
- `SignalRepertoire::new(size)` builds `size` mutually-distinguishable
  acoustic signatures (`[f32; SIGNATURE_DIM]`, `SIGNATURE_DIM = 8`):
  each signature has one "hot" dimension cycled across the 8 slots,
  scaled slightly differently once `size` exceeds 8 so signatures never
  exactly repeat. The *construction* is arbitrary — nothing about which
  vector gets which index carries meaning.
- `VocalSignal::vocalise(...)` produces a signal carrying only physical
  properties: `acoustic_signature`, `source_region`, `source_position`,
  `intensity`, `duration_ticks`. An out-of-range `SignalId` returns
  `None` rather than panicking — a brain proposing an invalid signal id
  is a malformed intent, not a crash.
- `propagation::perceive(...)` decides whether a listener hears a
  signal at all, and at what attenuated intensity:
  1. **No cross-region broadcast, ever.** If `listener_region !=
     signal.source_region`, the result is `None` unconditionally —
     checked before distance is even computed, so no configuration of
     `max_range` can accidentally leak a signal across a region
     boundary.
  2. **Linear attenuation.** `perceived_intensity = signal.intensity *
     (1 - distance / max_range)`, reaching exactly `0` at
     `distance == max_range`. This is the simplest curve that satisfies
     "strictly decreases, reaches exactly zero at a bound" — not a
     physically-modeled inverse-square falloff.
  3. **A perceptibility floor.** Even inside `max_range`, intensity
     below `min_perceptible_intensity` is also treated as inaudible —
     avoids listeners "hearing" an infinitesimal trace of every signal
     ever produced in the region.

- `motor::ActionKind::Vocalise(u8)` is a new primitive action (C2.2):
  "produce sound #N." `motor` carries no dependency on this crate —
  the index is just a `u8`, interpreted by whichever `SignalRepertoire`
  the caller is using. Always legal for a living individual (like
  `Rest`/`NoOp`), never moves it; an out-of-range index is the caller's
  `SignalRepertoire::signature_for` returning `None`, not a `motor`
  concern.
- `association::observe_signal_outcome(memory, perceived, outcome, tick)`
  (C2.1) wires a `PerceivedSignal` into `memory::AssociativeMemory`
  with **no transformation**: `PerceivedSignal::acoustic_signature` and
  `memory::SensorySignature` are both `[f32; 8]` by construction, so the
  sound *is* the memory key. `outcome` is caller-supplied — this crate
  has no opinion on what counts as a worth-learning outcome, but the
  integration test (`tests/learned_signal_outcome_association.rs`) uses
  a real `biology::reward::calculate_reward` result, which is the
  intended real-world usage.
- **Follow-up from C2.3, now resolved:** `AssociativeMemory`'s
  `strength` used to track only exposure count, not outcome
  *consistency* — a signal paired with the same real outcome every time
  and a signal paired with a different real outcome every time ended up
  with equal strength after equal exposure counts. This is now fixed in
  `memory` itself (see `docs/mechanics/memory.md`): an inconsistent
  observation now *reduces* strength instead of increasing it, so a
  reliably-correlated signal is provably more strongly remembered than
  an unreliably-correlated one, not just more accurately predicted. The
  existing integration test still shows equal strength between its two
  scenarios, but correctly so — each scenario there is internally
  consistent (the same outcome every tick within a run), which is
  exactly the case where equal strength is the right answer.

## How to tweak this

| To change... | Change this |
|---|---|
| How many canonical signals exist | `SignalRepertoire::new(size)` — pass a different `size` when building a world's repertoire. `SignalRepertoire::default_size()` uses `DEFAULT_REPERTOIRE_SIZE = 8`, matching the source spec's initial proposal. |
| How far a signal carries | `PropagationConfig::max_range` (default `20.0` tiles) |
| How much faint signal counts as audible | `PropagationConfig::min_perceptible_intensity` (default `0.05`) |
| The attenuation curve itself (e.g. inverse-square instead of linear) | `propagation::perceive`'s `falloff` calculation — nothing outside this function assumes linearity |

`SIGNATURE_DIM` (the vector length, `8`) is a compile-time constant, not
runtime config: every signature in a running world must be the same
length to be comparable at all, so changing it is a rebuild, not a
config edit.

## Interface-driven design: audited, no new trait introduced

`perceive`'s attenuation model is the one place that could plausibly
become a swappable `AttenuationStrategy` trait. Declined for now, same
reasoning as `ecology`'s regeneration formula and `motor`'s legality
rules: there is one physical law for how sound travels in this world at
a time, not multiple implementations that need to coexist
simultaneously. Revisit if a future experiment genuinely needs two
propagation models active in one running world.
