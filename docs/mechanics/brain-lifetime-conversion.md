# Lifetime Brain-Architecture Conversion (`crates/evolution::lifetime_conversion`)

An explicit, versioned brain-swap operation (SPEC-cognitive-evolution.md
§24.7). Describes the code as it exists today.

## What's actually implemented

`convert_brain(current: &BrainSnapshot, target: BrainArchitecture, seed: u64)`
returns `(Box<dyn Brain>, BrainConversionRecord)`, or an error if
`current` is corrupt/undecodable.

Two genuinely different, honestly-labeled outcomes:

- **Same architecture** (`current.architecture == target`): a real
  round trip through that architecture's own `from_snapshot` — every
  learned weight/Q-value preserved exactly.
  `BrainConversionRecord::weights_transferred` is `true`.
- **Different architecture**: no weight-level distillation. The new
  brain is freshly instantiated with default configuration — a real,
  working brain of the target architecture, with **no inherited
  policy**. `weights_transferred` is `false`.

`current`'s payload is always validated (decoded through its own tagged
architecture) before anything else happens, even when its weights are
about to be discarded for a cross-architecture conversion — a corrupt
source snapshot is a real problem worth surfacing (`Err(CorruptSourceSnapshot)`),
not something to silently ignore because the payload wasn't going to be
used anyway.

## What's deliberately NOT implemented

**Policy distillation across architectures.** SPEC §24.7 describes
"distill learned policy from previous experience" as part of the
conversion procedure. Each architecture crate has a fundamentally
different internal representation (a sparse Q-table keyed on
discretized states vs. dense weight matrices vs. a frozen random
reservoir) — building a real distillation pass (replaying the old
brain's policy against sampled observations to generate training
signal for the new brain) is separate, substantial work this task
doesn't attempt. `weights_transferred: false` is the honest signal that
this didn't happen, not a field to work around or hide.

**"Validate behavioural compatibility" (§24.7 step 5), read literally.**
What's validated here is that the *source snapshot decodes* — not that
the new brain's behavior resembles the old one's, since no policy
transfer happens across architectures for there to be a behavioral
claim to validate in the first place. A future distillation pass would
be the place to add a real behavioral-compatibility check.

**No caller wiring.** Nothing in this project currently *calls*
`convert_brain` as part of a running tick loop or reproduction event —
this is the operation itself, not yet triggered by any policy (e.g.
"convert at generation N" or "convert on structural-mutation signal").

## How to tweak this

| Behavior | Lever |
|---|---|
| What a freshly-instantiated target brain's hyperparameters are | Not currently configurable from `convert_brain`'s signature — it always uses `Default::default()` for the target architecture's config. Extend the signature if a caller needs a specific config. |
| RNG seed for the new brain | `seed` parameter, direct. |

## Interface-driven design: audited, no new trait introduced

`convert_brain` is a plain function dispatching on the `BrainArchitecture`
enum, not a trait. There's exactly one conversion algorithm per
architecture pair (restore for same, fresh-instantiate for different) —
no case where two different conversion *strategies* need to coexist for
the same pair in one running world. If a real distillation pass is
eventually built and a world wants to compare "fresh start" vs.
"distilled" conversion as alternatives, that's the seam to introduce a
trait at.
