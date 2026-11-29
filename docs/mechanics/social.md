# Social (`crates/social`)

Individual recognition (C1), resource transfer and aggression/injury
(C3.1-C3.2), bounded interaction history (C3.3), and an observational-
learning/imitation hook (C3.4). Describes the code as it exists today.

## What's actually implemented

- `RecognitionMemory` is bounded, per-individual memory of *appearances*
  it has perceived — "have I seen this one before, and how
  often/recently," nothing more. This is deliberately not "trust" or
  "friendship"; recognition carries no judgment, only encounter
  history. Whatever higher-level social behavior gets built on top of
  it later is free to interpret that history — this module doesn't.
- **Appearance-based, not ID-based.** This used to take another
  individual's real `IndividualId` directly — an internal
  administrative identifier no sensory system could ever perceive,
  which violated this project's "no omniscient inhabitants" boundary
  (found during the C4 semantic-shortcut review). It now takes a
  `biology::AppearanceSignature` — an 8-value signature deterministically
  derived from an individual's externally-visible traits
  (`biology::derive_appearance_signature`), matched by Euclidean
  distance rather than exact equality, mirroring how
  `communication::VocalSignal` already handles the same "perceivable
  signature, not a database key" requirement for sound.
  - Two individuals with similar-enough appearances fall within
    `RecognitionConfig::similarity_threshold` of each other and are
    genuinely indistinguishable to this memory — recording an encounter
    with one reinforces the same entry as the other. This is
    intentional: perfect recognition-by-appearance isn't physically
    plausible, and occasional misrecognition is more honest than silent
    ID-based perfection.
- `record_encounter(appearance, tick)`:
  - If an existing entry is within `similarity_threshold` of
    `appearance` (ties broken by smallest distance), **reinforces** it:
    increments `encounter_count`, bumps `last_seen_tick`.
  - If nothing matches and there's room (`len() < capacity`), remembers
    `appearance` as a new entry with `encounter_count = 1`.
  - If nothing matches and at capacity, **evicts the least-recently-seen
    entry first** (by `last_seen_tick`, not insertion order or count),
    then adds the new one. Eviction is deterministic — the same
    sequence of encounters always produces the same surviving set,
    never a random or unspecified choice.
- `recognizes(appearance)` / `encounter_count(appearance)` read back
  whether/how much a matching appearance is remembered; both correctly
  return "not recognized" for an appearance that never matched anything
  *or* whose match was evicted — there's no way to distinguish those two
  cases from outside the module, by design (the memory doesn't retain a
  record of who it forgot).

## How to tweak this (recognition)

| To change... | Change this |
|---|---|
| How many appearances one individual can remember at once | `RecognitionConfig::capacity` (default `32`) |
| How forgiving/strict recognition is to imperfect appearance matches | `RecognitionConfig::similarity_threshold` (default `0.15`) — higher merges more distinct individuals together, lower makes near-identical individuals register as separate |
| Which traits contribute to appearance (and therefore to what's recognizable at all) | `biology::derive_appearance_signature` — currently `strength`/`endurance`/`movement_speed`/`sensory_acuity`/`curiosity`/`aggression`/`sociability`/`risk_tolerance` |
| The eviction policy itself (e.g. least-frequently-seen instead of least-recently-seen) | `record_encounter`'s eviction branch — currently `min_by_key(|e| e.last_seen_tick)` |

There is no decay mechanism yet (an entry's `encounter_count` only ever
grows, and `last_seen_tick` only ever advances on reinforcement) — a
forgotten individual is forgotten abruptly on eviction, not gradually.
Decay, if needed, is follow-up work.

**Not yet wired into a real sensory pathway.** `RecognitionMemory` isn't
currently called from any tick loop (`checkpoint_b3_brain_loop.rs`,
`tests/integration/tests/population.rs`, `experiment-runner`) — nothing
yet derives a nearby individual's appearance signature from a real
`senses::Observation`'s visual channel and feeds it in. That wiring was
out of scope for this fix (which closed the *type-signature* violation:
recognition can no longer even compile against a bare `IndividualId`),
and remains a separate, pre-existing integration gap.

## Resource transfer and aggression (`interaction.rs`, C3.1/C3.2)

- `transfer_resources(giver, receiver, amount)` moves up to `amount`
  from `giver.carried_resources()` (added to `biology::BiologicalState`
  for this) to `receiver`. The actual amount moved is
  `amount.min(giver.carried_resources())` — it never fabricates
  resources beyond what the giver actually has, and total resources
  across both individuals are exactly conserved. Either both sides
  update or neither does: a dead giver or receiver rejects the whole
  transfer before touching either side.
- `inflict_injury(victim, amount)` reduces health by `amount`,
  delegating entirely to `BiologicalState::adjust_health`'s existing
  zero-floor clamping and death trigger — this module adds no new
  health-bounds logic of its own, just a non-negative-amount guard
  (injury only ever harms; use `adjust_health` directly for healing).

### How to tweak this

| To change... | Change this |
|---|---|
| Whether a transfer amount is validated (currently rejects negative requests) | `transfer_resources`'s `amount < 0.0` guard |
| Injury's magnitude bounds | `inflict_injury`'s `amount < 0.0` guard — upper bound comes from `biology`'s own health clamp, not duplicated here |

## Bounded interaction history (`history.rs`, C3.3)

`InteractionHistory` logs `InteractionRecord { other, kind, tick }`
entries, bounded by `InteractionHistoryConfig::capacity` (default
`64`). Unlike recognition's least-recently-seen eviction, this is
strict **FIFO**: the oldest recorded event is dropped first, because a
history is a log of distinct past events (each interaction is its own
record, even repeated ones with the same individual), not a per-
individual aggregate that gets "refreshed."

### How to tweak this

| To change... | Change this |
|---|---|
| How many past interactions are remembered | `InteractionHistoryConfig::capacity` |
| Eviction policy (currently strict FIFO) | `InteractionHistory::record`'s `self.records.remove(0)` |

## Imitation / observational learning (`imitation.rs`, C3.4)

`imitate(observer, context, observed_action, observed_reward)`
constructs a terminal, single-step pseudo-[`Experience`] from an
observed action+outcome and feeds it through the observer's own
`Brain::learn` — the same learning rule the brain already uses for its
own real experiences, not a separate imitation-specific update rule.
This is architecture-agnostic: it only ever calls the shared `Brain`
trait, never reaches into a concrete brain's internals (no Q-table
poking).

**Resolved:** `ActionKind::Vocalise` was wired into `brain_api::ALL_ACTIONS`
in a later round (the C2 follow-up this note originally referenced).
Imitating a vocalisation specifically still isn't demonstrated in this
crate's own test suite (it uses `Ingest` instead) — but the mechanism
itself doesn't care which action it's given, and `Vocalise` is now a
real choosable action for any brain, so this is no longer blocked on
anything.

### How to tweak this

| To change... | Change this |
|---|---|
| How strongly one imitation event changes the policy | Whatever the concrete `Brain`'s own learning-rate config is (e.g. `TabularConfig::learning_rate`) — `imitate` doesn't add a separate imitation-specific weight |
| Whether imitation counts as terminal (single-step) vs. part of a longer trajectory | `imitate`'s `Experience { terminal: true, .. }` construction |

## Interface-driven design: audited, no new trait introduced

Considered whether the eviction policy (recognition/history) or the
interaction primitives should be a swappable trait. Declined for the
same reason as every other single-implementation world rule in this
project (`ecology`'s regeneration formula, `motor`'s legality rules,
`materials`' combine/separate laws): one policy/ruleset is in force for
the whole world at a time, not multiple implementations coexisting
simultaneously like `Brain`/`Transport`/`Storage` genuinely need to.
`imitate` itself deliberately reuses the *existing* `Brain` trait
rather than introducing a new one — that seam already exists and is
sufficient. Revisit only if a real case for coexisting policies arises.
