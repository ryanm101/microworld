# SPEC: Energy-Capacity Nutrition Model and Real Cooperative Sharing

## Origin

Grew directly out of investigating why so many deaths are tagged
`DeathCause::Unknown`. Root cause, traced precisely against the live
code (`crates/biology/src/metabolism.rs`,
`crates/simulation-core/src/lib.rs::apply_tick_biology`): hunger rises
by a flat amount every tick, unconditionally; energy drains by a flat
amount every tick, unconditionally; the *only* thing that reverses
either is a successful personal `Ingest`. Since both deficits share
that one cause, by the time either crosses its own damage-onset
threshold the other usually has too — `infer_death_cause` then can't
honestly pick one over the other and (correctly) says `Unknown` rather
than guess. The user's proposed model fixes this at the design level,
not just the bookkeeping level: food governs a *ceiling* (max energy
capacity), and that ceiling collapsing to zero **is** starvation —
one real cause, directly reversible by food, exactly matching the
standard the user named explicitly: "the cause of death is the thing
that if reversed would save them."

While tracing this, a second, independent gap surfaced: `social::
transfer_resources` (the only existing "sharing" mechanic) moves
`carried_resources` — a stat with **zero connection** to hunger/energy,
and which nothing in the live `region-node` binary ever deposits into
in the first place (confirmed: the only non-test code that increments
it lives in the separate `experiment-runner` research harness, never
in the deployed simulation). Every real `PhysicalInteraction` observed
in this project's live runs has transferred exactly zero, always.
Cooperation cannot prevent starvation today even in principle. This
spec fixes that too, since the fix is the same shape: make the shared
resource real food-backed surplus, and make sharing it actually restore
the receiver's energy capacity.

## Decisions (interviewed with the user)

1. **Hunger stays as a sensed signal, not a killer.** Hunger continues
   to rise/fall exactly as today (flat per-tick rise, reduced by
   `Ingest`) and the brain continues to observe it (`senses::sense`
   unchanged) — foraging-seeking behavior is undisturbed. Hunger's
   *direct* starvation-damage curve (`metabolism::apply_metabolic_
   consequences`'s current `starved` branch) is removed; all food-
   related death flows through the new energy-capacity model instead.
2. **Max energy capacity hitting exactly 0 is death**, full stop — not
   a two-step "capacity hits 0, then current energy must also drain."
   While capacity is above 0, current energy always has a floor above
   zero (never literally empty); once capacity itself reaches 0, that
   is the fatal event, pinned to one exact tick.
3. **This spec also covers cooperative sharing** (the user's item 5):
   real food-backed surplus, shareable, and actually restorative of
   the receiver's energy capacity. Items 6/7 (migration+trade,
   inter-population contact/conflict) are a separate spec — see
   `SPEC-migration-trade-and-contact.md`.

## The Model

### Two energy quantities, not one

- **`energy` (current)** — same field as today, `0.0..=1.0`, but now
  bounded above by `energy_capacity` instead of a fixed `1.0`. Behaves
  like stamina: drained by passive metabolism and action costs exactly
  as today, restored by `Rest` (new — see below).
- **`energy_capacity` (new field on `BiologicalState`)** — `0.0..=1.0`,
  starts at `1.0` for a founder/newborn. Governed by food, not by
  rest. Depletes slowly on sustained hunger (mirrors today's
  `starvation_curve` shape, applied to capacity instead of health);
  restored by a successful `Ingest`, proportional to food consumed,
  capped at `1.0`. `energy` is clamped to `min(energy, energy_capacity)`
  on every write to either field, so current energy can never exceed
  the real nutritional ceiling.

### Rest restores energy, bounded by capacity

`Rest` no longer merely pays a (possibly reduced) passive drain — it
actively restores `energy` toward `energy_capacity`, at a rate gated by
shelter:

- **Sheltered** (reuses `geography::TerrainType::thermal_buffer_
  coefficient()`, the same real per-tile buffering value Task N2.2
  already wired for predator defense and night-rest energy savings —
  no new terrain concept): a full night's `Rest` restores `energy` to
  `energy_capacity` exactly.
- **Unsheltered**: restores at a markedly slower rate, with real
  per-tick randomness (seeded deterministically, same `splitmix64`-
  style approach `food_burns_near_fire` already established) so an
  unsheltered rest lands somewhere in a documented band (e.g. half to
  three-quarters of a full sheltered refill) rather than a fixed
  fraction — "some level of RNG," per the user's own framing.
- Both cases: restoration is capped at `energy_capacity`, never
  above it — a starving individual's rest can only ever bring them
  back up to their own (possibly already-reduced) ceiling, not to a
  full `1.0`.

### Why this disambiguates death cleanly

- `DeathCause::Exhaustion` (momentary, Rest/shelter-reversible) no
  longer exists as a separate killer — ordinary tiredness can no
  longer directly kill, since `Rest` always eventually restores
  `energy` up to whatever `energy_capacity` currently allows. The
  *only* remaining way `energy` reaches zero is `energy_capacity`
  itself having already reached zero.
- `DeathCause::Starvation` becomes the single unambiguous cause for
  every death this model produces outside `Injury`/`Predation`/
  `OldAge`: `energy_capacity == 0.0`. No more simultaneous-threshold
  ambiguity — there is only one threshold left to cross.

## Real cooperative sharing

- `BiologicalState::carried_resources` (already exists, already has a
  transfer mechanic — `social::transfer_resources`/`PhysicalInteraction`
  — but is never populated in live play) becomes real: a successful
  `Ingest` that yields *more* than this individual's own immediate
  need deposits the real surplus into `carried_resources` — reusing
  the existing field and existing transfer mechanic rather than
  inventing a new one. `SPEC-communication-social.md §27/C3.1`'s
  original doc comment on this field already anticipated exactly this
  ("a gathered quantity awaiting voluntary transfer") — this spec is
  the gap-closing task that finally wires the gathering side, matching
  this project's established "declared but not implemented" pattern
  from earlier in this session.
- `social::transfer_resources`'s receiving side gains a real
  consequence: received `carried_resources`, if the receiver chooses
  to consume it (a `None`-tool-cost `Ingest`-like conversion, exact
  mechanism left to the Plan phase), restores `energy_capacity` the
  same way a personal `Ingest` does. This is the real fix for "would
  food sharing have saved them" — after this spec, yes, mechanically,
  it can.
- **Learning, not scripting** (the user's "population should be able
  to learn to cooperate"): no new scripted sharing trigger. The
  existing reward model (`biology::calculate_reward`) already values a
  restored `energy`/`hunger` delta; once sharing can *actually* produce
  that delta for the receiver, and giving away real surplus has a real
  (small, documented) opportunity cost for the giver, whether
  `PhysicalInteraction`-as-sharing gets reinforced is left to the
  existing SARSA(λ)/imitation machinery this project already built —
  exactly the same "earned, not asserted" discipline every other
  learned behavior in this project follows.

## Success Criteria

1. A real individual denied food for a sustained period has their
   `energy_capacity` measurably decline, proven against real
   `apply_tick_biology` calls, not asserted by inspection.
2. A real individual who successfully `Ingest`s has `energy_capacity`
   measurably recover (capped at `1.0`).
3. A real sheltered `Rest` over a full simulated night restores
   `energy` to the individual's current `energy_capacity`; a real
   unsheltered `Rest` restores measurably less, with documented
   randomness bounds, never fully.
4. An individual whose `energy_capacity` reaches exactly `0.0` dies
   with `DeathCause::Starvation` on that exact tick — no `Unknown`
   fallback reachable through this pathway.
5. A real individual with real foraged surplus can, through a real
   `PhysicalInteraction`, restore a real starving neighbor's
   `energy_capacity` — proven end-to-end through a real tick, the same
   discipline every other mechanic in this project already proves
   itself against.
6. `chronicle`'s existing `Unknown`-death fraction, re-measured against
   this model on the same kind of long live run this session already
   ran, drops substantially — not asserted, measured.

## Boundaries

- **Not in scope**: `thirst` (a separate existing field with its own
  TODO status, untouched here); any change to `Injury`/`Predation`/
  `OldAge` death attribution (already unambiguous, already correct);
  any new UI/chronicle narration beyond what already exists (the
  `Starvation` narration sentence already exists and needs no change).
- **Never**: let `energy_capacity` recover from anything other than
  real food (`Rest` must never restore capacity, only current energy —
  conflating the two would silently resurrect the ambiguity this spec
  exists to remove); let a giver's `transfer_resources` call fabricate
  resources beyond their own real `carried_resources` balance (already
  guaranteed by the existing function's own conservation proof — reuse
  it, don't reimplement it).

## Open Questions (for Plan phase)

- Exact `energy_capacity` depletion curve shape/rate — reuse
  `metabolism::DeficitCurve`'s existing shape (same `damage_coefficient`/
  `damage_exponent` pattern already calibrated-as-placeholder for
  health damage) rather than inventing a new curve family.
- Exact surplus-deposit rule (what counts as "more than immediate
  need," so founders don't instantly hoard their first bite) —
  deferred to Plan phase, same "placeholder, not calibrated, documented
  as such" discipline as every other constant in this project.
- Exact unsheltered-rest RNG band — the user's own suggested range
  ("maybe 1/2 - 3/4 full") is a reasonable starting placeholder, final
  value deferred to a real measured sweep against the survival-margin
  test, matching this project's established calibration discipline.
