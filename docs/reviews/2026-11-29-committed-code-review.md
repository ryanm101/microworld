# Committed-code review

Reviewed on 2026-11-29 using `agent-skills:code-review-and-quality`.

**Reviewed revision:** `c801baaf54dbf106328341f5e77f56824c689148` (`c801baa`). All findings concern committed code. Pending changes to innate wariness and the survival report were excluded, as requested. This is a focused repository review of simulation/learning, migration, persistence, and observatory boundaries, not an exhaustive audit of every crate or dependency.

**Verdict: request changes.** The main concerns are incorrect migration correlation, incomplete checkpoint verification, and verification that no longer supports the claimed experiment calibration. No implementation fixes were made.

## Findings

### R1 — Critical: migration can activate using another transaction's payload

**Location:** [coordinator.rs](crates/migration/src/coordinator.rs), lines 122–146.

`drive_destination` takes the next message from the channel and immediately prepares, commits, and activates `self.transaction_id`. It never compares `delivered.message_id` with `self.message_id`, and it does not bind the sender to the expected source. `ReliableChannel` is a general FIFO and retains this metadata; it does not select messages for a particular coordinator.

With concurrent transfers, whichever coordinator runs first can consume the other's individual state and commit the wrong ownership transition. An unrelated application message can also trigger this. On a command error, the message has already been removed from the queue, creating another recovery problem.

**Reproduced:** a transaction expecting message `777` accepted message `888` containing an unrelated payload and returned it as its migration result. The isolated regression probe failed as expected.

**Recommendation:** dispatch received messages by transaction identity and expected source before invoking the coordinator. Preserve unmatched messages for their owning transaction. Keep received state recoverable across command failures, and add concurrent-transfer and wrong-source tests. Do not solve this by dropping messages that belong to another coordinator.

### R2 — Critical: restore ignores the manifest's world and content checksum

**Location:** [restore.rs](crates/persistence/src/restore.rs), lines 86–102; [manifest.rs](crates/persistence/src/manifest.rs), `RegionCheckpointRef`.

`verify_region_checkpoint` checks the file's internal CRC, checkpoint ID, and tick, but never checks `checkpoint.world_id == manifest.world_id` or the file's checksum against `checkpoint_ref.checksum`. The internal CRC establishes that a file is self-consistent; it does not establish that it is the file the manifest approved.

**Reproduced independently:**

- A valid world-999 checkpoint was accepted against a world-1 manifest when ID and tick matched.
- A different payload, serialized with a fresh valid CRC but the same ID and tick, was accepted against the original file's manifest checksum.

This verifier also protects `world_clock::checkpoint::verify_local_checkpoint_on_startup`, so the startup path inherits the omission. The checkpoint envelope additionally has no explicit regional identity; matching a caller-supplied map key is insufficient to prove the payload belongs to that region.

**Recommendation:** enforce world identity and the recorded content checksum before accepting a checkpoint. Define and validate regional identity in the versioned checkpoint format. Replace test fixtures that use a dummy checksum of zero with actual checksums, and add negative tests for individually valid but incorrect backups.

### R3 — Required [P1]: the default learning comparison is now saturated

**Location:** [lib.rs](applications/experiment-runner/src/lib.rs), lines 41–57; [metabolism.rs](crates/biology/src/metabolism.rs), default curve; committed [survival report](docs/experiments/survival-learning-comparison.md).

The slower metabolic curve was committed without recalibrating the default 1,000-tick measurement window. Its comment still claims a non-saturated 25.8%–45.8% survival range.

**Observed on the reviewed revision**, using the existing single-seed CLI:

```text
seed=100, ticks=1000, 6 regions x 20 founders
random:        survival=100.0%, deaths=0, births=0, lifespan=N/A
tabular-sarsa: survival=100.0%, deaths=0, births=0, lifespan=N/A
```

The committed report instead records seed-100 survival of 44.2% for both conditions, with 67 deaths each. Those figures describe an older simulation. This review does not assess the pending replacement report.

At this window the observed survival and lifespan metrics cannot distinguish learning performance, and gestation is already longer than the run. This is a measurement limitation, not evidence that learning succeeds or fails.

**Recommendation:** recalibrate the observation window against the current biology over the full declared seed set, then regenerate the report and update the calibration comment. Flag floor/ceiling saturation explicitly. Record the simulation revision and metabolic configuration with the results; reward-model version alone cannot identify these changes. Preserve the biological model unless independent evidence warrants changing it.

### R4 — Required [P1]: the resource-conservation test uses an invalid invariant and fails

**Location:** [cooperation_experiment.rs](applications/experiment-runner/src/cooperation_experiment.rs), lines 456–468.

The test bounds cumulative transferred resources by cumulative gathered resources. The same resource can legitimately pass from A to B and then from B to C, so transfer throughput can exceed the amount originally gathered without creating any resources.

**Reproduced in isolation:**

```text
transferred 12.900000512599945 exceeds max possible gathered 8.70000034570694
```

The existing workspace test run also reached this failure. `social::transfer_resources` debits the giver and credits the receiver; the failing aggregate comparison is not proof that this primitive creates food.

**Recommendation:** replace the invalid bound with an inventory balance: starting resources plus gathered resources minus consumption and explicitly modeled removal must equal ending resources within a justified numerical tolerance. Also retain a focused transfer test checking the two inventories before and after each transfer. Keep cumulative transferred amount as a separate throughput metric. Increasing the tolerance or restricting repeated transfers would hide the test's conceptual error.

### R5 — Required [P2]: migration changes the meaning of remembered locations

**Location:** [lib.rs](applications/experiment-runner/src/lib.rs), lines 227–238, 429–430, and 450–455.

Food memories store only local `(x, y)` coordinates. Boundary crossing replaces the individual's region and local position while retaining those memories. The next observation subtracts the new region's local coordinates from the old region's remembered coordinates.

For example, remembering food at the eastern edge of region 0 and then crossing east into region 1 makes that remembered place appear east of the individual, although it is west across the boundary. Identical local coordinates in different regions also reinforce the same memory entry.

**Recommendation:** store experienced locations in a consistent world coordinate frame, using `geography::region_origin`, or use an explicit region-and-position location type. This does not require giving the individual an omniscient map. Add a behavioral test spanning an actual boundary crossing, including two food locations with identical local coordinates in different regions.

### R6 — Required [P1]: development services are published beyond the intended localhost boundary

**Location:** [compose.yaml](deployments/observability/compose.yaml), lines 16 and 27; [mosquitto.conf](deployments/observability/mosquitto.conf).

The broker allows anonymous clients and PostgreSQL uses the known development password, while the port mappings are `1883:1883` and `5432:5432`. Neither mapping specifies a loopback host address. This conflicts with the broker configuration's justification that the service is not exposed beyond the host.

Compose port mappings without a host IP bind all interfaces by default. Actual remote reachability depends on the runtime and host network controls; those controls were not tested here. See the official [Compose port-mapping reference](https://docs.docker.com/reference/compose-file/workload-spec/#ports).

**Recommendation:** publish development ports explicitly as `127.0.0.1:1883:1883` and `127.0.0.1:5432:5432`, or remove host publication where container-only access suffices. If remote access is intentional, configure authentication and credentials appropriate to that boundary.

## Structural recommendations

**Consider: extract one shared regional simulation runtime.** `applications/experiment-runner/src/lib.rs` is 1,464 lines, `main.rs` is 1,505, and the cognitive experiment is 1,064. More importantly, several experiments independently implement sensing, action consequences, metabolism, and learning transitions. This permits changes to shared biology to invalidate experiments independently and makes it difficult to know which rules the deployed world would use.

Move the canonical tick transition and serializable regional state into a simulation crate. Keep experiment conditions, measurement, and report formatting in the experiment runner. Split report generation from CLI dispatch. Prefer explicit configuration of real experimental differences over a large collection of modes inside one new abstraction.

**Consider: make external-data validation consistent.** The collector parses the world ID from the MQTT topic but discards it, then archives the payload's world ID without checking agreement. Validate topic identity against payload identity before archiving so a misrouted or malformed publisher cannot silently contaminate another world's history. The API's parameterized SQL and bounded history pagination are useful existing patterns to retain.

## Verification and limits

Verification used a fresh `git archive` export of `c801baa` under `/tmp`, excluding all working-tree edits. Reproduction tests and the mutation experiment were confined to that export.

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | Passed on the committed-source export, before review probes were added. |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | Passed, including the temporary review probes. |
| `cargo build --workspace --offline` | Passed. |
| `cargo test --workspace --offline` | Exited unsuccessfully at the experiment-runner library: 59 tests passed and the existing cooperation test failed. Cargo did not complete the remaining workspace test binaries. |
| Isolated existing cooperation test | Failed reproducibly with the values shown in R4. |
| Existing persistence library tests | All 29 passed, demonstrating the missing negative cases despite green existing coverage. |
| Existing migration fault-injection tests | All 4 passed; the temporary regression probe was excluded from this run. |
| Two temporary persistence regression probes | Both failed as expected, demonstrating R2. |
| Temporary unrelated-message migration probe | Failed as expected, demonstrating R1. |
| Existing seed-100 experiment CLI | Completed with the saturated results shown in R3. |
| Existing metabolism unit tests after source restoration | All 8 passed. |
| Mutation check | Inverted the starvation onset comparison in the temporary export; the existing sustained-starvation test failed. Restored the source byte-for-byte and reran the metabolism tests successfully. |

No ESP32 build, browser runtime test, live-container recovery exercise, live broker/database integration, dependency vulnerability scan, or performance benchmark was run. A green lint result is not a claim that these paths are correct. See [codex_intention_review.md](codex_intention_review.md) for the separate comparison against the original project intention.
