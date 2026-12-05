# Spec: Genesis — Communication and Social Emergence

Depends on `SPEC-survival-learning.md` (sensory/motor system, associative
memory, individual identity) and benefits from, but does not strictly
require, `SPEC-cognitive-evolution.md` (communication can be learned by a
tabular brain too). Status: **not started** — begin only once
`SPEC-survival-learning.md` demonstrates learning works at all; language/
social emergence is an open research outcome, not a guaranteed deliverable
(source doc §26.4, §42 Risk 3).

## Objective

Give individuals the physical capability to produce and hear arbitrary
sounds, observe movement/gesture, and recognize other individuals — with
**no predefined meaning attached to any signal**. Add associative-memory
hooks so an individual can learn that a repeated sound predicts a sensory
outcome, and can learn to produce that sound when doing so improves its
own future outcomes. Add basic social mechanics: repeated-encounter
recognition, imitation, resource transfer, cooperation, and physical
aggression/injury — from which familiarity, trust-like behavior,
cooperation, theft, or conflict may or may not emerge.

Add observational tooling (signal frequency/context/response-probability
analysis, control experiments with signals disabled/randomized) so
emergence claims are falsifiable, not asserted.

## Tech Stack

Same workspace. No speech/audio-processing library — signals are
abstract `acoustic_signature` values with intensity/duration/propagation
properties, not real audio.

## Commands

- `make build`, `make test`, `make lint`
- `make experiment-communication SEED=<n> --signals=on|off` — paired
  control runs for the falsifiability requirement in §26.4.

## Project Structure

```
crates/
  communication/
    signal/             VocalSignal: source_position, acoustic_signature,
                       intensity, duration, propagation
    propagation/          attenuation by distance/environment; no global
                       broadcast
  memory/
    associative/         extend SPEC-survival-learning.md's associative
                       memory to cover sound→outcome associations
    episodic/            bounded episodic records (observation_signature,
                       action, outcome, salience, tick, location)
  social/
    recognition/          repeated-encounter identity tracking
    imitation/             observational learning hook
    interaction/            resource transfer, cooperation, aggression,
                       injury; social interaction history
telemetry/communication-analysis/  signal frequency, context, response
                                  probability, regional divergence,
                                  cross-generation transmission metrics
```

## Code Style

Signals carry no semantic payload in the type system — never
`enum Meaning { Danger, Food }`. Only physical properties:

```rust
pub struct VocalSignal {
    pub source_position: Position,
    pub acoustic_signature: [f32; 8], // or more, per source doc's scaling plan
    pub intensity: f32,
    pub duration_ticks: u16,
}
```

## Testing Strategy

- Unit tests: signal attenuation math; episodic memory bounded eviction;
  social interaction history bounded growth.
- Property-based tests: no individual ever receives a signal with
  implicit meaning attached; recognition state never leaks across
  regions without a valid migration/perception event.
- Scientific tests (mandatory, not optional): paired runs with signals
  enabled vs. disabled/randomized; measure behavioral divergence. A
  recurring sound alone is **not** accepted as evidence of communication;
  report response-probability and cross-generation transmission metrics,
  not a binary "language emerged" claim.

## Boundaries

- **Always:** run the signals-on vs. signals-off/randomized control
  pairing before reporting any communication finding; keep signal
  propagation physically grounded (attenuation, no global broadcast).
- **Ask first:** changing the initial vocal signal count (starts at 8 per
  source doc); adding any form of cross-region knowledge sharing.
- **Never:** provide a global vocabulary database; provide language
  translation between regions; initialize tribes/governments/hierarchies/
  moral systems; hard-code DECLARE_WAR or similar high-level social
  actions — conflict/cooperation must emerge from primitive interactions.

## Success Criteria

1. Individuals can produce and perceive arbitrary vocal signals with no
   predefined meaning; signals attenuate with distance.
2. Individuals can learn sound→outcome associations via existing
   associative memory, and can learn to produce signals that improve
   their own future outcomes.
3. Individual recognition persists across repeated encounters.
4. Resource transfer, cooperation, and aggression/injury mechanics exist
   and produce measurable social interaction history.
5. Regions with signals disabled/randomized are compared against normal
   runs; results (positive or negative) are reported with the metrics
   from §26.4/§35.2, not asserted.
6. No god's-eye semantic shortcuts exist anywhere in sensory/communication
   code (verified by code review against the Boundaries above, not just
   tests).

## Open Questions

- Whether gestures are modeled as a distinct channel from vocal signals
  in this spec or deferred — resolve in Plan phase.
- Initial signal count/intensity/duration ranges — start with the source
  doc's proposed 8 signals, expand only if early experiments warrant it.
- How much of §27/§28 (territorial exclusion, coordinated group conflict)
  is in-scope here vs. an even later spec — propose scoping this spec to
  the *primitives* (aggression, injury, resource defense, group
  cooperation) and treating sustained "warfare" classification as
  observational tooling only, not a system to implement.
