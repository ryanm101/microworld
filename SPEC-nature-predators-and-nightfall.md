# Spec: Genesis — Day/Night Cycle, Predators, and Shelter's Second Purpose

Depends on `SPEC-survival-learning.md` (senses/motor/biology foundation),
`SPEC-discovery-and-chronicle.md` (chronicle's `Event`/`DeathCause`,
`social::inflict_injury` — reused here, not reinvented), and
`SPEC-thermal-and-shelter.md` (terrain's `thermal_buffer_coefficient` —
this spec investigates whether to reuse it or add a sibling). Status:
**not started**. This is the "Nature" work `SPEC-discovery-and-
chronicle.md`'s Open Questions explicitly deferred ("a real, bigger
blast-radius item... its own design pass"), now picked up at the
user's explicit choice of the larger scope (real predator agents, not
an abstract hazard roll).

This also closes a loop from this project's very first corpse-
retention design decision this session: "let dead individuals provide
fear — depending on death/location — e.g. if killed by a predator...
starvation/old age should have no such effect." `DeathCause` already
exists with a documented `Unknown` fallback for genuinely ambiguous
deaths (see `crates/chronicle/src/events.rs`) — but there has never
been a real predator mechanism to produce an actual predation death.
This spec is what finally makes that original intention real rather
than aspirational.

## Objective

Three related additions, in dependency order:

1. **Day/night cycle (environmental, not a new entity):** a pure
   function of tick number — no new simulation state, no new config
   field on anything persisted — reusing `chronicle::digest::
   DAILY_TICKS` (144, already the project's defined "one day") for
   consistency with the newspaper's own day-length convention.

2. **Real predator agents (the genuinely new mechanic):** physical
   entities with real positions that move and can attack, spawned at
   night, despawned at dawn. **Not** `Brain`-trait learning agents —
   predators are an environmental hazard, not a second studied
   population; this project's "skills emerge from senses, never
   granted" principle governs the population being studied, not every
   moving thing in its world (the reference project's own "Nature" is
   similarly non-learning: storms and droughts are scripted periodic
   events, not agents with policies). Movement and attack logic are
   therefore allowed to be simple and deterministic — the discovery
   constraint that matters here is on the **individuals' own response**
   (fleeing, sheltering), which must emerge from existing `Move`/`Rest`
   primitives and the real reward consequence of a real attack, never
   a scripted "flee from predator" action or a granted "predators are
   dangerous" fact.

3. **Shelter's second purpose:** terrain that already buffers thermal
   swings (`TerrainType::thermal_buffer_coefficient`,
   `SPEC-thermal-and-shelter.md`) also plausibly reduces predator
   detection/attack success (dense cover hides as well as it insulates)
   — investigate whether to reuse that exact coefficient or add a
   distinct one (see Open Questions; default hypothesis is reuse, for
   the same "don't invent two separate numbers without a real reason
   to" discipline this project applies everywhere else). Resting in
   shelter at night should also measurably reduce passive energy drain
   — a real, rewarded biological outcome from an existing action
   (`Rest`) in an existing-terrain-derived condition, not a new action.

## Tech Stack

Same Rust workspace. No new crate. Extends `crates/ecology` (a new
`PredatorGrid`/predator-entity structure, sibling to `FireGrid`'s
runtime-created-not-world-gen-placed shape), `crates/simulation-core`
(day/night query, real predator movement/attack wiring into the live
tick loop, night-rest energy modifier), `crates/social` (reusing
`inflict_injury` directly — no new damage function), and
`crates/chronicle` (`DeathCause::Predation`, a new `Event` variant for
a survived/fatal attack).

## Project Structure

```
crates/
  simulation_core or a new small module/time.rs:
    is_night(tick) -> bool / time_of_day_fraction(tick) -> f32, a pure
    function reusing chronicle::digest::DAILY_TICKS — no new persisted
    state, computed fresh from tick every time.
  ecology/
    predators.rs (new, sibling to fire.rs): PredatorGrid — real
    predator entities (position, maybe a simple "alive/despawned"
    flag), spawned near the population at night (your call on exact
    spawn trigger/density — Plan-phase, documented placeholder, same
    discipline as every other uncalibrated constant), despawned at
    dawn. A real per-tick advance_all()-style movement step: move one
    tile toward the nearest living individual within some sensing
    range (reuse geography/position math already used for forage-
    signal direction, don't invent new vector math).
  simulation_core/src/lib.rs:
    A new population-wide pass (same shape as apply_tick_social_
    interactions/apply_tick_communication/apply_tick_imitation): each
    tick, advance real predators, and for any predator now adjacent to
    a living individual, apply real damage via the EXISTING
    social::inflict_injury (not a new damage function) — modulated by
    terrain's shelter coefficient (reusing thermal_buffer_coefficient
    unless Open Questions' investigation finds a real reason not to).
    Rest's passive energy drain gets a real, terrain-and-night-
    conditional reduction.
  chronicle/
    DeathCause gains Predation (events.rs's infer_death_cause needs a
    real, honest signal to distinguish this from Injury/Unknown — a
    predator attack is a specific, identifiable InteractionKind-style
    fact your wiring can tag, not inferred after the fact the way
    Starvation/Exhaustion currently are).
```

## Code Style

Predators are plain position-and-state data, never routed through the
`Brain`/`ActionKind` machinery that governs the studied population —
they are world state, like a `FireGrid` entry or a `ForagingGrid`
patch, not a second population. No new `ActionKind` for fleeing,
sheltering, or anything else an individual might do about a predator —
if `Move`-ing away or `Rest`-ing in better-buffered terrain turns out
to measurably help survival (because it really does, mechanically),
that's an emergent consequence a brain can learn, not something this
spec grants as knowledge.

## Testing Strategy

- Unit: `is_night`/`time_of_day_fraction` against known tick values
  (deterministic, same input always same output); `PredatorGrid`
  spawn/despawn/movement mirroring `FireGrid`'s own test shapes
  (bounded, deterministic given a seed, same hand-rolled PRNG
  discipline — no new `rand` dependency).
- Integration: a real individual with a real predator adjacent at
  night takes real injury via the exact same `social::inflict_injury`
  path `Strike` already uses — proven against real `RegionRuntime`/
  `advance_individual_one_tick`, not a synthetic fixture only. A real
  individual on well-buffered terrain is measurably less likely to be
  successfully attacked than one on open terrain, same real-population
  comparison discipline `SPEC-thermal-and-shelter.md`'s own fire-vs-no-
  fire test already used.
- Honest reporting: same discipline as tool-use/communication/fire-
  starting — if founders never actually learn to avoid predators or
  seek shelter at night within realistic tick counts (a real
  possibility given the project's own repeated finding this session
  that multi-step/delayed-consequence learning is hard under flat
  epsilon-greedy exploration, even with eligibility traces), say so
  plainly; this spec's job is to make the mechanism real, not to
  guarantee a learned response.

## Boundaries

- **Always:** route predator damage through the existing
  `social::inflict_injury` function, never a new damage path; keep
  predators outside the `Brain`/`ActionKind` system entirely.
- **Ask first:** any new `TerrainType`; a separate
  `predator_exposure_coefficient` distinct from `thermal_buffer_
  coefficient` (default to reusing the existing one unless the Plan
  phase finds a concrete physical reason two different terrains should
  rank differently for warmth vs. concealment); spawning predators
  during the day or any mechanic beyond a simple night-only presence.
- **Never:** give predators a learned policy or let them observe/adapt
  to population behavior (they are an environmental hazard, not a
  second studied species); implement `FLEE`/`SEEK_SHELTER`/`HIDE` as a
  new `ActionKind` — any protective behavior must emerge from `Move`/
  `Rest` already existing; let a predator's existence or behavior be
  gated on chronicle output (chronicle still only ever reads, per every
  prior spec's Boundaries).

## Success Criteria

1. A pure, deterministic day/night function exists, reusing
   `DAILY_TICKS` for consistency with the newspaper's own day-length
   convention.
2. Real predator entities exist, spawn only at night, move toward
   nearby individuals, and despawn at dawn — proven real and bounded,
   not a stub.
3. A predator adjacent to a living individual inflicts real damage via
   the existing `social::inflict_injury` path, with a measurable
   reduction in attack success/frequency on well-buffered terrain
   versus open terrain.
4. Resting on well-buffered terrain at night measurably reduces
   passive energy drain versus the same action on open terrain or
   during the day.
5. `DeathCause::Predation` exists and is produced by a real, tagged
   fact from the attack itself (not inferred after the fact), closing
   the original "fear from predator death" design intention from this
   session's very first corpse-retention work.
6. Code review confirms no new `ActionKind`, predators never read or
   write chronicle output, and predator damage never bypasses the
   existing `inflict_injury` path.

## Open Questions

- **Exact spawn trigger/density/sensing range for predators** —
  Plan-phase calibration placeholders, same discipline as every other
  uncalibrated constant this session.
- **Shared vs. separate shelter coefficient** — default to reusing
  `thermal_buffer_coefficient`; resolve at Plan-phase start whether any
  terrain's thermal-buffering and predator-concealment properties
  plausibly diverge enough to justify a second number.
- **Does a predator "despawn" or "die" at dawn, or persist and simply
  stop moving/attacking until the next night?** Either is defensible;
  resolve at Plan-phase start based on whichever is cheaper to
  implement correctly (bounded state, no leaks) rather than which is
  more "realistic."
- **Multiple predators per individual, or one-at-a-time?** Start
  simple (one predator can target one individual at a time) unless a
  real reason to do otherwise emerges during implementation.
