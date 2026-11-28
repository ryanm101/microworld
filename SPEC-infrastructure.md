# Spec: Genesis — Foundational Infrastructure

Not itself an MVP — this is the prerequisite plumbing (consensus, tick
clock, persistence) that the actual product MVP (see
`SPEC-survival-learning.md`) runs on.

## Objective

Build the distributed infrastructure foundation for Genesis: six identical
regional nodes that discover each other, elect a fault-tolerant leader via
Raft, coordinate a global simulation tick clock, and can be paused,
checkpointed, powered off, restored onto replacement hardware, and resumed —
with zero loss of committed state.

This MVP deliberately contains **no artificial life, biology, or simulation
content** (that lives in a separate spec). It proves the hardest,
highest-risk layer — distributed consensus, persistence, and recovery —
works correctly before anything is built on top of it.

User: solo developer, running on Fedora 45 with Podman, no physical ESP32
hardware yet.

Success: the demonstration scenario below passes end-to-end, repeatably.

## Tech Stack

- Language: Rust (stable toolchain), Cargo workspace, multiple crates.
- Dev/runtime target: Linux containers via Podman (+ podman-compose or
  Quadlet — decided in Plan phase).
- Embedded target (build-only, no physical board): ESP32-S3 via ESP-IDF,
  using `std` (via `esp-idf-svc`/`esp-idf-hal`) — **not** `no_std`.
- Consensus: `openraft`.
- Serialization: `serde` + `postcard`.
- Transport: raw UDP sockets (Linux); ESP-NOW adapter stubbed/build-only
  (ESP32); in-memory fault-injecting transport for tests.
- Async runtime: `tokio` (works on both Linux and ESP-IDF `std`).
- No database, no MQTT, no web framework in this spec.

## Commands

- Build all: `make build`
- Test: `make test`
- Lint: `make lint`
- Start dev cluster: `make cluster-up`
- Stop dev cluster: `make cluster-down`
- Full demo flow: `make demo`

## Project Structure

```
genesis/
  Cargo.toml
  Makefile
  crates/
    identifiers/      WorldId, RegionId, NodeId, HardwareId, IncarnationId,
                       CheckpointId, TransactionId (newtypes)
    protocol/          message envelope, serde+postcard wire types, versioning
    transport/         Transport trait + Linux UDP + ESP-NOW stub + simulated
                       (fault-injecting) implementations
    consensus/          openraft integration: storage, network, state machine
    world-clock/        tick authorization, global tick barrier, lifecycle FSM
    persistence/         Storage trait + filesystem impl + MicroSD-stub impl;
                       checkpoint format, manifest, recovery journal
    platform-api/        Clock, RandomSource, HardwareIdentity traits
  platforms/
    linux/              UDP transport, filesystem storage, system clock
    esp32/               ESP-NOW stub, storage stub, ESP-IDF clock (build-only)
  applications/
    region-node/        the regional node binary (identical image, all 6 nodes)
    genesis-cli/         admin CLI: status/pause/resume/step/checkpoint/restore
  deployments/
    containers/Containerfile
    compose.yaml
  tests/
    unit/
    integration/
    fault-injection/
    persistence/
  docs/decisions/        ADRs (std-vs-no_std, openraft, podman, etc.)
```

## Code Style

- Rust 2021, `rustfmt` defaults, `clippy -D warnings` clean.
- Wire structs use fixed-width integer types; format correctness comes from
  serde+postcard, not memory layout.
- Errors: `thiserror` enums per library crate; `anyhow` only in binaries.
- No `unwrap()`/`expect()` outside tests and top-level `main()` boundaries.

Example (message envelope):

```rust
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Envelope {
    pub protocol_version: u16,
    pub world_id: WorldId,
    pub source_node_id: NodeId,
    pub destination_node_id: NodeId,
    pub source_incarnation: IncarnationId,
    pub message_id: u64,
    pub message_type: MessageType,
    pub sequence_number: u64,
    pub simulation_tick: u64,
    pub fragment_index: u16,
    pub fragment_count: u16,
    pub payload: Vec<u8>,
    pub checksum: u32,
}
```

## Testing Strategy

- Unit tests colocated per crate (`cargo test -p <crate>`).
- Integration tests (`tests/integration/`): multi-node discovery, election,
  tick sync, pause/resume, run against real or in-process nodes.
- Fault-injection tests (`tests/fault-injection/`): seeded, deterministic,
  using the simulated transport — packet loss/duplication/reordering/
  partition/leader-crash.
- Persistence tests (`tests/persistence/`): checkpoint → corrupt/restore →
  verify round-trip, including interrupted-write simulation.
- Gate: every item in Success Criteria has at least one automated test
  backing it. No arbitrary coverage percentage target.

## Boundaries

- **Always:** run `make lint && make test` before considering a task done;
  keep `consensus`/`world-clock`/`persistence` platform-independent (only
  reach the OS through `platform-api` traits); version the wire protocol
  explicitly.
- **Ask first:** adding any new external crate dependency; changing the
  message envelope or checkpoint schema; anything touching git remote/hosting.
- **Never:** introduce `no_std`; add web/MQTT/database dependencies into
  these crates; add any biology/brain/geography code here; silently drop or
  duplicate committed state on migration/restore paths; skip Raft safety
  tests before merging consensus changes.

## Success Criteria

End-to-end demonstration, repeatable on Podman:

1. Six regional containers start and discover each other over UDP.
2. Raft elects exactly one leader among 5 voting members (6th non-voting).
3. Simulation ticks advance in lock-step across all six regions.
4. Leader is killed; a new leader is elected within the configured timeout;
   no duplicate or skipped ticks occur.
5. Operator issues `pause`; every region completes its final authorized
   tick; a verified, checksummed global checkpoint manifest is committed.
6. All six containers are stopped.
7. One container is replaced with a blank instance; its regional checkpoint
   is restored onto it.
8. All nodes restart; each verifies region identity and simulation tick
   against the checkpoint manifest.
9. Operator issues `resume`; ticking continues from the exact pre-pause
   tick with zero loss of committed state.
10. `genesis-cli status`/`cluster-health` correctly reflect state at every
    stage above.
11. `make build` cross-compiles the ESP32 target successfully (build-only).

## Open Questions

- Podman Compose vs. Quadlet/systemd units for the dev deployment — resolve
  in Plan phase.
- Exact tick interval / heartbeat / election-timeout values — default to
  the source doc's proposed values (500ms heartbeat, 2000–4000ms election
  timeout, 1000ms tick interval) unless benchmarking says otherwise.
- Whether `genesis-cli` gets a dedicated admin protocol or reuses the UDP
  transport with a reserved management message type — resolve in Plan phase.
