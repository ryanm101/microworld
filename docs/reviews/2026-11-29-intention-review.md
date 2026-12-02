# Review against the original Genesis intention

Reviewed on 2026-11-29 against committed revision `c801baaf54dbf106328341f5e77f56824c689148`. Pending working-tree changes were excluded.

**Primary source:** the [shared project conversation](https://chatgpt.com/share/6b0beb80-eab4-83ed-91cd-88d74b334149), titled *Build Microcontroller Simulation*. The ordinary share page returned only preview metadata, but the public shared-conversation data endpoint supplied the conversation text. This assessment uses the user's explicit requests and the final consolidated Genesis specification in that conversation. Section numbers below refer to that final specification, not to the smaller repository specs.

The user's explicit requests include hunter-gatherers with finite resources and no initial language; evolving cognition; regions tied to ESP32 hardware with immigration; islands; six boards; maintenance without advancing the world; a later world-and-people viewer; daily full and hourly incremental snapshots; and developing in containers before moving to ESP32. The final specification adds proposed engineering details and a staged implementation plan. Deferred stages are identified as unfinished work, rather than automatically treated as defects in a prototype.

## Overall assessment

The repository has implemented substantial reusable pieces of the intended system: primitive action and observation types, biological state, finite resource mechanics, several independently learning brains, genetic operations, consensus state machines, and observer services. Its separation of observation from simulation and avoidance of predefined language or civilisation actions fit the intention.

**The central unfinished step is composing these pieces into one persistent regional world.** The deployed regional process currently runs infrastructure; the artificial-life experiments run separately in one process. The original specification explicitly permits a parallel single-process learning simulator (§43), so that separation is reasonable during development. It does not yet satisfy the eventual geographically distributed world, and several infrastructure guarantees required even for the initial release remain incomplete.

The next milestone should demonstrate one real population surviving a distributed pause, process replacement, restore, and continuation. Adding more independent demonstrations of advanced features will not establish that guarantee.

## Comparison

| Intended capability | Committed implementation | Assessment |
|---|---|---|
| Each board/container owns and executes its region (§§2–5, 30) | `region-node` runs Raft and tick acknowledgements; `experiment-runner` owns artificial-life state separately. | Components exist; the regional simulation runtime is not integrated. |
| Every region completes a tick before the next tick (§10) | The leader synthesizes acknowledgements for every required region. | The executable does not establish regional completion or stall for an unavailable non-quorum region. |
| Exact maintenance continuation and hardware replacement (§§11–13) | Full-checkpoint envelopes and verification helpers exist; runtime state is only partly represented, and the CLI cannot operate the deployed cluster. | Partial library support; the complete maintenance workflow remains unproven. |
| Daily UTC full and hourly incremental snapshots (§13) | Full-checkpoint helpers exist; no hourly incremental chain or UTC scheduler was found in production Rust code. | Explicit user requirement still missing, including from the original v0.1 scope. |
| Primitive learning without preloaded knowledge (§§19–22) | Founders have fresh brains; the main comparison uses raw sensory values and primitive actions. | Direction is aligned; survival-learning effectiveness remains unresolved. |
| Natural evolution of actual cognitive architecture (§24) | Brain genomes and mutation operators exist; structural genes affect charged cost but do not construct the runtime network. | Representation and hyperparameter variation are implemented; evolving functional topology is not. |
| Biological reproduction and maturation (§25) | Gestation and biological inheritance exist; automatic regional pairing has no proximity, maturity, or reproductive resource-cost gate. | Simplified experiment mechanics, insufficient for the intended permanent-world model. |
| Geographic migration preserving one active individual (§30) | Boundary mechanics and an ownership FSM exist; payload coordination accepts unrelated messages and has no durable staging handshake. | Blocking consistency gap before distributed inhabitants use this path. |
| Optional live viewer rendering the world and people (§§33–34) | Observer API, collector, replay detail panels, and a lifecycle indicator exist; deployed node telemetry remains in memory. | Useful observer pieces; the live regional-world connection and map rendering remain unfinished. |
| Containers first, then the same core on ESP32 (§§5, 38) | Linux workspace and an ESP-IDF smoke binary exist; the embedded target does not depend on the simulation/consensus crates. | Containers-first is aligned; shared-core embedded compatibility is not yet demonstrated. |

## Findings and recommendations

### I1 — Required before a distributed-world milestone: acknowledge actual regional work

**Evidence:** [region-node main.rs](applications/region-node/src/main.rs), lines 394–430, explicitly acknowledges ticks on behalf of all regions. Its [Cargo manifest](applications/region-node/Cargo.toml) contains no biology, ecology, or brain runtime dependencies. Artificial-life updates instead live in [experiment-runner lib.rs](applications/experiment-runner/src/lib.rs).

This falls short of §§10.2–10.4. Retaining a Raft majority while losing one required geographical region must not let the world advance. Leader-generated acknowledgements cannot establish that the missing region completed its work. The code documents this shortcut, which is helpful, but the deployed behavior still lacks the intended guarantee.

**Recommendation:** create a shared regional runtime that both native experiments and `region-node` can drive. Implement command forwarding to the management leader, and allow each region to acknowledge only after its own state transition has completed. Test the deployed processes by terminating a non-voting required region while the Raft majority remains healthy; the authorized tick frontier must stop.

### I2 — Critical for maintenance: serialize the state needed to continue, not only inspect

**Evidence:** [IndividualRecord and RegionalPayload](crates/persistence/src/checkpoint.rs), lines 184–208, carry biology, traits, genealogy, acquired brain payload, and associative/spatial memory. They do not represent the experiment runtime's position, pregnancy timing and father, pending learning transition, brain genome/configuration, next individual ID, or food-grid depletion state. The tabular and linear `from_snapshot` paths explicitly reseed exploration RNG rather than restoring its state.

The source requires complete state and RNG recovery (§§13.2, 31). Restoring Q-values is valuable but cannot reproduce the uninterrupted trajectory if the location, food stock, conception timing, or next exploration draws change. Several omissions are explicitly documented scope limits locally; they remain incompatible with a claim of exact permanent-world maintenance continuation.

R2 in [the code review](codex_review1.md) additionally reproduces acceptance of checkpoints from the wrong world or with a mismatched manifest content checksum.

**Recommendation:** define a versioned snapshot of the canonical regional runtime, including its event/transaction queues and all required RNG streams. Keep live consensus term/vote recovery separate from historical world replay. Test uninterrupted execution against checkpoint/restore continuation for the same seed, including a pregnant individual, a depleted patch, and an in-flight migration. Compare the subsequent trajectory, not just decoded fields.

### I3 — Required: implement the requested snapshot schedule and recovery chains

The user explicitly requested midnight full snapshots and hourly incrementals; §13 resolves the schedule to UTC and specifies idempotence across leader changes. §43 includes full and incremental snapshots even in the infrastructure-only first release.

Searching the production crates and applications found no midnight scheduler, incremental record with a parent/base relationship, or chain reconstruction. The current full-checkpoint library is only part of this requirement. This is an omission relative to the shared plan, even though the narrower repository infrastructure spec has reduced its scope to full checkpoints.

**Recommendation:** track the schedule and chain format as explicit outstanding requirements. Implement immutable tick-boundary capture, full/base/parent identities, atomic chain publication, and restore-chain verification. Test a leader change at midnight, a missed capture, an interrupted incremental write, and unavailable UTC time. Retention must preserve a usable recovery chain.

### I4 — Required before claiming network evolution: connect inherited structure to computation

**Evidence:** [spawn_from_genome](applications/experiment-runner/src/cognitive_evolution_experiment.rs), lines 135–192, states that neuron and connection genes are not used to construct network topology. Architecture implementations use their default hidden/reservoir structure. The tick loop nevertheless charges cognitive cost from the gene counts. `maybe_mutate` changes structures or hyperparameters, not the architecture enum; the natural-evolution experiment seeds architecture diversity into founders.

Consequently, adding an encoded connection can increase metabolic cost without adding any computational ability, and observed architecture diversity is not evidence that a tabular founding population evolved new architectures. This limits what the current experiment can establish about §§24.1–24.8. It does not invalidate the standalone learning implementations.

**Recommendation:** implement one supported genotype-to-network mapping and derive its biological cost from the instantiated computational structure. Add a test showing that a structural mutation changes the actual forward computation or trainable capacity. Separately demonstrate a supported inherited architecture transition from tabular founders. Until then, report results as hyperparameter/encoded-structure experiments with pre-seeded architecture diversity, rather than functional topology evolution.

### I5 — Required before interpreting survival comparisons: establish a usable measurement window

The intention requires falsifiable experiments (§35) and distinguishes software defects from legitimate null results (§39.6). R3 in [the code review](codex_review1.md) shows that the current default run produces no deaths or births for either brain at seed 100. Its committed calibration comment and report describe an older model.

More seeds at a window where survival is mechanically saturated do not by themselves repair the measurement. Likewise, a valid failure to outperform random is not a reason to script successful foraging into the agents.

**Recommendation:** retain the primitive learning approach, fix invalid tests, and evaluate longer windows that include meaningful survival pressure and reproduction. Record the complete effective setup. [ExperimentProvenance](crates/experiment-api/src/lib.rs) currently omits the simulation revision, run duration, metabolic/foraging configuration, brain hyperparameters, and mutation settings required by §35.3 to distinguish different experiments. Record these or a stable hash of the effective configuration, with the source revision.

### I6 — Consider before permanent launch: make biological interactions local and costly

**Evidence:** [can_conceive](crates/reproduction/src/lib.rs), lines 58–77, checks life, fertility, and pregnancy, but has no maturity or resource criterion. In [run_and_measure](applications/experiment-runner/src/lib.rs), reproduction selects a male anywhere in the region, regardless of distance, and newborns are placed at the first passable tile rather than the mother's location. The main experiment's metabolism updates hunger and energy; it does not advance thirst or model drinking.

These simplifications are useful for isolated mechanics tests. In a permanent world they would let regional membership substitute for physical interaction, let newborns enter reproduction immediately, and leave parts of the proposed survival environment inert. Those effects materially change selection pressure and opportunities for emergent behavior (§§17–18, 25).

**Recommendation:** define a small explicit set of simulation laws for maturity, physical interaction range, pregnancy/birth costs, and hydration. Apply them consistently through the shared runtime. Use deterministic physical rules and raw sensory inputs; avoid adding semantic mating, hunting, or civilisation scripts to individual policies. Treat the exact biological constants as experimental choices requiring their own justification.

### I7 — Critical for migrating inhabitants: persist and correlate before activating

Section 30.2 requires verifying and durably staging the complete individual before committing ownership. [drive_destination](crates/migration/src/coordinator.rs), lines 122–146, consumes bytes, commits preparation and activation, and only then returns the payload to its caller. Its interface provides no durable staging acknowledgement. A process failure after activation can therefore leave the source entitled to finalize without a durable destination copy having been established through this API.

R1 in [the code review](codex_review1.md) also demonstrates the independent message-correlation defect.

**Recommendation:** make receive/validate/stage, commit ownership, activate, and source finalization explicit restartable steps. Use a durable transaction inbox/outbox. Inject failures after every step, including after destination activation but before source finalization, and verify that exactly one active individual remains recoverable. The single-process experiment's direct region reassignment does not exercise this distributed path.

### I8 — Unfinished observer integration: connect the actual producer before expanding the viewer

**Evidence:** [region-node main.rs](applications/region-node/src/main.rs), line 365, instantiates `InMemorySink`, despite the existing [MqttSink](crates/telemetry/src/mqtt_sink.rs). The [WorldCanvas component](web/observatory/src/components/WorldCanvas.svelte) renders a lifecycle indicator; it does not render geographical terrain or the living population. Replay routes depend on externally supplied checkpoint files.

The observation-plane separation matches §§33–34. However, tests that publish synthetic messages to the broker do not prove that running regional inhabitants are observable, and a snapshot detail panel is not a live population view.

**Recommendation:** first demonstrate one real regional process publishing bounded telemetry through the collector/API to the viewer. Then add regional terrain, individual positions, births/deaths, and read-only replay of the canonical snapshots. Confirm that a missing or slow broker cannot block simulation. Remote administration must remain separate from observation.

### I9 — Required release evidence: validate the shared embedded core and operational controls

**Evidence:** [ESP32 main.rs](platforms/esp32/src/main.rs) initializes ESP-IDF logging and exits its smoke workload; its [manifest](platforms/esp32/Cargo.toml) does not include the shared simulation or consensus crates. [genesis-cli main.rs](applications/genesis-cli/src/main.rs) creates a throwaway in-memory cluster and cannot attach its maintenance commands to the deployed world. [The physical-deployment plan](tasks/plan-physical-deployment.md) accurately leaves real measurements outstanding.

The original plan requires an early embedded compatibility check (§5.3 and phase 5), usable operational controls (§11.5), and measured resource/performance evidence (§§32, 40–41). Compiling an ESP-IDF logger does not validate the shared engine's ESP32 dependency graph or memory use. Hardware testing can reasonably wait for the boards; compiling the shared core and preparing operational integration need not all wait for hardware.

**Recommendation:** add an embedded compile target that actually links the common runtime through platform adapters, then measure RAM/PSRAM and tick costs on hardware. Implement authenticated remote maintenance commands against the real cluster and rehearse the specified blank-node replacement. Do not equate passing in-process state-machine tests with a completed physical maintenance workflow.

## Deliberate differences to resolve in configuration

**FYI:** the final shared specification proposes three mainland regions, isolated islands, one initially uninhabited region, and 100 founders total (§3.2). The current main experiment uniformly creates 20 founders in each of six regions, giving 120, and uses the fixed rectangular region layout. A uniform 120-founder experiment is reasonable; it should be identified as an experimental setup rather than the canonical proposed world. Add per-region population/terrain configuration before launching the intended island world.

**FYI:** actor-critic, advanced political structures, warfare, maritime travel, and language are long-term capabilities or emergent possibilities. Their absence is not itself a reason to reject the current prototype. Predetermined upgrades, vocabulary, political roles, or guaranteed discoveries would conflict with the original direction.

## Recommended implementation order

1. Fix the demonstrated migration/checkpoint defects and the invalid conservation assertion.
2. Extract the canonical regional state and tick transition; use it from both experiments and regional processes.
3. Prove real per-region completion, authenticated maintenance control, complete state capture, and replacement/restore continuation across separate processes.
4. Add the requested daily/full and hourly/incremental recovery chain.
5. Recalibrate and reproduce primitive survival-learning experiments with complete provenance.
6. Connect actual telemetry and world rendering, then make structural brain mutations affect functional computation.
7. Validate the same core on ESP32 and measure its memory, timing, storage, and radio behavior before permanent launch.

## Evidence limits

This is a source-and-runtime comparison, not a claim that the complete proposed specification has already been built. The code review records the native checks, failing existing test, controlled regression probes, and experiment output. Physical ESP32 operation, live multi-container maintenance, browser behavior, and full snapshot-chain recovery were not tested in this review. Local documents sometimes explicitly defer the gaps above; those deferrals explain the current implementation but do not establish completion of the original requirements.
