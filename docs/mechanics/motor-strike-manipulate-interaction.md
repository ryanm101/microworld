# Strike, Manipulate, Physical Interaction (`crates/motor`)

Three primitive actions added to `motor::ActionKind`, following the
exact same "world/tick-loop decides, `motor` only names the intent"
pattern already established by `Ingest` (whose real food-consumption
consequence lives in `ecology::ForagingGrid`, not in `motor` itself).

## What's actually implemented

- `ActionKind::Strike(Direction)`, `ActionKind::Manipulate`,
  `ActionKind::PhysicalInteraction` — three new variants, appended at
  the end of the enum and of `brain-api::ALL_ACTIONS` (now 27 entries,
  up from 21), preserving every previously-assigned Q-table index.
- `motor::evaluate_action_with` treats all three the same as `Rest`/
  `NoOp`: legal for any living individual, never changes position.
  `motor` has no dependency on `social`/`materials`/`reproduction` (by
  design — see those crates' own interface-design audits), so it
  cannot and does not decide the actual consequence.
- The real consequence-wiring pattern is demonstrated in
  `tests/integration/tests/primitive_action_consequences.rs`:
  - **Strike** → a tick loop that finds a living adjacent target calls
    `social::inflict_injury(victim, amount)` directly. No target, no
    effect — there is no implicit "strike whatever is nearest."
  - **Manipulate** → a tick loop with two carried/adjacent materials
    calls `materials::combine(a, b)` directly. Nothing to combine,
    no result.
  - **PhysicalInteraction** → NOT a `Mate` action. It's the behavioral
    *precondition* a tick loop requires — conception is only even
    attempted when **both** individuals chose `PhysicalInteraction` in
    the same tick while adjacent. `reproduction::can_conceive`'s
    existing pure biological gate (alive/not-pregnant/fertility
    threshold) still applies on top — choosing the action is necessary
    but never sufficient.

**This is a demonstrated pattern, not a rewiring of every existing tick
loop.** None of `checkpoint_b3_brain_loop.rs`, B5.2's `population.rs`,
or any `experiment-runner` tick loop currently issues `Strike`/
`Manipulate`/`PhysicalInteraction` as part of its own logic — the
action variants exist and are legal, and the consequence functions they
should call are proven correct, but nothing yet drives a real
population through them end-to-end. Wiring one of those loops to
actually let a brain choose these actions is real follow-up work.

## How to tweak this

- Injury/combination magnitudes are decided entirely by the caller
  (`inflict_injury`'s `amount` parameter, `combine`'s own fixed
  mass/sharpness/durability rules) — there's nothing to configure
  inside `motor` itself for these three actions.
- Adjacency/targeting logic (how a tick loop decides who/what is
  "adjacent" to strike or manipulate) is not `motor`'s concern and has
  no default implementation yet — the demonstration test above treats
  "a target is present" as a given, not something it computes from
  real positions.

## Interface-driven design: audited, no new trait introduced

Same reasoning as `Ingest`/`ForagingGrid`: `motor` names intents,
specific owning crates (`social`, `materials`, `reproduction`) decide
consequences through their own existing, already-tested functions. No
new trait is needed for this — there's exactly one consequence function
per action today, not multiple coexisting implementations.
