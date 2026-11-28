# Motor (`crates/motor`)

Primitive action set and world-side legality enforcement. Describes the
code as it exists today.

## What's actually implemented

- `ActionKind`: `Move(Direction)`, `Rotate(Direction)`, `Grasp`,
  `Release`, `Ingest`, `Rest`, `NoOp`. `Direction` is `North`/`South`/
  `East`/`West` with a fixed `(dx, dy)` delta each — this is a 4-
  directional grid, not 8-directional or continuous.
- `evaluate_action(intent, actor_is_alive, position, region)` is the
  **sole authority** on whether a proposed action is legal. Whatever
  proposes the action (currently nothing real — a brain doesn't exist
  yet; B2's capstone test just cycles through actions) has no way to
  override this.
- Legality rules, in order: a dead actor (`actor_is_alive == false`)
  can never act, regardless of action kind. For `Move`, the destination
  must be in-bounds (`0..REGION_SIZE` on both axes) and not one of the
  configured impassable terrain types (see `MotorConfig` below) — a
  rejected move returns `Err` and position is unchanged. Every other
  action kind (`Rotate`/`Grasp`/`Release`/`Ingest`/`Rest`/`NoOp`) is
  legal for a living actor and never changes position; deeper legality
  for those (is there actually something to grasp, is there food
  present to ingest) depends on inventory/ecology state this crate
  doesn't own yet.

## Configuration

### `MotorConfig` — which terrain is impassable

```rust
pub struct MotorConfig {
    pub impassable_terrain: HashSet<TerrainType>, // default {DeepOcean, Mountain}
}
```

The default matches `geography::TerrainType::is_passable()`'s built-in
rule, but the *enforced* rule lives here, not there, and it's a real,
live knob: `evaluate_action_with(intent, alive, position, region,
&MotorConfig { impassable_terrain: /* custom set */ })` lets you, for
example, permit movement onto `Mountain` once a future climbing
mechanic exists, by constructing a `MotorConfig` without it in the set.
The plain `evaluate_action(...)` function always uses
`MotorConfig::default()`.

### Not configurable (hardcoded, on purpose, for now)

- The four cardinal `Direction`s and their deltas — this is the grid's
  geometry, not a tunable parameter. A move to 8-directional or
  continuous movement would be a design change to this crate, not a
  config field.
- `REGION_SIZE`-based bounds checking imports the constant directly from
  `geography` — see `docs/mechanics/geography.md`'s note on why
  `REGION_SIZE` itself isn't runtime-configurable yet.

## Interface-driven design: audited, no new trait introduced

Legality-checking logic itself was considered as a trait (e.g. a
`LegalityRule` per action kind) but declined: there's exactly one
ruleset in force at a time for the whole world — exactly the "rules of
physics" case, not the "different individuals/platforms need different
implementations coexisting" case that justifies `Brain`/`Transport`/
`Storage`. The actual per-experiment tuning need (which terrain is
impassable) is already covered by `MotorConfig` as data, not as a
swappable algorithm. If a genuinely different *kind* of legality model
is ever needed (e.g. continuous-space physics instead of grid legality)
to coexist with this one, revisit this.
