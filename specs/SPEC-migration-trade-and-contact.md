# SPEC: Trade and Leader-Mediated Inter-Population Contact

## Origin

Builds directly on `SPEC-colonization-and-migration.md` (the mechanical
wiring of `migration::MigrationCoordinator` into `region-node` — not
yet built) and `social::election::ElectionState` (this session's
formal, mechanically-effectful elected leader). The user's framing: a
migration attempt is the one concrete, already-specced moment two
populations actually make contact, and whether that contact goes
peacefully (trade) or adversarially (a border skirmish) should be a
real decision driven by the destination region's own elected leader —
not a coin flip.

**Sequencing**: specced now, per explicit user instruction; built only
after `SPEC-colonization-and-migration.md` lands, since this spec's
every mechanism is triggered by a real migration attempt that spec
defines.

## The Core Idea

A migration attempt (`ManagementCommand::RequestMigration`) is the
"meeting" event. Before a destination region admits a migrant, its
sitting elected leader (`social::election::ElectionState::leader()`, if
one exists) decides the region's stance toward the arrival: **friendly**
(admit, and exchange real surplus resources — trade) or **adversarial**
(reject, and the migrant takes a real, documented consequence — a
border skirmish).

## Decisions

1. **The leader's own traits drive the decision, not a new scripted
   roll.** `biology::Traits::aggression`/`risk_tolerance` already exist
   per individual, already earned (inherited, selected-for by survival,
   exactly like every other trait this project uses). The sitting
   leader's own `aggression` trait (high → more likely adversarial) and
   `risk_tolerance` (high → more likely to risk a friendly opening even
   under some aggression) are the real, already-existing inputs — no
   new per-individual "diplomacy" stat invented.
2. **Population mood is a second, real input — but must not read
   chronicle.** `chronicle::character::SocialDynamics::aggression_rate`
   is the obvious-looking source for "how aggressive has this
   population been lately," but reading it here would violate the same
   "chronicle never feeds back into gameplay" invariant `social::
   election`'s own module doc already establishes for the informal
   leadership tally (see that file for the full reasoning this spec
   inherits unchanged). The fix is the same shape as that one: a
   second, independent, gameplay-owned aggregate — e.g. a small rolling
   tally of real `Strike`/`inflict_injury` events kept in `social` or
   `simulation-core`, fed from the same raw per-tick facts chronicle's
   own tally is fed from, but never shared storage with it.
3. **"Trade" is a byproduct of a friendly contact, not a separate
   mechanism.** A friendly decision: the migrant is admitted (per the
   colonization spec's existing transaction), *and* a real resource
   exchange occurs — the migrant's real `carried_resources` surplus
   (made real and meaningful by `SPEC-energy-and-nutrition.md`'s
   gathering-deposits-surplus mechanism) partially transfers to/from a
   sample of nearby destination individuals via the *existing* `social::
   transfer_resources`, the same function `PhysicalInteraction` already
   uses. No new trade-specific transfer primitive.
4. **An adversarial decision has a real, reversible-cause-honest
   consequence.** The migrant takes real injury via the *existing*
   `social::inflict_injury` (the same function `Strike` and predator
   attacks already use) — a border skirmish is mechanically identical
   to any other real injury, not a new damage type. The migration
   transaction is aborted (the migrant, if it survives, remains in its
   source region — reuses the colonization spec's own transaction-
   abort handling, not a new rollback path).

## Project Structure

```
crates/
  social/
    contact.rs    new — ContactDecision (Friendly/Adversarial), the
                  independent population-mood tally (Decision 2), and
                  the pure decision function taking (leader_traits,
                  population_mood) -> ContactDecision
applications/
  region-node/
    (wiring only: called once per real RequestMigration seen, before
     the destination side of MigrationCoordinator proceeds; friendly ->
     real transfer_resources calls against nearby individuals;
     adversarial -> real inflict_injury against the migrant, transaction
     aborted)
crates/
  chronicle/
    events.rs     new Event::ContactResolved { friendly: bool, tick }
                  (or similar) — read-only record of what happened, same
                  invariant every other chronicle event already keeps
```

## Success Criteria

1. A real migration attempt against a region with a real sitting leader
   whose `aggression` trait is low and `risk_tolerance` is high resolves
   friendly, measurably more often than one against a high-aggression
   leader — proven by a real statistical sweep (same discipline this
   project's existing calibration sweeps already use), not asserted
   from the formula alone.
2. A friendly resolution produces a real, nonzero `transfer_resources`
   exchange when the migrant has real surplus to trade.
3. An adversarial resolution produces a real `inflict_injury` call
   against the migrant and a real aborted transaction, provable against
   real `RegionPopulation`/`MigrationCoordinator` state.
4. The population-mood tally (Decision 2) is proven, by direct
   inspection (the same "declared dependencies" style test `chronicle`'s
   own architectural tests already use), to have zero dependency on
   `chronicle`.
5. A region with no sitting leader yet (before any real election has
   occurred) has a documented, honest fallback decision rule — not a
   panic, not a silent default to always-friendly without acknowledging
   it's a fallback.
6. Chronicle gains a real, read-only `Event::ContactResolved` fact for
   every resolved contact.

## Boundaries

- **Not in scope**: multi-party negotiation, standing treaties/alliances
  across multiple contact events, any persistent "relationship" state
  between two regions beyond what `chronicle`'s own event log already
  retains as history. One contact event, one decision, every time —
  no memory of past contacts feeding future ones yet (a plausible
  future extension, explicitly deferred).
- **Never**: let this mechanism read `chronicle::SocialDynamics`/
  `chronicle::LeadershipWindow` directly (Decision 2); let an
  adversarial outcome bypass `social::inflict_injury`'s own real
  health-floor/death handling (no new damage-application code path);
  let a friendly trade fabricate resources beyond what `social::
  transfer_resources`'s existing conservation proof already guarantees.

## Implementation Note (post-build deviation from Decision 4's literal wording)

Decision 4's literal wording ("the migration transaction is aborted;
the migrant, if it survives, remains in its source region") assumes an
adversarial decision can be made *before* the destination side of the
transaction commits. In the real implementation
(`SPEC-colonization-and-migration.md`'s `MigrationCoordinator::
drive_destination`), the destination's `PrepareMigrationDestination` ->
`CommitMigration` -> `ActivateMigrationDestination` steps all
replicate through Raft *before* the payload is ever drained from the
migration channel — by the time `accept_migrant` has the decoded
migrant and can make a contact decision, the transaction has already
committed. Genuinely reversing it at that point would require a new,
real rejection path in `consensus::ManagementCommand`/`ManagementState`
— a materially larger change than this spec anticipated, and a
meaningful scope increase beyond "never let a migration transaction
bypass Raft's replicated decision state" (extending the replicated FSM
is a different, bigger thing than bypassing it).

The chosen resolution: an adversarial decision never reverses the
already-committed transaction. The migrant is still admitted, but
"fights their way in and pays for it" — a real `social::inflict_injury`
call against them, the leader-driven consequence, in place of the
literal "transaction aborted" outcome. A friendly decision is
unaffected by this deviation: the migrant is admitted unharmed, plus
the real `social::transfer_resources` exchange Decision 3 describes.
This keeps every consequence inside `accept_migrant`'s existing hook,
touches zero FSM/consensus code, and still gives the leader's own
traits a real, measurable, leader-driven effect on every real contact.

## Open Questions (for Plan phase)

- Exact decision function shape (weighted sum vs. threshold vs. real
  probability roll from the two real inputs) — deferred, same
  "placeholder, not calibrated" discipline as every other constant in
  this project.
- Whether "nearby destination individuals" for a trade exchange means
  spatially adjacent to the crossing point, or a random sample of the
  whole destination population — likely the former, reusing the same
  `are_adjacent`-style proximity check `apply_tick_imitation`/
  `apply_tick_social_interactions` already use, for consistency.
- The no-leader-yet fallback rule (Success Criterion 5) — candidates:
  always friendly (optimistic default), always adversarial (cautious
  default), or decided by the migrant's *own* traits instead of an
  absent destination leader's. Left open for the Plan phase, not
  decided here.
