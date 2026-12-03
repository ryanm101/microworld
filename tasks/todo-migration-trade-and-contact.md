# Task List: Trade and Leader-Mediated Inter-Population Contact

Spec: `SPEC-migration-trade-and-contact.md`. Index in
`tasks/plan-migration-trade-and-contact.md`.

**Hard dependency**: `SPEC-colonization-and-migration.md` (real
migration transactions must exist to trigger this) and
`SPEC-energy-and-nutrition.md` (`carried_resources` must carry real
surplus for trade to mean anything) must both be implemented and
committed first. Confirm both are done before starting — if either
isn't, stop and say so rather than building against a spec that
doesn't exist yet in the live code.

---

## C1 — Independent Population-Mood Tally

#### Task C1.1: `social::contact` module, a tally kept separate from chronicle
**Description:** A small rolling tally of real `Strike`/
`social::inflict_injury` events, fed from the same raw per-tick facts
`chronicle::character::SocialDynamics` is fed from — but a wholly
separate instance, same "two independent tallies, same event stream"
shape `social::election::ElectionState`/`chronicle::LeadershipWindow`
already established this session. **Must** have zero dependency on
`chronicle` — prove this with the same "declared dependencies"
mechanical test `crates/chronicle`'s own architectural tests use
(`Cargo.toml` inspection), applied in reverse (this module's Cargo.toml
must not list chronicle as a dependency, and a source-text check should
confirm no `chronicle::` path is ever used in this module's code).
**Acceptance criteria:**
- [ ] A real `Strike`/injury event updates this tally
- [ ] A mechanical test proves zero `chronicle` dependency
**Verification:** `cargo test -p social`
**Dependencies:** None
**Estimated scope:** M

### Checkpoint C1
- [ ] Success Criterion 4 demonstrated
- [ ] Review with human before proceeding to C2

---

## C2 — The Decision Function

#### Task C2.1: Pure `ContactDecision` function
**Description:** `(leader_traits: &biology::Traits, population_mood: <C1's tally type>) -> ContactDecision` where `ContactDecision` is `Friendly | Adversarial`. Weighs the leader's own `aggression`/`risk_tolerance` traits against the real population-mood tally — exact formula is an implementer judgment call (document as placeholder, same discipline as everywhere else in this project).
**Acceptance criteria:**
- [ ] A low-aggression, high-risk-tolerance leader resolves friendly
      measurably more often than a high-aggression leader, proven by a
      real statistical sweep (not asserted from the formula alone)
**Verification:** `cargo test -p social`
**Dependencies:** C1.1
**Estimated scope:** M

#### Task C2.2: No-leader fallback rule
**Description:** A region with no sitting elected leader yet (before
any real election has occurred — a real, reachable state this session's
`social::election::ElectionState` already allows) needs an honest,
documented fallback — not a panic, not a silently-undocumented default.
**Acceptance criteria:**
- [ ] Success Criterion 5: a region with no leader produces a
      documented, deterministic fallback decision
**Verification:** `cargo test -p social`
**Dependencies:** C2.1
**Estimated scope:** S

### Checkpoint C2
- [ ] Success Criteria 1, 5 demonstrated
- [ ] Review with human before proceeding to C3

---

## C3 — Wiring Into a Real Migration Attempt

#### Task C3.1: Intercept a real `RequestMigration` before destination admission
**Description:** Wire the decision (C2) into region-node's migration
handling (built by `SPEC-colonization-and-migration.md`) — called once
per real migration attempt, before the destination side of
`MigrationCoordinator` proceeds to admit.
**Acceptance criteria:**
- [ ] A real migration attempt triggers a real contact decision, proven
      against real `RegionPopulation`/`MigrationCoordinator` state
**Verification:** `cargo test -p region-node`
**Dependencies:** C2.1, C2.2, real migration wiring from the
colonization spec
**Estimated scope:** M

#### Task C3.2: Friendly → real trade
**Description:** A friendly decision triggers a real
`social::transfer_resources` exchange between the migrant and nearby
destination individuals (same adjacency check
`apply_tick_imitation`/`apply_tick_social_interactions` already use).
**Acceptance criteria:**
- [ ] Success Criterion 2: a real nonzero exchange when the migrant has
      real surplus
**Verification:** `cargo test -p region-node -p social`
**Dependencies:** C3.1
**Estimated scope:** M

#### Task C3.3: Adversarial → real skirmish, transaction aborted
**Description:** An adversarial decision triggers a real
`social::inflict_injury` against the migrant and aborts the migration
transaction — migrant remains in its source region if it survives,
reusing the colonization spec's own transaction-abort handling.
**Acceptance criteria:**
- [ ] Success Criterion 3: real injury + real aborted transaction,
      provable against real state
**Verification:** `cargo test -p region-node -p social -p migration`
**Dependencies:** C3.1
**Estimated scope:** M

### Checkpoint C3
- [ ] Success Criteria 2, 3 demonstrated
- [ ] Review with human before proceeding to C4

---

## C4 — Chronicle Event and Final Review

#### Task C4.1: `chronicle::Event::ContactResolved`
**Description:** Real, read-only record of what happened — same
invariant every other chronicle event keeps.
**Acceptance criteria:**
- [ ] Success Criterion 6
**Verification:** `cargo test -p chronicle -p region-node`
**Dependencies:** C3.2, C3.3
**Estimated scope:** S

#### Task C4.2: Architectural review
**Description:** Confirm: zero chronicle dependency in `social::
contact` (re-verify, don't just trust C1.1's own test); no new damage-
application code path outside `inflict_injury`; no fabricated
resources outside `transfer_resources`'s existing conservation proof.
**Acceptance criteria:**
- [ ] Every claim verified by direct inspection
**Verification:** Code review documented
**Dependencies:** C1-C4 complete
**Estimated scope:** S

### Checkpoint C4 — Spec Complete
- [ ] All 6 Success Criteria from `SPEC-migration-trade-and-contact.md`
      tallied honestly
- [ ] `make build && make test && make lint` clean
- [ ] Human sign-off
