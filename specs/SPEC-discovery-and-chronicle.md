# Spec: Genesis — Discovery and Chronicle

Depends on `SPEC-survival-learning.md` (senses/motor/associative memory —
foundational), `SPEC-materials-exploration.md` (material physics: this
spec is the first thing that actually *wires it in*), and
`SPEC-communication-social.md` (signals/recognition — this spec's naming
mechanic reads their output). Benefits from, but does not require,
`SPEC-web-observatory.md` (the "newspaper" needs a frontend surface
eventually, but the generation/detection logic underneath it does not).
Status: **not started**.

This spec exists because two real gaps were found by inspection, not
assumption: (1) `crates/materials` has real, tested physics
(`MaterialProperties`, `combine`/`separate`, `effort_multiplier`) that
**nothing in the live tick loop calls** — confirmed by `grep -rn
"materials::" crates/simulation-core applications/region-node` returning
zero hits; `motor::ActionKind::Manipulate` already exists specifically
anticipating this wiring (see its doc comment) but nothing produces or
consumes its consequence. (2) Hunting currently has no tool requirement
at all — `Ingest` calls `ecology::ForagingGrid::consume_at_with_kind`
directly regardless of `ResourceKind`, so an individual can eat
`AnimalBiomass` with exactly the same zero-precondition ease as eating
`Fruit`. Both gaps are addressed here as real simulation-layer physics,
not flags.

## Objective

Two distinct things, kept architecturally separate because they have
different correctness requirements:

1. **Discovery mechanics (simulation layer, changes what happens in the
   world):** give individuals the physical capability to pick up loose
   material objects from the environment, combine/shape them via the
   existing `Manipulate` action and `materials::interactions`, and have
   the *outcome* of that — an object's `sharpness`/`hardness` — be a real
   precondition for efficiently or successfully `Ingest`-ing hunted food.
   This closes the "hunting without tools" gap honestly: by making tools
   matter physically, not by adding a `has_tool: bool` checked by a
   script. Cultivation is **not** a new action — it is specced here as
   what `Ingest`-related foraging behavior *could* produce if an
   individual's existing gather behavior happens to leave a patch able to
   regenerate, observed and potentially reinforced through the same
   senses/associative-memory loop every other learned behavior in this
   project uses. Fire is explicitly **scoped as an Open Question**, not
   designed here — see below.

2. **Chronicle (observability layer, changes nothing, reports
   everything):** a new, strictly read-only subsystem that watches the
   above (and existing communication/social state) for population-level
   milestones — first tool-assisted hunt, first combine event, a
   signal/outcome association crossing a confidence threshold, a death
   tally by cause, a sustained sustainable-harvesting pattern — aggregates
   them into periodic digests ("the newspaper": daily/weekly/monthly/
   yearly, using this project's existing 1-tick≈10-minute convention),
   classifies the population's current capability against real human
   eras, and lets a population replace its default "Region N Population"
   label with a self-chosen name once a measurable communication
   threshold is crossed. **The Observer is the digest's narrator, not a
   classifier**: it turns already-measured structured facts (era,
   social-dynamics metrics, notable events) into actual readable English
   — "resource sharing grew more common this week while reports of
   aggression dropped" — via plain templating, not a bare label tag (see
   "Observer: narrator, not classifier" below). **This layer can read
   simulation state; it can never write it.** No detected milestone,
   era, name, or Observer narration may gate, unlock, or influence any
   simulation mechanic, brain reward, or action legality — that
   distinction is the single most important property of this spec and is
   enforced architecturally (see Boundaries), not just by convention.

### The governing principle, restated for this spec specifically

Every existing spec in this project enforces "skills emerge from
senses+motor primitives, never granted" for its own domain
(`SPEC-materials-exploration.md`: "make useful discoveries *possible*
... without ever granting knowledge directly"; `SPEC-communication-social.md`:
"no predefined meaning attached to any signal"). This spec extends that
principle to tool use, cultivation, and era/capability classification
explicitly, because it is the first spec whose entire subject is
*detecting* capability — the exact place a shortcut ("if
population.tool_discoveries > 3, set era = BronzeAge") would be easiest
to write and hardest to notice as a violation. Concretely: **nothing in
this spec may initialize an individual with tool knowledge, auto-grant a
"discovery," or classify an era/name from a counter that was incremented
by a script rather than derived from an individual's or population's
observable, senses-and-motor-primitive-driven history.**

### Why the reference project (microcontrolland.org) is a partial model, not a template

The user's stated reference —
[microcontrolland.org](https://www.microcontroland.org/en/projet.html), a
fictional micronation run on 7 ESP32-S3 boards with neural-network
citizens, commodity-market-driven economics, and a nightly auto-generated
newspaper — validates several concrete patterns adopted below, each
checked against its own `regles.html` rather than assumed:

- **Resource-usage-driven progression, not a time gate.** Their own age
  thresholds mix day counts with resource/behavioral measures ("Memory
  needs day 14 plus 3 reigns or 6 elections"), but the load-bearing
  signal is accumulation/consensus, not elapsed time alone. Adopted here
  in corrected form per explicit user feedback: era classification is
  driven by a **rolling window of primary resource usage** (what
  fraction of consumed energy/calories over the last N ticks came from
  which `ResourceKind`/tool-tier), not a dwell-time-since-last-transition
  counter. A rolling window already resists flapping — a population
  whose composition genuinely oscillates tick-to-tick produces a
  genuinely oscillating average, which is correct to report, not a bug
  to gate away with an artificial timer.
- **A periodic templated digest** selecting notable events — reused
  directly for the chronicle digest.
- **Purely observational institutional classification** ("the gateway
  measures outcomes, not intentions") — reused directly as the design
  basis for the new Observer/social-character module below.
- **Nature as non-territorial, centralized event logic**, not a region
  with its own population: `regles.html` describes Nature as periodic
  random events (storm, drought, epidemic, energy crisis, windfall) with
  concrete regional *effects*, dispatched from the gateway — it is
  **not** one of their six populated regions. This directly informs the
  Nature-mechanics discussion below; don't assume a dedicated region is
  the reference project's actual pattern.

Its "staged unlocking" of institutions (language → annals → civil
registry → embassy, each a scripted prerequisite gate) is **not**
adopted — that is exactly the kind of scripted tech-tree
`SPEC-materials-exploration.md`'s Boundaries already forbid for this
project. Here, crossing a threshold changes a *label*, never a
*capability*.

## Tech Stack

Same Rust workspace. One new crate (`crates/chronicle`) for the
observability layer. No new external dependencies — digest generation is
plain string templating against detected event data, not a templating
library; no NLP/LLM involved in naming (see Success Criterion 7). The
Observer's narration is template-only too for this spec — see Success
Criterion 6 and the deferred LLM-enrichment item in Open Questions.

## Project Structure

```
crates/
  ecology/
    raw_materials/        NEW: loose, GRASP-able MaterialProperties
                           objects placed on terrain (sibling concept to
                           the existing ForagingGrid food patches, not a
                           replacement) — see "Loose objects" below.
    (ResourceKind gains a new `Carrion` variant: already-dead animal
     matter, scavengeable via plain `Ingest` with no tool precondition,
     same rich energy tier as `AnimalBiomass`/`Fish` — see "Hunting
     requires a tool; scavenging doesn't" below. Placed via the same
     placement-probability machinery as every other kind, not a second
     system.)
  materials/
    (no structural change — combine/separate/effort_multiplier already
     exist and are already correct; this spec is their first caller)
  motor/
    (no structural change — Grasp/Release/Manipulate/Ingest already
     exist; this spec is Manipulate's first real consequence and the
     first time Ingest's legality depends on anything beyond position)
  chronicle/                      NEW CRATE, read-only observability
    events/                 Event enum (ToolAssistedHuntSucceeded,
                           ScavengedCarrion, CraftedObject,
                           SignalOutcomeAssociationLearned,
                           SustainableHarvestObserved,
                           IndividualDied{cause}, EraTransitioned,
                           PopulationNamed) + bounded per-region event log
    era/                    EraClassifier: maps a rolling window of
                           primary-resource-usage composition (what
                           fraction of consumed energy came from which
                           ResourceKind/tool-tier over the last N ticks)
                           to an honestly-scoped era label set (see
                           Success Criteria — Stone Age sub-stages only);
                           no time-since-transition counter — the
                           rolling window itself is what prevents a
                           single-tick blip from relabeling the era
    character/               Measures (not narrates) population-level
                           social dynamics from existing
                           `social::InteractionHistory`
                           (ResourceTransfer/Injury rates) and
                           `BiologicalState::carried_resources`
                           distribution (inequality) — produces
                           structured facts (cooperation rate, inequality
                           index), never a user-facing label. Feeds the
                           `narrator/` module below, which is the thing
                           that actually describes it in English. Never
                           a "Democracy"/"Dictatorship" concept — no
                           government or election mechanic exists to earn
                           that claim.
    narrator/                 THE OBSERVER. Turns structured facts from
                           `era`/`character`/`events` into readable
                           English sentences via plain templating (per
                           explicit correction: the Observer is a
                           reporter, not a classifier — see "Observer:
                           narrator, not classifier" below). Template-only
                           for this spec; optional LLM-backed enrichment
                           is an explicitly deferred future slice (see
                           Open Questions).
    naming/                 derives a population's self-chosen name from
                           its own `communication::SignalRepertoire`
                           usage once a threshold is crossed — never an
                           invented English word (see Success Criterion 6)
    digest/                  periodic aggregation (daily/weekly/monthly/
                           yearly, using world-clock's existing tick
                           conversion) of the narrator's sentences plus
                           event highlights into one report
applications/
  region-node/
    (wiring only: a bounded per-individual held-object slot; Grasp
     picks up a raw-material object; Manipulate calls
     materials::interactions::combine/separate on held+adjacent objects;
     Ingest on a live hunted ResourceKind hard-fails without a held tool
     meeting a minimum sharpness/hardness (Ingest on Carrion never does);
     chronicle::events are emitted — read-only — alongside existing
     telemetry)
  observatory-api/
    chronicle endpoints: GET /regions/:id/chronicle/events,
    GET /regions/:id/chronicle/digest?period=daily|weekly|monthly|yearly,
    GET /regions/:id/chronicle/era
web/observatory/
  News tab: renders the digest/era/population-name endpoints above;
  purely a new read view, no new write path
```

## Code Style

Chronicle types take simulation state by `&` reference only — never
`&mut`, never an owned mutable handle back into `RegionPopulation` or
`BiologicalState`. This isn't a lint preference; it's the mechanism that
makes "the chronicle cannot influence the simulation" checkable by
reading function signatures rather than trusting a convention:

```rust
// Allowed: chronicle observes, nothing more.
pub fn detect_events(population: &RegionPopulation, tick: u64) -> Vec<Event>;
pub fn classify_era(history: &EventLog) -> EraClassification;

// Never: any chronicle function that could change simulation outcomes.
pub fn detect_events(population: &mut RegionPopulation, tick: u64) -> Vec<Event>; // NO
```

Held-object state follows the same "physical properties only, no
semantic shortcut" convention `senses`/`communication` already established:
an individual holds (at most a small bounded count of)
`materials::MaterialProperties` values, never a `ToolKind::Spear` enum.
Whether a held object is "good enough" to hunt with is a computed
function of its properties (sharpness/hardness via
`effort_multiplier`), exactly as `materials::processing` already models
effort — not a new boolean gate bolted on next to it.

## Testing Strategy

- **Unit (materials/motor wiring):** `Manipulate` on two held/adjacent
  raw objects produces the same result `materials::interactions::combine`
  already produces in isolation (regression-proof that the wiring is a
  pass-through, not a reimplementation). `Ingest` on a *live* hunted
  `ResourceKind` (`AnimalBiomass`/`Fish`) with no held tool is a hard
  `ActionError` (zero food, zero energy, not just a penalty); with a
  held tool, effort scales continuously via `effort_multiplier`
  (parametrized test across a range of held-object sharpness values).
  `Ingest` on `Carrion` never hard-fails regardless of held object, but
  still benefits from `effort_multiplier` if one is held — a tool helps
  scavenging, it just isn't required for it.
- **Property-based:** no path exists by which an individual's held
  object or an observed "craft" event can be produced without a
  `Grasp`/`Manipulate` action intent actually being evaluated through
  `motor::evaluate_action_with` — i.e., there is no backdoor "just set
  `has_tool = true`" anywhere in the tick loop.
- **Chronicle unit tests:** event detection is a pure function of a
  population snapshot + tick (same input → same output, no hidden
  mutable state); digest generation for each of the four periods
  against a synthetic event log with known expected content — including
  the narrator's templated sentences, which must remain exact-string
  testable (same structured facts in → same English out) since this
  spec's narrator is template-only, not LLM-backed; era classifier's
  rolling window actually smooths a population oscillating right at a
  resource-usage threshold, rather than relabeling the era every time a
  single tick's consumption crosses the line; a sustained
  sustainable-harvest pattern (an individual repeatedly returning to a
  patch it never fully depleted) produces a `SustainableHarvestObserved`
  event, while a patch driven to exactly zero does not.
- **Architectural test (the one that matters most for this spec):** a
  compile-time/structural check (or, if Rust can't express it directly,
  an explicit code-review item in Boundaries) that no function in
  `crates/chronicle` takes `&mut` to any simulation-state type. This is
  the chronicle-specific analogue of `SPEC-communication-social.md`'s "no
  god's-eye semantic shortcuts" review requirement.
- **Scientific framing, not asserted claims:** exactly like
  `SPEC-communication-social.md`'s signals-on/off pairing, report
  tool-use *rates* and hunting-success-with-vs-without-tool deltas
  measured from real runs — never assert "tool use emerged" from a
  single anecdotal event.

## Boundaries

- **Always:** keep `crates/chronicle` read-only (enforced by reference
  shape, see Code Style); derive era/name/event/character detection from
  observed action and interaction history, never from a counter
  incremented by a script; classify era from a rolling window of
  primary-resource-usage composition, not a dwell-time-since-transition
  counter (per explicit correction — time-in-slice isn't the signal,
  what the population actually lives on is).
- **Ask first:** adding any new `BiologicalState` field (e.g. a thermal/
  temperature field for fire) — this is a cross-cutting change to a
  crate three other specs already depend on; adding any new terrain
  type to support raw-material placement; changing the tick↔real-time
  conversion the digest periods rely on. (The `ResourceKind::Carrion`
  addition is **pre-authorized** by this spec — see Success Criteria —
  so it is not an "ask first" item; any *further* `ResourceKind`
  addition beyond it still is.)
- **Never:** let chronicle output affect brain reward, action legality,
  reproduction, or any other simulation mechanic — the newspaper reports
  history, it does not write it; implement a `CRAFT_TOOL`, `DISCOVER_FIRE`,
  `FARM`, or similar high-level action (same rule
  `SPEC-materials-exploration.md` already states, extended to this
  spec's domain); auto-grant tool knowledge, a craft event, or a name;
  invent an English-language name for a population from a word list or
  template — a self-chosen name must be derived from the population's
  own emergent signal usage (see Success Criterion 7) or not exist yet;
  guarantee any era transition occurs by a fixed tick count; implement
  Bronze Age, Iron Age, or any era requiring ore/smelting mechanics that
  don't exist yet (see Success Criteria — this is a hard scope line, not
  a soft one); let `crates/consensus`'s Raft leader or
  `GatewayCapabilities`-selected gateway node influence, or be influenced
  by, any simulated individual's traits, behavior, or informal-influence
  tally — infrastructure coordination and simulated social standing are
  two different domains and must stay provably unable to touch each
  other (no shared ID space, no function taking both a `NodeId` and an
  `IndividualId`'s influence score); let a live hunted `ResourceKind`
  (`AnimalBiomass`/`Fish`) be `Ingest`-ed without a held tool meeting a
  minimum sharpness/hardness — this must be a hard failure, not a
  penalty, or tool use is optional rather than a real precondition
  (`Carrion` is explicitly exempt — scavenging an already-dead animal
  never requires a tool, by design, not as a loophole); build the
  Observer's LLM-enrichment path (endpoint in ignored `servers.local.env`) in
  this spec at all — that's an explicitly deferred future slice (see
  Open Questions), and if/when it is built, it must remain optional with
  the deterministic template as the always-available fallback, and must
  be strictly grounded to phrase only the structured facts it's handed
  (era, rates, events) — never invent or editorialize beyond them, same
  "report metrics, don't assert claims" discipline this project already
  holds itself to.

## Success Criteria

1. An individual can `Grasp` a loose raw-material object placed on
   terrain, and `Manipulate` it with another held/adjacent object via
   the existing `materials::interactions::combine`/`separate` — with no
   new `ActionKind` added (both actions already exist in `motor`
   specifically anticipating this).
2. `Ingest`-ing a *live* hunted `ResourceKind` (`AnimalBiomass`/`Fish`)
   without a held object meeting a minimum sharpness/hardness is a hard
   failure — zero food, zero energy, same as any other illegal action —
   not merely a penalty; with a qualifying held object, effort scales
   continuously via the same `materials::processing::effort_multiplier`
   mechanism already proven for processing effort generally. A new
   `ResourceKind::Carrion` (already-dead animal matter, same energy tier
   as live `AnimalBiomass`/`Fish`, placed via the same placement-
   probability machinery as every other kind) is always `Ingest`-able
   with no tool precondition — scavenging a corpse never requires having
   killed it — though a held tool still reduces effort via
   `effort_multiplier` even here, since it isn't required, just helpful.
3. Chronicle detects and logs, from real action history only: first
   tool-assisted successful hunt, first scavenged-carrion event, first
   combine/craft event, deaths by cause (reusing existing
   `death_ticks`/cause data from `applications/region-node`'s
   reproduction-and-death wiring), and signal/outcome associations
   crossing a defined confidence threshold (reusing
   `communication::observe_signal_outcome`'s existing output).
4. **Cultivation is detected, not implemented as a new mechanic.**
   `ecology::ResourcePool::regenerate`'s existing logistic growth
   (`growth = rate * quantity * (1 - quantity/capacity)`, permanently
   stuck once `quantity` hits exactly `0.0`) already makes "don't fully
   deplete a patch you intend to return to" a real, physically
   consequential choice — this spec adds zero new simulation mechanics
   for it. Chronicle instead detects the existing pattern: an individual
   repeatedly returning to the same patch across multiple visits without
   ever driving it to exactly zero emits a `SustainableHarvestObserved`
   event. Actual bare-ground planting/farming (creating a patch where
   none exists) is **not** designed here — deferred alongside fire as
   its own future spec, since both require a genuinely new action and
   mechanic, not detection of an existing one.
5. **Era classification is honestly scoped and resource-usage-driven.**
   Only Stone-Age sub-stages are claimed as reachable with mechanics
   designed in this spec (e.g. "no tool use observed" → "opportunistic
   tool use" → "crafted/combined tools in regular use"). The classifier
   input is a **rolling window of primary resource usage** — the
   fraction of an individual's (or population's) consumed energy over
   the last N ticks attributable to each `ResourceKind`/tool-tier
   combination, reusing `energy_restored_per_unit_food`'s existing
   per-kind accounting rather than inventing a parallel one — not a
   timer since the last transition. Bronze Age and Iron Age are
   explicitly documented as **not reachable** without a new
   ore/ore-bearing-terrain mechanic and a smelting/heat-transformation
   mechanic, neither of which exists anywhere in this codebase today —
   the era classifier's output type itself should make an unreachable
   era unrepresentable (e.g. an enum with only the reachable variants)
   rather than have a `BronzeAge` variant that can never actually be
   produced, which would silently misrepresent what's implemented.
6. **Observer: narrator, not classifier.** Per explicit correction, the
   Observer is not a label-emitting classifier — it's the chronicle's
   reporter, converting already-measured structured facts into actual
   readable English. The underlying measurement step (`character/`)
   does classify population social dynamics from data that already
   exists and is already physically grounded — `social::InteractionHistory`'s
   `ResourceTransfer`/`Injury` record rates (cooperation vs. aggression
   frequency and magnitude) and the distribution of
   `BiologicalState::carried_resources` across living individuals
   (resource-holding inequality), the honestly-scoped analogue of
   `regles.html`'s regime classifier ("measure outcomes, not
   intentions") — but that classification is an *internal input*, never
   the user-facing output. The Observer (`narrator/`) templates it,
   plus era and recent events, into English sentences ("resource
   sharing grew more common this week while reports of aggression
   dropped") for this spec. Template-only: **not** LLM-backed here (see
   Open Questions for the deferred enrichment path). Neither the
   internal classification nor the narration may claim an institution
   this simulation doesn't have — no `Democracy`/`Dictatorship`/
   `Oligarchy` — and **never** may borrow `crates/consensus`'s Raft
   leader or `GatewayCapabilities`-selected gateway (a real, tested
   election mechanism, but one that elects which *node* coordinates
   consensus/connectivity, not which *simulated individual* holds
   influence) as a stand-in for population leadership — that would be
   exactly the god's-eye shortcut the Boundaries forbid, since it
   reflects node health/term timing, not citizen behavior. The
   underlying label set (e.g. a 2-axis `Egalitarian`/`Stratified` ×
   `Cooperative`/`Volatile` classification feeding the narrator's
   sentence choice) is finalized in Plan phase against real measured
   distributions, not guessed thresholds.

   A *separate*, legitimate concept — **simulated informal
   leadership/influence**, earned entirely from population behavior, not
   infrastructure — is scoped as a future slice, not designed in full
   here: see "Simulated population leadership" in Open Questions.
7. A population's default `"Region N Population"` label is replaced by
   a self-chosen name only after a measurable population-level
   communication-complexity threshold, sustained over its own rolling
   window (same mechanism as era classification — no separate dwell-time
   concept), is crossed (e.g., a minimum count of distinct signal→
   outcome associations independently learned by multiple individuals).
   The name itself is mechanically derived from the population's own
   most-used `SignalId`s (e.g. a short code built from repertoire
   indices/frequencies) — **not** generated by picking from an English
   word list — so that even the cosmetic act of naming stays inside this
   project's "no semantic shortcuts" convention rather than becoming the
   one exception to it.
8. A periodic digest (`daily`=144 ticks, `weekly`=1,008, `monthly`≈4,320,
   `yearly`≈52,560, per this project's existing 1-tick≈10-minute
   convention) aggregates the Observer's narration plus event highlights
   into a human-readable report — including era and the population's
   name once self-chosen — retrievable via a new read-only
   `observatory-api` endpoint and rendered in a new `web/observatory`
   "News" tab.
9. Code review confirms zero `&mut` access from `crates/chronicle` into
   any simulation-state type, and zero path by which a chronicle-detected
   event, era, name, or Observer narration can change simulation
   behavior.

## Open Questions

- **Fire/thermal/shelter/cooking/preservation — deliberately not
  designed in this spec, but corrected scope: cheaper than first
  claimed.** Earlier drafts of this spec said fire "needs a new
  `BiologicalState`-adjacent concept" — checked directly and that's
  wrong. `BiologicalState.temperature: f32` already exists with a real,
  guarded `adjust_temperature` mutator (founder default 0.5, the ideal
  midpoint), and `geography::Tile.temperature: f32` already exists too
  — a real, public, per-tile ambient value from the same noise field
  that already drives Ice/Desert terrain classification. Nothing wires
  the two together: no tick loop calls `adjust_temperature`, and there's
  no hypothermia/hyperthermia analogue of
  `apply_metabolic_consequences`. This is the same "two matched pieces
  exist, nothing connects them" pattern as `materials`/`Manipulate` in
  this very spec — not a new field, a wiring gap, and therefore not
  blocked by the "ask first: new `BiologicalState` field" boundary the
  way earlier drafts assumed. Despite being cheaper than first thought,
  it's still substantial enough (ambient-temperature drift, a shelter
  mechanic, fire-for-warmth, cooking as a food-transform interaction,
  preservation as a spoilage-rate modifier) to roughly double this
  spec's scope, so per explicit decision it's deferred to its own
  sibling spec — written next, after this one's tasks are planned and
  built — rather than folded in here. That follow-up spec should open
  by citing the two existing fields directly (no re-deriving "is this
  blocked by ask-first" — it isn't) and can reuse this spec's
  `chronicle` crate for its own events (first shelter found, first fire
  built, first meal cooked) the same way chronicle already covers
  tool-use events here.
- **Exact placement of the held-object slot** (new field on whatever
  struct currently represents a live individual in
  `applications/region-node`, vs. a new small crate) is a Plan-phase
  decision, not a spec-phase one — this spec fixes the *shape* (bounded,
  small, holds real `MaterialProperties`, populated only via `Grasp`)
  not the exact struct/file.
- **Raw-material placement density/distribution by terrain type** —
  propose reusing `ecology::ForagingGrid`'s existing placement-probability
  machinery (already retuned once this session, see
  `docs/mechanics/ecology.md`) rather than inventing a second placement
  system, but confirm in Plan phase whether raw materials belong in
  `ForagingGrid` itself or a sibling structure, since raw materials are
  not food and must never be consumable via `Ingest`.
- **Cultivation's detection signal is resolved at the design level**
  (see Success Criterion 4: detect the already-real sustainable-
  harvesting pattern via `ResourcePool`'s logistic regen, defer actual
  planting). One narrower technical question remains for Plan phase:
  whether "the same individual returned to a patch it previously
  under-harvested" is derivable from existing `ForagingGrid` data alone,
  or needs a new, small per-patch "last harvested by whom" record —
  implementation detail, not a design fork.
- **LLM-backed Observer enrichment — explicitly deferred future slice,
  template-only for this spec.** The user noted an LLM server is
  configured in ignored `servers.local.env` (OpenAI-compatible, per its
  `/v1/models` path) and could generate the Observer's narration instead
  of plain templating, for noticeably better prose. Explicitly not
  built now — "let's start plan template, we can enrich later." When
  this is picked up: it must be optional with the deterministic template
  as the always-available fallback (this project has a stated principle
  that telemetry/observability loss must be tolerable, per
  `SPEC-web-observatory.md`, and has been burned this session by flaky
  local infra — a LAN LLM server being down must never mean no
  newspaper), and the LLM must be strictly grounded to phrase only the
  structured facts it's handed (era, rates, events) — never invent or
  editorialize beyond them, matching this project's existing "report
  metrics, don't assert claims" discipline. Also note for Plan phase:
  the template path's exact-string digest tests (Testing Strategy) don't
  directly carry over to an LLM path — that path will need a different
  verification approach (e.g., asserting the output mentions specific
  required facts, not exact string equality).
- **Confidence-threshold and rolling-window-length values** for
  signal/outcome association significance and era/character
  classification are placeholders pending a calibration pass (same
  pattern as this session's `DEFAULT_TICKS` recalibration) — do not
  hardcode a guessed number as if it were validated.
- **Simulated population leadership (informal influence) — a future
  slice, kept explicitly separate from infrastructure election.** Per
  user feedback: this project's real election mechanism
  (`crates/consensus` Raft leader + decoupled gateway selection) elects
  *nodes*, not *individuals*, and must never be treated as if it elected
  a population's leader (see Boundaries). A genuinely earned,
  population-level leadership/influence concept is plausible, though,
  and should reuse existing substrate rather than invent a `Leader`
  flag: `social::imitation::imitate` already exists and already biases
  one observer's brain toward an action it watched another individual
  perform — but nothing currently tallies *which* individuals get
  chosen as imitation's observed source most often (checked directly:
  `imitate`'s own signature takes the already-selected `observed_action`/
  `observed_reward`, with no record of *whose* action it was). An
  honest "informal influence" metric would tally, over a rolling window,
  how often each `IndividualId` was the observed source across the
  population's real imitation events — individuals who are frequently
  imitated are, by construction, informally influential, with zero new
  action/flag/grant involved. This is read-only/chronicle-side (an
  observation about who gets imitated, not a new simulation mechanic)
  and belongs in `crates/chronicle` alongside the Observer, but is
  explicitly deferred to its own slice rather than designed in full
  here — resolve in Plan phase whether the tick loop's existing
  imitation-source selection already carries enough information to tally
  this for free, or needs a small, additive change to record it.
- **Nature as an additional, population-less region — lower-cost than
  first framed; still a separate spec, not folded into this one.**
  Checked directly against `regles.html`: the reference project's Nature
  is centralized, non-territorial gateway logic firing periodic random
  events (storm/drought/epidemic/energy-crisis/windfall) with concrete
  regional *effects*. Checked directly against this codebase (correcting
  an earlier overstated "blast radius" claim):
  `simulation_core::RegionRuntime` is just `{ map: RegionMap, food:
  ForagingGrid }` — terrain plus foraging state — with the actual
  population (`SimIndividual`s/founders) layered on separately and
  optionally per region; `ConfigureRequiredRegions` already treats
  *which* regions must participate in tick-ack as runtime configuration,
  not something baked into consensus/transport; and
  `migration`'s `ManagementCommand`/`ManagementResponse` channel already
  proves cross-region effect-delivery through the same shared Raft
  cluster. So Nature does **not** require sacrificing an existing
  populated region or changing consensus/transport: it's one more
  `RegionId` that joins the same cluster like any other node, gets a
  normal `RegionRuntime`, and simply never receives founders — its
  purpose is "landmass"-free by construction, not by exception. It can
  be its own board in the (currently paused) ESP32 hardware plan without
  displacing a populated one. Its periodic influence events
  (storm/drought/etc, perturbing other regions' `ForagingConfig`/regen
  rates) travel over the same already-proven cross-region command path
  migration uses, and are visible to chronicle as reportable events (a
  drought is a legitimate newspaper story). Still proposed as its own
  spec once discovery/chronicle lands — this spec doesn't touch
  `region-node`'s region-topology code — but the earlier framing that it
  requires a costly architecture change was wrong and is corrected here.
