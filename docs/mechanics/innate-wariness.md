# Innate Wariness (`brain_api::apply_innate_wariness`)

A decision-time veto layer applied after any `Brain` proposes an action
— not a change to brain internals. Describes the code as it exists
today.

## What's actually implemented

`apply_innate_wariness(proposed, stimulus_direction, closing_salience,
risk_tolerance, config, rng)` lives in `crates/brain/api`. It:

1. Does nothing (returns `proposed` unchanged) if `closing_salience <
   config.salience_threshold`, or if `proposed` doesn't move toward
   `stimulus_direction` (only `Move` actions can "approach" anything
   today — a dot product between the move's direction vector and
   `stimulus_direction`, positive = toward).
2. Otherwise computes `veto_probability =
   config.base_override_probability * closing_salience * (1.0 -
   risk_tolerance)`, and with that probability replaces `proposed` with
   `ActionKind::NoOp` — a freeze response. Everything else passes
   through.

`closing_salience` and `stimulus_direction` are **raw, non-semantic
inputs the caller must already have** — this function never looks at
*what* the stimulus is, only a bare 0.0..=1.0 strength and a bearing,
the same convention as `communication::VocalSignal`'s
`acoustic_signature` and `biology::AppearanceSignature`. No production
tick loop computes these yet from a real `Observation` (e.g. tracking a
sensed entity's distance tick-over-tick to derive "closing") — that
wiring is a real, named follow-up, not done here. What's proven here is
the veto mechanism itself, tested directly against a real `Brain`.

**Why this doesn't need to track learning progress itself:** the veto
formula never changes. What changes is how *often* the brain proposes
the approaching action in the first place. A brain that has learned
(through ordinary reward/learning, nothing to do with this function)
that approaching a particular salient thing pays off will propose that
action far more insistently — pushing more approaches through the same
fixed veto rate purely because it's trying so much more often. See
`crates/brain/tabular/tests/innate_wariness_overridability.rs` for the
real, measured proof of this against a trained `TabularBrain`.

`risk_tolerance` (a `biology::Traits` field) was previously inert —
inherited, randomized, serialized, displayed via the observatory API,
but read by zero decision logic anywhere. This is the first real
consumer of it.

## Configuration

`InnateWarinessConfig { base_override_probability, salience_threshold }`
— both plain fields with defaults (`0.6`, `0.2`). To make founders
generally bolder or more skittish as a population, adjust
`base_override_probability`; to change how strong a stimulus has to be
before any wariness kicks in at all, adjust `salience_threshold`.
`risk_tolerance` itself is per-individual (heritable), not global
config — that's the whole point of wiring it in.

## Interface-driven design: no new trait introduced

This is a plain function, not a trait, deliberately: it's a single,
universal post-processing step that applies identically regardless of
which `Brain` implementation proposed the action — there's no second
"wariness strategy" this project has any concrete need for yet. If a
genuinely different wariness model is ever wanted to coexist with this
one in the same running world, that's the point to introduce a trait,
not before.

## Known follow-ups, not done here

- No production tick loop computes real `closing_salience`/
  `stimulus_direction` from sensed entities yet — every `Observation`
  consumer in this project currently uses ad-hoc per-experiment visual
  slots for whatever it specifically needs (e.g. `cooperation_experiment.rs`'s
  nearby-individual signal), and none of them feed that into this
  function yet.
- `biology::Traits::curiosity` and `aggression` have the exact same
  inert-trait problem `risk_tolerance` had before this — confirmed by
  grep, not fixed here (out of scope for this task; each would need its
  own concrete mechanism, same as this one needed to be built from
  scratch for `risk_tolerance`).
