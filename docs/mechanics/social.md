# Social (`crates/social`)

Individual recognition via repeated-encounter tracking. Describes the
code as it exists today — this is a first slice (C1 in
`tasks/todo-communication-social.md`); imitation, resource transfer,
cooperation, and aggression/injury are follow-up work (C3+), not built
yet.

## What's actually implemented

- `RecognitionMemory` is bounded, per-individual memory of *other*
  individuals it has perceived — "have I seen this one before, and how
  often/recently," nothing more. This is deliberately not "trust" or
  "friendship"; recognition carries no judgment, only encounter
  history. Whatever higher-level social behavior gets built on top of
  it later is free to interpret that history — this module doesn't.
- `record_encounter(individual, tick)`:
  - If `individual` is already known, **reinforces** the existing
    entry: increments `encounter_count`, bumps `last_seen_tick`.
  - If unknown and there's room (`len() < capacity`), remembers it as a
    new entry with `encounter_count = 1`.
  - If unknown and at capacity, **evicts the least-recently-seen entry
    first** (by `last_seen_tick`, not insertion order or count), then
    adds the new one. Eviction is deterministic — the same sequence of
    encounters always produces the same surviving set, never a random
    or unspecified choice.
- `recognizes(individual)` / `encounter_count(individual)` read back
  whether/how much an individual is remembered; both correctly return
  "not recognized" for an individual that was never encountered *or*
  was evicted — there's no way to distinguish those two cases from
  outside the module, by design (the memory doesn't retain a record of
  who it forgot).

## How to tweak this

| To change... | Change this |
|---|---|
| How many individuals one individual can remember at once | `RecognitionConfig::capacity` (default `32`) |
| The eviction policy itself (e.g. least-frequently-seen instead of least-recently-seen) | `record_encounter`'s eviction branch — currently `min_by_key(|e| e.last_seen_tick)` |

There is no decay mechanism yet (an entry's `encounter_count` only ever
grows, and `last_seen_tick` only ever advances on reinforcement) — a
forgotten individual is forgotten abruptly on eviction, not gradually.
Decay, if needed, is follow-up work.

## Interface-driven design: audited, no new trait introduced

Considered whether the eviction policy should be a swappable trait.
Declined for the same reason as every other single-implementation
world rule in this project (`ecology`'s regeneration formula,
`motor`'s legality rules, `materials`' combine/separate laws): one
eviction policy is in force for the whole world at a time, not
multiple implementations coexisting simultaneously like `Brain`/
`Transport`/`Storage` genuinely need to. Revisit only if a real case
for coexisting policies arises.
