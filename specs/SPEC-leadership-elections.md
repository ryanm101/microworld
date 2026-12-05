# SPEC: Formal Leadership Elections

## Origin

A direct follow-on to `SPEC-discovery-and-chronicle.md`'s "simulated
informal leadership" Open Question, which deliberately stopped short of
a mechanical leader: `chronicle::LeadershipWindow`/`most_imitated()`
only ever tallies and narrates, by explicit design (`chronicle::
leadership`'s module doc, "Read-only, measurement-only"). This spec is
the user's explicit decision to go further: a real, mechanically-
effectful elected leader, modeled loosely on a fixed-term parliamentary
system (a literal UK-style 4-year term) with a rebellion mechanism that
can trigger an early re-election.

## Decisions (interviewed directly with the user)

1. **Leader powers: real mechanical effect, not pure observability.**
   A sitting leader's demonstrated actions carry extra weight in
   others' imitation learning (`social::LEADER_IMITATION_BONUS`,
   applied inside `simulation_core::apply_tick_imitation`).
2. **Rebellion trigger: the leader losing the imitation lead.** A
   challenger who sustains a real lead over the sitting leader (by at
   least `social::REBELLION_MARGIN`, for at least `social::
   REBELLION_SUSTAIN_OBSERVATIONS` consecutive evaluations) deposes
   them immediately, independent of term length.
3. **Term length: a literal 4 real-world years**, mapped onto this
   project's established `144`-ticks-per-day convention —
   `social::TERM_LENGTH_TICKS = 4 * 365 * 144 = 210_240`. Most live runs
   observed so far span only a few thousand ticks, so the rebellion
   path is expected to be the common real trigger in practice; full
   term completion is the rare, honest-to-the-analogy case.

## Architectural boundary preserved: two independent tallies

`chronicle::LeadershipWindow` (informal, narration-only) and
`social::election::ElectionState` (formal, mechanically-effectful) are
fed from the same real event stream (`simulation_core::
apply_tick_imitation`'s per-tick `Vec<IndividualId>`) but never share
storage, and chronicle gains no new dependency or feedback path. See
`crates/social/src/election.rs`'s module doc for the full reasoning.

## Deliberate, explicit exception to Success Criterion 6

`SPEC-discovery-and-chronicle.md`'s Success Criterion 6 forbade the
newspaper from ever naming a political institution the simulation
didn't really have (`Democracy`/`Dictatorship`/`Oligarchy`/`Leader`).
That rule predates this spec, when "informal influence" had no
mechanical reality. The user explicitly chose to override it for this
one case, now that a real elected leader exists — see `crates/
chronicle/src/narrator.rs`'s `no_forbidden_political_institution_label_
appears_in_any_narrated_sentence` test and its surrounding comment for
the documented history. `Democracy`/`Dictatorship`/`Oligarchy` remain
forbidden — nothing in this project models a *system* of government,
only a single earned leadership role.

## What was built

- `crates/social/src/election.rs`: `ElectionState`, `ElectionOutcome`,
  `TERM_LENGTH_TICKS`, `LEADER_IMITATION_BONUS`, `REBELLION_MARGIN`,
  `REBELLION_SUSTAIN_OBSERVATIONS` — a plain state machine, 9 unit
  tests covering first election, momentary vs. sustained rebellion,
  leader death (succession), term completion, and rebellion-vs-term-
  expiry priority.
- `simulation_core::apply_tick_imitation` takes a new `current_leader:
  Option<IndividualId>` parameter; `leader_boosted_reward` (a small,
  independently unit-tested pure function) scales a leader's
  demonstrated reward for both the salience comparison and the actual
  `imitate()` learning call.
- `chronicle::Event::LeadershipChanged` / `LeadershipChangeReason`: a
  real, narratable fact chronicle only records — never reads `social::
  election` itself.
- `region-node`: `RegionPopulation.election: social::ElectionState`,
  fed from the same tick-loop imitation pass that already feeds
  `leadership_window`; every real `ElectionOutcome` other than
  `NoChange` is recorded as a real `Event::LeadershipChanged`.

## Known limitation

Same documented status as `leadership_window`: `election` lives only in
`region-node`'s live process memory, not in any checkpoint. A restart
loses the sitting leader and tally; a new leader is (re-)elected from
scratch. Acceptable for this first pass.

## Placeholders, not calibrated

`LEADER_IMITATION_BONUS` (1.5), `REBELLION_MARGIN` (5), `REBELLION_
SUSTAIN_OBSERVATIONS` (3) — same documented status as every other
threshold constant in this project. Revisit against a real measured
run once elections are actually observed firing in the live cluster.
