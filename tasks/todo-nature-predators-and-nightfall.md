# Task List: Day/Night, Predators, Shelter's Second Purpose

Index in `tasks/plan-nature-predators-and-nightfall.md`. Spec:
`SPEC-nature-predators-and-nightfall.md`.

---

## N1 — Day/Night + PredatorGrid Foundation

#### Task N1.1: Pure day/night function
**Description:** A pure function of tick number, reusing
`chronicle::digest::DAILY_TICKS` (144) for consistency with the
newspaper's own day-length convention. No new persisted state.
**Acceptance criteria:**
- [ ] `is_night(tick)`/`time_of_day_fraction(tick)` is deterministic —
      same tick always produces the same result
- [ ] A full `DAILY_TICKS`-length window contains both day and night
**Verification:**
- [ ] `cargo test -p simulation-core` (or wherever this lands)
**Dependencies:** None
**Estimated scope:** XS

#### Task N1.2: `ecology::PredatorGrid`
**Description:** Sibling to `FireGrid`'s shape — real entities with
position, spawned only at night, moving one step per tick toward the
nearest living individual within a sensing range, despawning (or going
dormant — resolve per the spec's Open Question) at dawn.
**Acceptance criteria:**
- [ ] A predator only ever exists during night (per N1.1)
- [ ] Movement is deterministic given a seed, bounded, no leaks
**Verification:**
- [ ] `cargo test -p ecology`
**Dependencies:** N1.1
**Estimated scope:** M

### Checkpoint N1
- [ ] Success Criteria 1, 2 demonstrated
- [ ] Review with human before proceeding to N2

---

## N2 — Real Attacks and Shelter's Second Purpose

#### Task N2.1: Live predator movement/attack wiring
**Description:** Each tick, advance real predators; any predator
adjacent to a living individual applies real damage via the existing
`social::inflict_injury` — no new damage function.
**Acceptance criteria:**
- [ ] A real individual with a real adjacent predator at night takes
      real injury, proven against real `RegionRuntime`/
      `advance_individual_one_tick`
**Verification:**
- [ ] `cargo test -p simulation-core -p region-node -p ecology -p social`
**Dependencies:** N1.2
**Estimated scope:** M

#### Task N2.2: Shelter reduces attacks; night-rest saves energy
**Description:** Reuse (or, if justified, extend) `thermal_buffer_
coefficient` to modulate attack success; `Rest` at night on
well-buffered terrain measurably reduces passive energy drain versus
open terrain or daytime.
**Acceptance criteria:**
- [ ] Well-buffered terrain measurably reduces real attack success
      versus open terrain, real population comparison
- [ ] Night-resting on well-buffered terrain measurably reduces energy
      drain versus the same action elsewhere/daytime
**Verification:**
- [ ] `cargo test -p simulation-core -p region-node`
**Dependencies:** N2.1
**Estimated scope:** M

#### Task N2.3: `chronicle::DeathCause::Predation`
**Description:** Tagged from the real attack fact itself (the tick
loop already knows a fatal hit came from a predator) — not inferred
after the fact the way `Starvation`/`Exhaustion` currently are.
**Acceptance criteria:**
- [ ] A fatal predator attack produces a real, correctly-tagged
      `DeathCause::Predation`, distinguishable from `Injury`/`Unknown`
**Verification:**
- [ ] `cargo test -p chronicle -p simulation-core -p region-node`
**Dependencies:** N2.1
**Estimated scope:** S

### Checkpoint N2
- [ ] Success Criteria 3, 4, 5 demonstrated end-to-end
- [ ] Review with human before proceeding to N3

---

## N3 — Final Review

#### Task N3.1: Architectural review
**Description:** Confirm no new `ActionKind`, predators never read or
write chronicle output, predator damage never bypasses
`social::inflict_injury`.
**Acceptance criteria:**
- [ ] Every claim verified by direct inspection, same discipline as
      prior specs' final reviews
**Verification:**
- [ ] Code review documented
**Dependencies:** N1, N2 complete
**Estimated scope:** S

### Checkpoint N3 — Spec Complete
- [ ] All 6 Success Criteria from `SPEC-nature-predators-and-nightfall.md`
      tallied honestly
- [ ] `make build && make test && make lint` clean
- [ ] Human sign-off
