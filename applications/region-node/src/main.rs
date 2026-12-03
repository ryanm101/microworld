//! Real OS-process regional node: a Raft cluster member communicating
//! over actual UDP (not the in-memory simulated transport used by the
//! test suites). Proves the shared consensus/clock engine runs as
//! genuinely separate processes, not just in-process test harnesses.
//!
//! Usage:
//!   region-node --node-id=1 --bind=127.0.0.1:9001 \
//!     --peer=2=127.0.0.1:9002 --peer=3=127.0.0.1:9003 ... \
//!     --voters=1,2,3,4,5 --learners=6 --storage-dir=/tmp/region-1 \
//!     [--bootstrap]
//!
//! `--peer` addresses accept either an IP literal (`HOST:PORT`) or a
//! resolvable hostname (`HOST:PORT`), so the same binary works for
//! loopback-based process tests and for container deployments where
//! peers are addressed by service/hostname (e.g. Podman's built-in DNS).
//! Hostname resolution retries for a few seconds at startup since a
//! peer container's network alias may not be registered the instant
//! this process starts.
//!
//! `--bootstrap` is passed to exactly one node (by convention, the
//! lowest voter id) — it calls `Raft::initialize`, adds learners, starts
//! the world, and configures every node id as a required region. Other
//! nodes start passively and begin participating once RPCs arrive.
//!
//! Scoping note: there is no admin wire protocol yet (see
//! `genesis-cli`'s module doc) — this binary runs the engine but isn't
//! reachable by `genesis-cli` over the network.
//!
//! Each region now bootstraps a real `simulation-core`-driven founder
//! population on startup and genuinely advances it one tick at a time
//! (sense/decide/move/metabolize/forage — no reproduction, no
//! cross-region migration yet). A region's own node reports its
//! completion of each tick to whichever node is currently leader over
//! a small side-channel UDP socket (`report_port`); the leader only
//! submits `AckTick` for a region once it holds real evidence that
//! region finished the tick (`should_ack_region`), not unconditionally.

use consensus::{run_pump, GenesisNetworkFactory, GenesisStorage, NetworkShared};
use identifiers::{IncarnationId, NodeId, WorldId};
use openraft::storage::Adaptor;
use openraft::{BasicNode, Config, Raft};
use platforms_linux::{FilesystemStorage, UdpTransport};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use transport::{ReliableChannel, ReliableChannelConfig};

/// Resolves a peer address spec that may be an IP literal or a
/// hostname (e.g. a container's service name). IP literals resolve
/// instantly; hostnames are retried for a bounded window to tolerate
/// a peer container's DNS alias not being registered yet at the
/// instant this process starts.
fn resolve_peer_addr(spec: &str) -> SocketAddr {
    resolve_peer_addr_with_timeout(spec, Duration::from_secs(15))
}

fn resolve_peer_addr_with_timeout(spec: &str, timeout: Duration) -> SocketAddr {
    if let Ok(addr) = spec.parse::<SocketAddr>() {
        return addr;
    }

    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Ok(mut addrs) = spec.to_socket_addrs() {
            if let Some(addr) = addrs.next() {
                return addr;
            }
        }
        if std::time::Instant::now() >= deadline {
            panic!("failed to resolve peer address '{spec}' within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct Args {
    node_id: u64,
    bind: SocketAddr,
    peers: Vec<(u64, String)>,
    voters: Vec<u64>,
    learners: Vec<u64>,
    storage_dir: String,
    bootstrap: bool,
    checkpoint_path: Option<String>,
    manifest_path: Option<String>,
    mqtt_host: Option<String>,
    mqtt_port: Option<u16>,
    world_id: u64,
    /// Optional path to dump this region's real population (the
    /// `simulation_core`-driven founders and whatever's left of them)
    /// to on a clean shutdown — purely for after-the-fact inspection.
    /// Deliberately independent of `--checkpoint`/`--manifest`: wiring
    /// population checkpoints into the cluster's real `Checkpointing`
    /// lifecycle (leader-coordinated, restorable, part of the
    /// consistency-checked backup set) is out of scope for this pass —
    /// see `crates/persistence` and `genesis-cli`'s checkpoint command
    /// for that real path.
    population_checkpoint_out: Option<String>,
    /// Optional directory to periodically write real per-tick replay
    /// snapshots to, in the exact layout `observatory-api`'s replay
    /// endpoints expect (`{dir}/world-{id}/region-{id}/tick-{tick}.bin` —
    /// see `applications/observatory-api/src/replay.rs::checkpoint_path`).
    /// `None` by default: the observatory must never be required for the
    /// simulation to run, so this is opt-in only.
    replay_snapshot_dir: Option<String>,
    /// How many ticks apart to write a snapshot. Writing every single
    /// tick would be wasteful disk I/O for a cluster that's just being
    /// watched occasionally; configurable rather than hardcoded.
    replay_snapshot_interval: u64,
    /// How many of the most recent snapshots to keep per region before
    /// deleting older ones — an unbounded per-tick archive on a
    /// long-running cluster would otherwise grow disk usage without
    /// bound.
    replay_snapshot_keep: usize,
    /// See [`PopulationConfig`] for why this and `max_q_table_entries`
    /// are a paired trade-off, not two independent knobs.
    founders_per_region: u32,
    max_q_table_entries: usize,
}

fn parse_args() -> Args {
    let mut node_id = None;
    let mut bind = None;
    let mut peers = Vec::new();
    let mut voters = Vec::new();
    let mut learners = Vec::new();
    let mut storage_dir = None;
    let mut bootstrap = false;
    let mut checkpoint_path = None;
    let mut manifest_path = None;
    let mut mqtt_host = None;
    let mut mqtt_port = None;
    let mut world_id = 1u64;
    let mut population_checkpoint_out = None;
    let mut replay_snapshot_dir = None;
    let mut replay_snapshot_interval = 10u64;
    let mut replay_snapshot_keep = 50usize;
    let mut founders_per_region = None;
    let mut max_q_table_entries = None;

    for arg in std::env::args().skip(1) {
        if arg == "--bootstrap" {
            bootstrap = true;
        } else if let Some(v) = arg.strip_prefix("--node-id=") {
            node_id = Some(v.parse().expect("--node-id must be a u64"));
        } else if let Some(v) = arg.strip_prefix("--bind=") {
            bind = Some(v.parse().expect("--bind must be HOST:PORT"));
        } else if let Some(v) = arg.strip_prefix("--storage-dir=") {
            storage_dir = Some(v.to_string());
        } else if let Some(v) = arg.strip_prefix("--checkpoint=") {
            checkpoint_path = Some(v.to_string());
        } else if let Some(v) = arg.strip_prefix("--manifest=") {
            manifest_path = Some(v.to_string());
        } else if let Some(v) = arg.strip_prefix("--mqtt-host=") {
            mqtt_host = Some(v.to_string());
        } else if let Some(v) = arg.strip_prefix("--mqtt-port=") {
            mqtt_port = Some(v.parse().expect("--mqtt-port must be a u16"));
        } else if let Some(v) = arg.strip_prefix("--world-id=") {
            world_id = v.parse().expect("--world-id must be a u64");
        } else if let Some(v) = arg.strip_prefix("--population-checkpoint-out=") {
            population_checkpoint_out = Some(v.to_string());
        } else if let Some(v) = arg.strip_prefix("--replay-snapshot-dir=") {
            replay_snapshot_dir = Some(v.to_string());
        } else if let Some(v) = arg.strip_prefix("--replay-snapshot-interval=") {
            replay_snapshot_interval = v.parse().expect("--replay-snapshot-interval must be a u64");
        } else if let Some(v) = arg.strip_prefix("--replay-snapshot-keep=") {
            replay_snapshot_keep = v.parse().expect("--replay-snapshot-keep must be a usize");
        } else if let Some(v) = arg.strip_prefix("--founders-per-region=") {
            founders_per_region = Some(v.parse().expect("--founders-per-region must be a u32"));
        } else if let Some(v) = arg.strip_prefix("--max-q-table-entries=") {
            max_q_table_entries = Some(v.parse().expect("--max-q-table-entries must be a usize"));
        } else if let Some(v) = arg.strip_prefix("--peer=") {
            let (id, addr) = v.split_once('=').expect("--peer must be ID=HOST:PORT");
            peers.push((id.parse().expect("peer id must be a u64"), addr.to_string()));
        } else if let Some(v) = arg.strip_prefix("--voters=") {
            voters = v.split(',').map(|s| s.parse().unwrap()).collect();
        } else if let Some(v) = arg.strip_prefix("--learners=") {
            learners = v
                .split(',')
                .filter(|s| !s.is_empty())
                .map(|s| s.parse().unwrap())
                .collect();
        }
    }

    Args {
        node_id: node_id.expect("--node-id is required"),
        bind: bind.expect("--bind is required"),
        peers,
        voters,
        learners,
        storage_dir: storage_dir.expect("--storage-dir is required"),
        bootstrap,
        checkpoint_path,
        manifest_path,
        mqtt_host: mqtt_host.or_else(|| std::env::var("GENESIS_MQTT_HOST").ok()),
        mqtt_port: mqtt_port.or_else(|| {
            std::env::var("GENESIS_MQTT_PORT")
                .ok()
                .map(|v| v.parse().expect("GENESIS_MQTT_PORT must be a u16"))
        }),
        world_id,
        population_checkpoint_out,
        replay_snapshot_dir,
        replay_snapshot_interval,
        replay_snapshot_keep,
        founders_per_region: founders_per_region
            .or_else(|| {
                std::env::var("GENESIS_FOUNDERS_PER_REGION")
                    .ok()
                    .map(|v| v.parse().expect("GENESIS_FOUNDERS_PER_REGION must be a u32"))
            })
            .unwrap_or(PopulationConfig::default().founders_per_region),
        max_q_table_entries: max_q_table_entries
            .or_else(|| {
                std::env::var("GENESIS_MAX_Q_TABLE_ENTRIES")
                    .ok()
                    .map(|v| v.parse().expect("GENESIS_MAX_Q_TABLE_ENTRIES must be a usize"))
            })
            .unwrap_or(PopulationConfig::default().max_q_table_entries),
    }
}

/// Builds the real `MqttSinkConfig` for a given node from `Args`, so the
/// host/port/client-id derivation is unit-testable without needing an
/// actual broker. Pure data mapping only — connecting happens separately.
fn mqtt_sink_config(
    node_id: u64,
    mqtt_host: &str,
    mqtt_port: Option<u16>,
) -> telemetry::MqttSinkConfig {
    telemetry::MqttSinkConfig {
        broker_host: mqtt_host.to_string(),
        broker_port: mqtt_port.unwrap_or(1883),
        client_id: telemetry::unique_client_id(&format!("region-node-{node_id}")),
        sink: telemetry::SinkConfig::default(),
    }
}

/// Builds the real telemetry sink for this node. If `mqtt_host` is set,
/// attempts to connect to a real broker; on ANY failure (unreachable
/// broker, task panic), falls back to the in-memory sink rather than
/// propagating the error — per this project's hard rule that the
/// observatory (and, by extension, telemetry publication failing) must
/// never be able to stop or crash the simulation. `MqttSink::connect`
/// blocks internally (see its doc comment), so it runs in
/// `spawn_blocking`, not directly on this async task; `.publish()`
/// afterward is a plain channel push and is safe to call directly.
async fn build_telemetry_sink(
    node_id: u64,
    mqtt_host: Option<&str>,
    mqtt_port: Option<u16>,
) -> Box<dyn telemetry::TelemetrySink> {
    let Some(host) = mqtt_host else {
        return Box::new(telemetry::InMemorySink::new(
            telemetry::SinkConfig::default(),
        ));
    };

    let config = mqtt_sink_config(node_id, host, mqtt_port);
    let connect_result =
        tokio::task::spawn_blocking(move || telemetry::MqttSink::connect(config)).await;

    match connect_result {
        Ok(Ok(sink)) => Box::new(sink),
        Ok(Err(e)) => {
            eprintln!(
                "region-node {node_id}: could not connect to MQTT broker at {host} \
                 ({mqtt_port:?}): {e:?} — falling back to in-memory telemetry (not fatal)"
            );
            Box::new(telemetry::InMemorySink::new(
                telemetry::SinkConfig::default(),
            ))
        }
        Err(e) => {
            eprintln!(
                "region-node {node_id}: MQTT connect task panicked: {e:?} — falling back to \
                 in-memory telemetry (not fatal)"
            );
            Box::new(telemetry::InMemorySink::new(
                telemetry::SinkConfig::default(),
            ))
        }
    }
}

/// Real Success Criterion 8 ("nodes verify tick against the manifest on
/// restart"): if a checkpoint file is present at `--checkpoint=`, verify
/// it against the manifest at `--manifest=` (if that's also available)
/// before this node is allowed to proceed. A positive disagreement
/// (wrong tick, wrong checkpoint, corrupt bytes) is fatal — this
/// deliberately panics rather than silently continuing, matching every
/// other fail-loudly startup check in this binary. A missing checkpoint
/// (fresh node) or missing manifest (not co-located) are both legitimate
/// and simply logged.
fn verify_local_checkpoint_or_die(
    node_id: u64,
    checkpoint_path: &Option<String>,
    manifest_path: &Option<String>,
) {
    let checkpoint_bytes = checkpoint_path.as_ref().map(|p| {
        std::fs::read(p).unwrap_or_else(|e| panic!("failed to read checkpoint at {p}: {e}"))
    });
    let manifest = manifest_path.as_ref().map(|p| {
        let bytes =
            std::fs::read(p).unwrap_or_else(|e| panic!("failed to read manifest at {p}: {e}"));
        postcard::from_bytes::<persistence::GlobalManifest>(&bytes)
            .unwrap_or_else(|e| panic!("failed to decode manifest at {p}: {e}"))
    });

    match world_clock::checkpoint::verify_local_checkpoint_on_startup(
        node_id,
        checkpoint_bytes.as_deref(),
        manifest.as_ref(),
    ) {
        Ok(world_clock::checkpoint::StartupCheckpointVerification::Fresh) => {
            println!("region-node {node_id}: no local checkpoint found, starting fresh");
        }
        Ok(world_clock::checkpoint::StartupCheckpointVerification::Verified { tick }) => {
            println!(
                "region-node {node_id}: local checkpoint verified against manifest at tick {tick}"
            );
        }
        Ok(world_clock::checkpoint::StartupCheckpointVerification::Unverifiable) => {
            println!(
                "region-node {node_id}: local checkpoint present but no manifest available to verify it against — proceeding unverified"
            );
        }
        Err(e) => {
            panic!(
                "region-node {node_id}: local checkpoint disagrees with the manifest, refusing \
                 to start: {e}"
            );
        }
    }
}

/// Converts this process's real lifecycle state into the telemetry crate's
/// independent mirror enum. `telemetry` has zero dependency on `consensus`
/// (see `crates/telemetry/src/lib.rs`'s doc comment) — this conversion is
/// why that boundary doesn't need a `From` impl living in either crate.
fn to_telemetry_lifecycle(state: consensus::LifecycleState) -> telemetry::TelemetryLifecycleState {
    use consensus::LifecycleState as C;
    use telemetry::TelemetryLifecycleState as T;
    match state {
        C::Uninitialised => T::Uninitialised,
        C::Initialising => T::Initialising,
        C::Running => T::Running,
        C::Pausing => T::Pausing,
        C::Checkpointing => T::Checkpointing,
        C::Paused => T::Paused,
        C::Resuming => T::Resuming,
        C::Maintenance => T::Maintenance,
        C::Recovering => T::Recovering,
        C::Degraded => T::Degraded,
        C::Failed => T::Failed,
        C::Shutdown => T::Shutdown,
    }
}

/// Emits `WorldStatus`/`WorldClock` telemetry for the current state. Per
/// this spec's Boundaries ("never let the observatory gate or block
/// simulation progression"), a publish failure is deliberately swallowed,
/// not propagated — telemetry is loss-tolerant by design, the real tick
/// loop must never stall or panic because of it.
fn emit_telemetry(
    sink: &mut dyn telemetry::TelemetrySink,
    world_id: Option<u64>,
    lifecycle: consensus::LifecycleState,
    authorized_tick: u64,
) {
    let Some(world_id) = world_id else {
        return;
    };
    let status = telemetry::WorldStatus {
        world_id,
        lifecycle: to_telemetry_lifecycle(lifecycle),
    };
    if let Ok(bytes) = postcard::to_allocvec(&status) {
        let _ = sink.publish(&telemetry::world_status_topic(world_id), &bytes);
    }
    let clock = telemetry::WorldClock {
        world_id,
        authorized_tick,
    };
    if let Ok(bytes) = postcard::to_allocvec(&clock) {
        let _ = sink.publish(&telemetry::world_clock_topic(world_id), &bytes);
    }
}

/// How many founders populate a region on first bootstrap — Phase B's
/// `FIXED` default (SPEC-survival-learning.md §3.3).
const FOUNDERS_PER_REGION: u32 = 20;

/// Population size x per-individual Q-table capacity is a real memory
/// trade-off, not two independent knobs — see
/// `docs/hardware/flash-and-memory-budget.md` for the full math behind
/// why the defaults here (20 founders, 500 Q-table entries) were
/// chosen to fit the ESP32-S3's 8 MiB of PSRAM with real headroom to
/// spare, not just "whatever happened to work on a Linux dev host."
/// Configurable via `--founders-per-region=`/`--max-q-table-entries=`
/// (or `GENESIS_FOUNDERS_PER_REGION`/`GENESIS_MAX_Q_TABLE_ENTRIES`) so
/// a Linux-only experiment that doesn't need to fit on real hardware
/// can raise either without recompiling — and so whoever eventually
/// tunes this for real ESP32 deployment (once
/// `tasks/plan-physical-deployment.md`'s HW3.4 has real MicroSD
/// numbers) has a lever to pull instead of a constant to edit.
#[derive(Debug, Clone, Copy)]
struct PopulationConfig {
    founders_per_region: u32,
    max_q_table_entries: usize,
}

impl Default for PopulationConfig {
    fn default() -> Self {
        Self {
            founders_per_region: FOUNDERS_PER_REGION,
            max_q_table_entries: brain_tabular::TabularConfig::default().max_q_table_entries,
        }
    }
}

/// `brain_tabular::TabularConfig::lambda` for every founder/newborn
/// spawned by this binary's live population — SARSA(λ) eligibility
/// traces, so a multi-step setup chain with zero reward at every
/// intermediate step (tool-assisted hunting, vocalisation/
/// communication, fire-starting) can have its terminal payoff
/// strengthen the earlier steps in a single `learn()` call, instead of
/// requiring flat epsilon-greedy exploration to revisit the exact same
/// discretized state sequence enough times for plain one-step SARSA to
/// ever propagate it back (see `docs/mechanics/brain.md`'s SARSA(λ)
/// section).
///
/// **Placeholder, uncalibrated** against any real region-node
/// experiment — same discipline as this project's other recent
/// uncalibrated-constant additions (e.g. `simulation-core`'s thermal
/// constants). `0.8` is picked from the standard SARSA(λ) literature
/// range (0.7-0.9 is the usual starting band quoted for control tasks)
/// rather than from anything measured in this codebase; it trades off
/// fast backward credit propagation (closer to `1.0`) against bounded
/// variance/trace lifetime (closer to `0.0`). Deliberately *not*
/// applied to `experiment-runner`'s own, independently-calibrated
/// `TabularConfig` constructions (`cognitive_evolution_experiment.rs`)
/// — those stay at `lambda = 0.0` until someone explicitly re-runs
/// their experiments with this turned on.
const TABULAR_LAMBDA: f32 = 0.8;

/// `next_newborn_id`'s base offset (`region*1_000_000 + 500_000`) —
/// founders occupy `region*1_000_000 .. +founders_per_region`, so this
/// is also the ceiling `founders_per_region` must stay under (see
/// `PopulationConfig::validate`).
const NEWBORN_ID_BASE_OFFSET: u32 = 500_000;

impl PopulationConfig {
    /// Checked at the one place `founders_per_region` actually gets
    /// turned into population state (`RegionPopulation::bootstrap_with_config`/
    /// `try_restore_from_bytes`), rather than trusting every caller
    /// (CLI parsing, tests, ...) to validate it themselves. Guards two
    /// real invariants an adversarial review found this config could
    /// otherwise violate:
    /// - A `founders_per_region` at or above `NEWBORN_ID_BASE_OFFSET`
    ///   would let a founder's own ID collide with the newborn ID
    ///   space.
    /// - `carrying_capacity()`'s `founders_per_region * 2` could
    ///   overflow `u32` for a large enough value — moot once the above
    ///   is enforced, since `NEWBORN_ID_BASE_OFFSET * 2` is nowhere
    ///   near `u32::MAX`.
    fn validate(self) {
        assert!(
            self.founders_per_region < NEWBORN_ID_BASE_OFFSET,
            "founders_per_region ({}) must stay below {NEWBORN_ID_BASE_OFFSET} — at or above \
             it, a founder's ID would collide with the newborn ID space (region*1_000_000 + \
             {NEWBORN_ID_BASE_OFFSET} onward)",
            self.founders_per_region
        );
    }

    fn tabular_config(self) -> brain_tabular::TabularConfig {
        brain_tabular::TabularConfig {
            max_q_table_entries: self.max_q_table_entries,
            lambda: TABULAR_LAMBDA,
            ..Default::default()
        }
    }

    /// Maximum living population reproduction is allowed to grow this
    /// region to. Deliberately *above* `founders_per_region`, not equal
    /// to it: a cap exactly at the founder count means the population
    /// starts "at capacity" and conception can never be attempted until
    /// the first death opens a slot — directly fighting the ~2,000-tick
    /// gestation clock (`reproduction::FertilityConfig::default()`)
    /// instead of giving it a head start. 2x uses exactly the headroom
    /// `docs/hardware/flash-and-memory-budget.md` already reasoned
    /// about and left unused (500-entry Q-tables at 20 founders sits at
    /// ~2.1 MiB, under half of the ESP32-S3's 8 MiB PSRAM budget "so
    /// there's real headroom left ... for population growth" — this is
    /// that growth actually happening, not a new, unbudgeted risk).
    fn carrying_capacity(self) -> u32 {
        self.founders_per_region * 2
    }

    /// Prints the real worst-case memory consequence of this config —
    /// informational, not a hard gate (a Linux dev host's RAM budget is
    /// nothing like the ESP32-S3's 8 MiB of PSRAM, so there's no single
    /// "too much" threshold this binary could enforce correctly for
    /// every target it runs on). Anyone narrowing in on real hardware
    /// numbers should read this against
    /// `docs/hardware/flash-and-memory-budget.md`'s PSRAM budget, not
    /// just trust it fits because the process started.
    fn log_memory_budget(self, node_id: u64) {
        let per_individual =
            brain_tabular::worst_case_q_table_bytes(self.max_q_table_entries, std::mem::size_of::<usize>());
        let population_total = per_individual * self.founders_per_region as usize;
        println!(
            "region-node {node_id}: population config: {} founders x {} max Q-table entries \
             = {:.2} MiB worst-case Q-table memory for this region ({:.1} KiB/individual)",
            self.founders_per_region,
            self.max_q_table_entries,
            population_total as f64 / (1024.0 * 1024.0),
            per_individual as f64 / 1024.0,
        );
    }
}

/// A region-node, once it has actually advanced its own real population
/// through `tick`, reports that to whoever is currently leader over a
/// small dedicated UDP side-channel (not the Raft RPC transport) — this
/// is what lets the leader's `AckTick` submission become conditional on
/// genuine regional work instead of synthesizing an ack for every
/// region, closing finding I1. Deliberately not wrapped in the full
/// `ReliableChannel` framing used for Raft RPCs: at-least-once-ish UDP
/// is enough here, since a report is naturally idempotent (resending
/// the same `(region_id, tick)` is harmless) and stale reports for a
/// tick the cluster has already moved past are simply ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct RegionTickReport {
    region_id: u64,
    tick: u64,
}

/// The UDP port this node's tick-completion reports are sent/received
/// on, derived from its Raft RPC bind port by a fixed offset — avoids
/// needing a second `--peer=`-style address list just for this
/// side-channel, since every peer's report port is computable from the
/// same address spec already used for Raft.
fn report_port(raft_port: u16) -> u16 {
    raft_port.saturating_add(1000)
}

/// Whether the leader should submit `AckTick` for `region_id` at
/// `authorized_tick` right now — the real replacement for "ack every
/// required region immediately because Phase A had no workload to wait
/// on". Requires a real `RegionTickReport` received *for this exact
/// tick* — not an older one, and not assumed. The leader's own region
/// is treated no differently: it inserts its own report into
/// `received_reports` locally (see `main`) instead of looping a
/// datagram back to itself.
fn should_ack_region(
    region_id: u64,
    received_reports: &HashMap<u64, u64>,
    authorized_tick: u64,
) -> bool {
    received_reports.get(&region_id) == Some(&authorized_tick)
}

/// One region's real, in-process population plus the terrain/foraging
/// state it lives on — the actual simulation workload this node's
/// tick-acknowledgement now genuinely waits on, instead of synthesizing
/// an ack with nothing behind it.
///
/// `regions` always holds exactly this node's own region — it's shaped
/// as the `HashMap` `simulation_core`'s tick orchestration expects (so
/// a neighbour region could be added later once cross-region migration
/// is wired up) rather than because this node currently has more than
/// one entry in it.
struct RegionPopulation {
    regions: HashMap<identifiers::RegionId, simulation_core::RegionRuntime>,
    individuals: Vec<simulation_core::SimIndividual>,
    /// The highest authorized tick this node has actually finished
    /// advancing its own population through.
    last_completed_tick: Option<u64>,
    /// In-progress pregnancies, keyed by mother. Not part of
    /// `simulation_core::SimIndividual` (shared with other binaries/
    /// tests that have no reason to carry reproduction state) — tracked
    /// here instead, alongside this struct's other population-level
    /// bookkeeping. Not persisted across a restart: an in-flight
    /// pregnancy lost on restart is an accepted, narrow limitation, the
    /// same way `last_completed_tick` already resets.
    pregnancies: HashMap<identifiers::IndividualId, reproduction::Pregnancy>,
    /// Parentage/generation for every individual this node has created
    /// via birth. Founders have no entry here — generation 0, no
    /// recorded parents, matching `individual_to_record`'s existing
    /// `genealogy: None` for them.
    genealogies: HashMap<identifiers::IndividualId, reproduction::Genealogy>,
    /// Next ID to assign to a newborn in this region. Starts at
    /// `region*1_000_000 + 500_000` — founders occupy
    /// `region*1_000_000 .. +founders_per_region` (see
    /// `biology::founders::generate_founders_with`'s doc comment), so
    /// this reserves the upper half of the region's 1-million-ID block
    /// for births, comfortably more than `carrying_capacity` will ever
    /// need.
    next_newborn_id: u64,
    /// Maximum living population this region allows via reproduction.
    /// Unbounded reproduction is a real resource-exhaustion bug, not a
    /// biologically meaningful outcome — this node runs forever, unlike
    /// a bounded-tick experiment, so it needs its own cap even though
    /// `applications/experiment-runner`'s baseline (B5.3) wiring
    /// doesn't have one.
    carrying_capacity: u32,
    /// The world seed this population was generated from — kept around
    /// so a newborn's RNG derivation stays seed-deterministic (same
    /// seed, same run of births) rather than depending only on the
    /// child's ID.
    world_seed: u64,
    /// Tick each dead individual was first noticed dead — bounds how
    /// long a corpse is kept in memory (see `prune_dead_individuals`).
    /// Not persisted across a restart (same accepted-limitation
    /// category as `pregnancies`): a corpse restored from a checkpoint
    /// gets its retention window restarted from the restart tick rather
    /// than continuing where it left off, so it may linger somewhat
    /// longer than intended, never shorter.
    death_ticks: HashMap<identifiers::IndividualId, u64>,
    /// SPEC-discovery-and-chronicle.md's gap-closing task: chronicle's
    /// `Event`/`EventLog`/`SustainableHarvestTracker` types existed
    /// (Tasks D2.1/D2.2/D3.1) with real detection logic and real unit
    /// tests, but no live caller ever fed them real per-tick data —
    /// this is that wiring. Both are chronicle's own owned types,
    /// mutated only here (never by `crates/chronicle` itself, which
    /// stays `&`-only internally per its architectural invariant — see
    /// `chronicle::lib`'s doc comment) — the same "this binary owns the
    /// bookkeeping, the library crate only computes it" split already
    /// used for `pregnancies`/`genealogies`/`death_ticks` above.
    ///
    /// Not persisted across a restart (same accepted-limitation
    /// category as `pregnancies`/`death_ticks`): a fresh `EventLog`/
    /// `SustainableHarvestTracker` on restart means a sustained-harvest
    /// streak or the bounded event history can restart from empty —
    /// narrower, not incorrect (a milestone that already happened
    /// before a restart did happen; this binary just no longer
    /// remembers narrating it, same category of loss telemetry/
    /// observability is already allowed to have, per
    /// `SPEC-web-observatory.md`'s stated tolerance).
    event_log: chronicle::EventLog,
    harvest_tracker: chronicle::SustainableHarvestTracker,
    /// SPEC-discovery-and-chronicle.md's checkpoint gap-closing task:
    /// the live rolling-window accumulator `chronicle::era::Era`
    /// classification needs (Task D4.1 defined the type with real unit
    /// tests; nothing fed it real per-tick data until now). Fed a real
    /// `chronicle::ResourceUsageFact` whenever this tick's `Ingest`
    /// actually consumed something (`TickOutcome::harvested`) — see
    /// `advance_one_tick`'s feeding call site for the exact fact shape
    /// and its one documented simplification (event-weighted, not
    /// literal-energy-weighted, since `TickOutcome` deliberately
    /// doesn't expose the raw consumed amount/kind pair — see
    /// `TickOutcome`'s own doc comment). Never persisted directly (see
    /// `chronicle_snapshot`'s doc comment) — only its *current*
    /// `.classify()` output is.
    era_window: chronicle::ResourceUsageWindow,
    /// The naming-threshold rolling window Task D5.1 defined
    /// (`chronicle::SelfNamingWindow`) with real unit tests, kept here
    /// as live per-region state. **Now actually fed real data**
    /// (SPEC-communication-social.md's gap-closing task): this binary
    /// has a real `communication` call site
    /// (`simulation_core::apply_tick_communication`, dispatched from a
    /// live `motor::ActionKind::Vocalise`), so every
    /// `chronicle::IndividualSnapshot` built each tick now sets a real
    /// `strongest_signal_outcome_strength` (see `advance_one_tick`'s
    /// `strongest_signal_outcome_strength` helper call), and
    /// `feed_naming_window` records a real `chronicle::
    /// SignalAssociationFact` here whenever a real association crosses
    /// `chronicle::SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD`. A population
    /// whose founders never happen to vocalise near each other enough to
    /// cross `chronicle::SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD`/
    /// `SELF_NAMING_MINIMUM_INDEPENDENT_INDIVIDUALS` still correctly
    /// stays at `PopulationLabel::Default` — that's the real threshold
    /// working as designed, not a lingering gap.
    naming_window: chronicle::SelfNamingWindow,
    /// Per-population "has this population-wide milestone already been
    /// recorded at least once" flags, for the four `chronicle::Event`
    /// variants Success Criterion 3 frames as "first X" milestones
    /// (`ToolAssistedHuntSucceeded`/`ScavengedCarrion`/`CraftedObject`/
    /// `SignalOutcomeAssociationLearned`). Deliberately tracked here,
    /// outside `event_log`: `chronicle::EventLog` is a bounded FIFO
    /// (see its doc comment) that can evict the original first-
    /// occurrence record once capacity is exceeded, which would make a
    /// dedup check against the log's *current* contents alone
    /// eventually forget a milestone was already seen and start
    /// re-recording it — this flag set is unaffected by that eviction
    /// since it never shrinks. `chronicle::events`'s own module doc
    /// explicitly leaves "first occurrence only" as caller policy (see
    /// its "Detection architecture" section) — this is that policy,
    /// not something `detect_events` itself does.
    milestones_recorded: MilestoneFlags,
    /// SPEC-discovery-and-chronicle.md's Open Question on "simulated
    /// informal leadership": `chronicle::LeadershipWindow` existed with
    /// real unit tests, but nothing fed it real per-tick data until
    /// this task wired `simulation_core::apply_tick_imitation` (a real
    /// `social::imitate` call, previously never reached by any live
    /// tick loop) into this binary's own tick loop. Fed one real
    /// `chronicle::ImitationFact` per real imitation event
    /// `apply_tick_imitation` actually reports — see `advance_one_tick`'s
    /// feeding call site. Same "this binary owns the bookkeeping, the
    /// library crate only computes it" split, and the same not-
    /// persisted-across-a-restart acceptance already documented for
    /// `era_window`/`naming_window` above (a restart's rolling window
    /// restarts empty; narrower, not incorrect).
    leadership_window: chronicle::LeadershipWindow,
    /// Formal, gameplay-affecting leadership — a wholly separate tally
    /// from `leadership_window` above, fed from the same real
    /// `simulation_core::apply_tick_imitation` events but never shared
    /// with it (see `social::election`'s module doc for why). Same
    /// not-persisted-across-a-restart acceptance as `leadership_window`.
    election: social::ElectionState,
}

/// See `RegionPopulation::milestones_recorded`'s doc comment.
#[derive(Debug, Clone, Copy, Default)]
struct MilestoneFlags {
    tool_assisted_hunt_succeeded: bool,
    scavenged_carrion: bool,
    crafted_object: bool,
    signal_outcome_association_learned: bool,
}

impl RegionPopulation {
    /// Deterministically generates this region's terrain and a fresh
    /// `FIXED`-mode founder population from `world_seed` — the same
    /// geography/ecology/biology/brain wiring already proven in
    /// `crates/biology/tests/checkpoint_b3_brain_loop.rs` and
    /// `applications/experiment-runner`, now driving the real
    /// deployable binary instead of only test/experiment harnesses.
    /// Test-only: `main()` always calls
    /// [`restore_or_bootstrap_with_config`](Self::restore_or_bootstrap_with_config)
    /// directly, since it needs the real configured
    /// [`PopulationConfig`], not the default.
    #[cfg(test)]
    fn bootstrap(world_seed: u64, node_id: u64) -> Self {
        Self::bootstrap_with_config(world_seed, node_id, PopulationConfig::default())
    }

    /// Like [`bootstrap`](Self::bootstrap), but with an explicit
    /// [`PopulationConfig`] instead of the default
    /// founders-per-region/Q-table-capacity pair.
    fn bootstrap_with_config(world_seed: u64, node_id: u64, config: PopulationConfig) -> Self {
        config.validate();
        let region_id = identifiers::RegionId::new(node_id);
        let runtime = simulation_core::RegionRuntime::generate(world_seed, region_id);
        let start = simulation_core::first_passable_tile(&runtime.map);
        let tabular_config = config.tabular_config();
        let individuals = simulation_core::generate_population(
            world_seed,
            region_id,
            config.founders_per_region,
            start,
            |seed| Box::new(brain_tabular::TabularBrain::new(seed, tabular_config.clone())),
        );
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);
        Self {
            regions,
            individuals,
            last_completed_tick: None,
            pregnancies: HashMap::new(),
            genealogies: HashMap::new(),
            next_newborn_id: region_id.value() * 1_000_000 + NEWBORN_ID_BASE_OFFSET as u64,
            carrying_capacity: config.carrying_capacity(),
            world_seed,
            death_ticks: HashMap::new(),
            event_log: chronicle::EventLog::new(chronicle::EventLogConfig::default()),
            harvest_tracker: chronicle::SustainableHarvestTracker::new(),
            era_window: chronicle::ResourceUsageWindow::with_default_capacity(),
            naming_window: chronicle::SelfNamingWindow::with_default_capacity(),
            milestones_recorded: MilestoneFlags::default(),
            leadership_window: chronicle::LeadershipWindow::with_default_capacity(),
            election: social::ElectionState::new(),
        }
    }

    /// Advances every living individual through exactly one real tick.
    /// Cross-region migration is intentionally not attempted here — this
    /// node only has its own region's `RegionRuntime` on hand, so a move
    /// that would cross a boundary is simply not completed (the same
    /// "no neighbour entry" behaviour `simulation_core` documents),
    /// rather than requiring the distributed migration transaction path
    /// this pass deliberately doesn't wire up.
    fn advance_one_tick(&mut self, tick: u64) {
        // Every experiment harness in `applications/experiment-runner`
        // regenerates each region's food once per tick before
        // individuals act; this binary was missing that call entirely,
        // so food patches only ever depleted and never recovered —
        // guaranteed eventual total starvation with no way back.
        for region in self.regions.values_mut() {
            region.food.regenerate_all();
            // SPEC-thermal-and-shelter.md Task T2.3: a real `FireGrid`
            // entry's fuel only decays once something actually drives
            // it forward each tick — `simulation_core` (which only ever
            // sees one individual plus shared region state, per
            // `advance_individual_one_tick`'s own doc comment) has no
            // single-call-per-tick driver of its own, so this binary
            // owns it, the same "per-tick driver lives in the real
            // caller" shape `food.regenerate_all()` right above already
            // has.
            region.fire.advance_all();
        }
        let layout = migration::RegionGridLayout::default();
        let boundary_config = migration::BoundaryConfig::default();
        let metabolic_config = biology::MetabolicConfig::default();
        // SPEC-communication-social.md's gap-closing task: real `Vocalise`
        // production/propagation needs a real `SignalRepertoire`/
        // `PropagationConfig`. Both are cheap, stateless, and fully
        // deterministic given a fixed size/config (`SignalRepertoire::new`
        // has no RNG dependency at all — see that type's own doc comment),
        // so there's no reason to carry either as persistent
        // `RegionPopulation` state; building them fresh each tick is
        // exactly as real as storing them.
        let repertoire = communication::SignalRepertoire::default_size();
        let propagation_config = communication::PropagationConfig::default();
        // First pass: advance every individual's own sense/decide/act/
        // consequences through `advance_individual_one_tick`. This only
        // ever sees one individual plus shared terrain/foraging state —
        // it cannot resolve `Strike`/`PhysicalInteraction` (which need
        // to see *another* individual) itself. `was_alive_before_this_tick`/
        // `outcome` are kept per-individual (same index as
        // `self.individuals`) for the snapshot-building pass below.
        //
        // Skipping harvest/era bookkeeping for an individual already
        // dead *before* this tick started (a retained corpse — see
        // `CORPSE_RETENTION_TICKS`) is still checked *before* calling
        // `advance_individual_one_tick` (not after): an individual that
        // dies *during* this tick still gets real bookkeeping, since
        // death is permanent and this flag can only ever go
        // true-to-false once.
        let mut tick_bookkeeping = Vec::with_capacity(self.individuals.len());
        for individual in &mut self.individuals {
            let was_alive_before_this_tick = individual.biology.is_alive();
            let outcome = simulation_core::advance_individual_one_tick(
                individual,
                &mut self.regions,
                &layout,
                &boundary_config,
                &metabolic_config,
                tick,
            );
            tick_bookkeeping.push((was_alive_before_this_tick, outcome));
        }
        // Second: resolve this tick's real `Strike`/`PhysicalInteraction`
        // consequences across the whole population — SPEC-discovery-and-
        // chronicle.md's established pattern (`simulation_core::
        // apply_tick_discovery`) extended to the one case it couldn't
        // cover on its own. Must run after every individual's own
        // `advance_individual_one_tick` call above (it needs this tick's
        // final, post-movement positions), and before the snapshot pass
        // below (so a `Strike`-induced death is visible to
        // `detect_events` on the exact tick it happened, not one tick
        // late, and `recently_injured` reflects this tick's real
        // interaction history, not a stale one).
        simulation_core::apply_tick_social_interactions(&mut self.individuals, tick);
        // Third: resolve this tick's real `Vocalise` production/
        // perception — SPEC-communication-social.md's gap-closing task,
        // the identical kind of gap `apply_tick_social_interactions`
        // closed for `Strike`/`PhysicalInteraction` just above: a real
        // `communication::VocalSignal`/`memory::AssociativeMemory`
        // existed and were tested, and `motor::ActionKind::Vocalise` was
        // already selectable by a live brain, but nothing in this live
        // tick loop ever produced or perceived a real signal. Must run
        // after every individual's own tick (needs final positions/
        // `last_action`) and, like the social pass above, before the
        // snapshot pass below, so this tick's real learning is visible
        // to `strongest_signal_outcome_strength`/`naming_window` on the
        // exact tick it happened.
        simulation_core::apply_tick_communication(
            &mut self.individuals,
            &repertoire,
            &propagation_config,
            tick,
        );
        // Fourth: real, passive imitation-observation — SPEC-discovery-
        // and-chronicle.md's Open Question on "simulated informal
        // leadership": `social::imitate` existed and was real/tested,
        // and `simulation_core::apply_tick_imitation` is the identical
        // kind of gap the two passes above already closed, now closed
        // for observational learning. Must run after every individual's
        // own tick (needs final positions/`last_action`/`last_reward`),
        // same as the two passes above. The sitting formal leader (if
        // any) is passed in so their demonstrations carry real extra
        // imitation weight (`social::LEADER_IMITATION_BONUS` — see
        // `apply_tick_imitation`'s own doc comment). Every real
        // imitation event this call reports is fed into *two*
        // deliberately separate tallies: `leadership_window`, a real
        // `chronicle::ImitationFact` (the only data that window is ever
        // allowed to see — "Read-only, measurement-only") and
        // `self.election`, the real gameplay-affecting tally (see
        // `social::election`'s module doc for why these must never be
        // merged).
        let imitated_this_tick =
            simulation_core::apply_tick_imitation(&mut self.individuals, tick, self.election.leader());
        for demonstrator in imitated_this_tick {
            self.leadership_window
                .record(chronicle::ImitationFact { demonstrator });
            self.election.record_imitation(demonstrator);
        }
        let leader_is_alive = |id: identifiers::IndividualId| {
            self.individuals
                .iter()
                .any(|individual| individual.id == id && individual.biology.is_alive())
        };
        let previous_leader = self.election.leader();
        match self.election.advance(tick, leader_is_alive) {
            social::ElectionOutcome::NoChange => {}
            social::ElectionOutcome::FirstElection(new_leader) => {
                self.event_log.record(chronicle::Event::LeadershipChanged {
                    previous: previous_leader,
                    new: Some(new_leader),
                    reason: chronicle::LeadershipChangeReason::FirstElection,
                    tick,
                });
            }
            social::ElectionOutcome::Succession { deceased, incoming } => {
                self.event_log.record(chronicle::Event::LeadershipChanged {
                    previous: Some(deceased),
                    new: incoming,
                    reason: chronicle::LeadershipChangeReason::Succession,
                    tick,
                });
            }
            social::ElectionOutcome::Rebellion { deposed, incoming } => {
                self.event_log.record(chronicle::Event::LeadershipChanged {
                    previous: Some(deposed),
                    new: Some(incoming),
                    reason: chronicle::LeadershipChangeReason::Rebellion,
                    tick,
                });
            }
            social::ElectionOutcome::TermCompleted { outgoing, incoming } => {
                self.event_log.record(chronicle::Event::LeadershipChanged {
                    previous: Some(outgoing),
                    new: Some(incoming),
                    reason: chronicle::LeadershipChangeReason::TermCompleted,
                    tick,
                });
            }
        }
        // Fourth-and-a-half: real predator movement + attack resolution
        // — SPEC-nature-predators-and-nightfall.md Task N2.1, the same
        // kind of population-wide pass `apply_tick_social_interactions`/
        // `apply_tick_communication`/`apply_tick_imitation` above
        // already are: a real `ecology::PredatorGrid` needs every
        // living individual's real, final `tick` position across the
        // whole region, which no single individual's own
        // `advance_individual_one_tick` call can see on its own. Must
        // run after every individual's own tick (needs final
        // positions) and before the snapshot pass below, so a fatal
        // predator attack is visible to `detect_events` on the exact
        // tick it happened, and `recently_attacked_by_predator`
        // reflects this tick's real attack, not a stale one — the same
        // ordering requirement `recently_injured`'s own doc comment
        // documents for `apply_tick_social_interactions`.
        let attacked_by_predator_this_tick: HashSet<identifiers::IndividualId> =
            simulation_core::apply_tick_predators(&mut self.individuals, &mut self.regions, tick)
                .into_iter()
                .collect();
        // Fifth: real, caller-assembled chronicle::IndividualSnapshots for
        // this tick — SPEC-discovery-and-chronicle.md's gap-closing task:
        // `chronicle::detect_events` existed with real detection logic
        // and real unit tests (Task D2.2), but nothing in this live tick
        // loop ever called it with real data. Each snapshot's facts come
        // straight from this tick's real `simulation_core::TickOutcome`/
        // `BiologicalState`/`SimIndividual::interaction_history` — no
        // field here is a fabricated/guessed value.
        // `strongest_signal_outcome_strength` is now real too (fed by
        // `strongest_signal_outcome_strength` below, scanning this
        // individual's real `associative_memory()` against the real
        // repertoire `apply_tick_communication` just fed) — this binary
        // now has a real `communication` call site. `recently_injured`
        // is real: `social::inflict_injury` is wired via
        // `apply_tick_social_interactions` above, so a `Strike` that
        // actually landed this tick leaves a real
        // `social::InteractionKind::Injury` record in the victim's
        // `interaction_history` at this exact `tick`.
        let mut snapshots = Vec::with_capacity(self.individuals.len());
        for (individual, (was_alive_before_this_tick, outcome)) in
            self.individuals.iter().zip(tick_bookkeeping)
        {
            if !was_alive_before_this_tick {
                continue;
            }
            if outcome.harvested {
                let visit = chronicle::HarvestVisit {
                    individual: individual.id,
                    patch: chronicle::PatchId::new(individual.position.x, individual.position.y),
                    drove_to_exactly_zero: outcome.drove_to_exactly_zero,
                };
                if let Some(event) = self.harvest_tracker.record_visit(visit, tick) {
                    self.event_log.record(event);
                }
                // Feeds `era_window` a real fact for this tick's real
                // `Ingest`: `used_tool` is the same already-evaluated
                // `tool_assisted_hunt_succeeded` fact (true only for a
                // live hunted kind actually consumed while holding a
                // qualifying tool — see `IngestOutcome`'s doc comment;
                // `false` for a scavenged `Carrion` or gathered kind,
                // even if a tool happened to be held). `energy_amount`
                // is a fixed `1.0` per real harvest event, not the
                // literal restored-energy magnitude: `TickOutcome`
                // deliberately does not expose the raw `consumed`
                // amount/`ResourceKind` pair it derives from (see its
                // own doc comment — "no consumer of this struct needs
                // the exact amount"), and extending it to do so is
                // beyond this task's "keep it deliberately small" scope.
                // This still correctly computes the fraction of real
                // harvest events that were tool-assisted — the window
                // ends up event-weighted rather than energy-weighted, a
                // named, documented simplification, not a fabricated
                // value.
                self.era_window.record(chronicle::ResourceUsageFact {
                    energy_amount: 1.0,
                    used_tool: outcome.tool_assisted_hunt_succeeded,
                });
            }
            let recently_injured = individual.interaction_history().records().iter().any(|r| {
                r.tick == tick && matches!(r.kind, social::InteractionKind::Injury { .. })
            });
            // Real, direct fact from this exact tick's
            // `simulation_core::apply_tick_predators` call above — see
            // `chronicle::IndividualSnapshot::recently_attacked_by_predator`'s
            // own doc comment for why this can't be derived from
            // `interaction_history` the way `recently_injured` is (a
            // predator is not an `IndividualId`-bearing participant).
            let recently_attacked_by_predator =
                attacked_by_predator_this_tick.contains(&individual.id);
            let strongest_signal_outcome_strength =
                strongest_signal_outcome_strength(individual.associative_memory(), &repertoire);
            // Feeds `naming_window` real `chronicle::SignalAssociationFact`s
            // for this tick — see `feed_naming_window`'s own doc comment
            // for why this is level-triggered (fed every tick a real
            // association stays above threshold), matching
            // `chronicle::detect_events`'s own `Event::
            // SignalOutcomeAssociationLearned` detection against the
            // identical threshold.
            feed_naming_window(
                &mut self.naming_window,
                individual.id,
                individual.associative_memory(),
                &repertoire,
            );
            snapshots.push(chronicle::IndividualSnapshot {
                individual: individual.id,
                biology: individual.biology,
                lifespan_ticks: individual.traits.lifespan_ticks,
                tool_assisted_hunt_succeeded: outcome.tool_assisted_hunt_succeeded,
                scavenged_carrion: outcome.scavenged_carrion,
                crafted_object: outcome.crafted_object,
                strongest_signal_outcome_strength,
                recently_injured,
                recently_attacked_by_predator,
            });
        }
        // Without this, every founder is a fixed, non-renewable
        // resource: this node has no other source of individuals, so a
        // population with zero reproduction is guaranteed to reach zero
        // eventually no matter how good foraging behavior is — deaths
        // only ever subtract, nothing ever adds.
        self.handle_conception(tick);
        self.handle_births(tick);
        // Every birth appends a new individual; without this, nothing
        // ever removes a corresponding death, and keeping a dead
        // individual's full state (brain, spatial memory) forever is
        // unbounded memory growth on a node that runs forever.
        // `carrying_capacity` only bounds the *living* count — it does
        // nothing about individuals who have already died.
        //
        // Must run before `detect_events` below:
        // `prune_dead_individuals` is what actually records a newly-dead
        // individual's tick of death into `self.death_ticks`, which
        // `detect_events` needs to tell "died exactly this tick" from
        // "died earlier, still a tracked corpse."
        self.prune_dead_individuals(tick);
        let events = chronicle::detect_events(&snapshots, &self.death_ticks, tick);
        self.record_events(events);
        self.last_completed_tick = Some(tick);
    }

    /// Records real chronicle events into `self.event_log`, applying the
    /// "first occurrence only" policy Success Criterion 3 frames as a
    /// population-level milestone for four specific event kinds (see
    /// `MilestoneFlags`'s doc comment) — every other kind (a death, a
    /// sustained-harvest pattern) is recorded every time it's detected,
    /// since those are real per-occurrence facts, not "has this ever
    /// happened to this population before" milestones.
    fn record_events(&mut self, events: Vec<chronicle::Event>) {
        for event in events {
            let already_recorded_once = match event {
                chronicle::Event::ToolAssistedHuntSucceeded { .. } => std::mem::replace(
                    &mut self.milestones_recorded.tool_assisted_hunt_succeeded,
                    true,
                ),
                chronicle::Event::ScavengedCarrion { .. } => {
                    std::mem::replace(&mut self.milestones_recorded.scavenged_carrion, true)
                }
                chronicle::Event::CraftedObject { .. } => {
                    std::mem::replace(&mut self.milestones_recorded.crafted_object, true)
                }
                chronicle::Event::SignalOutcomeAssociationLearned { .. } => std::mem::replace(
                    &mut self
                        .milestones_recorded
                        .signal_outcome_association_learned,
                    true,
                ),
                chronicle::Event::IndividualDied { .. }
                | chronicle::Event::SustainableHarvestObserved { .. }
                | chronicle::Event::EraTransitioned { .. }
                | chronicle::Event::PopulationNamed { .. }
                // `chronicle::detect_events` (this function's only real
                // caller) never actually produces this variant — real
                // `LeadershipChanged` events are recorded directly from
                // `social::ElectionState::advance`'s outcome, in
                // `advance_one_tick`'s imitation-pass block. This arm
                // exists only because `Event` is one shared enum; kept
                // in the "recorded every time" group since, were
                // `detect_events` ever extended to produce one, it would
                // be a real per-occurrence fact, not a one-time
                // milestone.
                | chronicle::Event::LeadershipChanged { .. } => false,
            };
            if !already_recorded_once {
                self.event_log.record(event);
            }
        }
    }

    /// How long a dead individual's full state is kept in memory after
    /// death, in ticks — 3 days at this project's "1 tick ≈ 10 minutes"
    /// reference (`crates/biology/src/metabolism.rs`'s doc comment).
    /// A deliberately simple placeholder: the eventual design is a
    /// corpse other individuals can perceive and learn from (fear from
    /// a predator kill, no effect from old age/general starvation, a
    /// learning signal from starvation specifically caused by no nearby
    /// food). Updated status, since `SPEC-nature-predators-and-
    /// nightfall.md` landed: a real predator mechanism now exists
    /// (`ecology::PredatorGrid`, `simulation_core::apply_tick_predators`)
    /// and cause-of-death tracking now exists and distinguishes
    /// predation specifically (`chronicle::DeathCause::Predation`,
    /// tagged from a real per-tick attack fact, not inferred). What's
    /// still missing is the other individuals' half: a corpse-sensing
    /// channel letting a *living* individual perceive a nearby corpse
    /// at all, let alone its cause — without that, "fear from a
    /// predator kill" has the data to be real but no sensory path to
    /// reach another individual's brain. This constant is still scoped
    /// to only bounding memory, not that differentiation.
    const CORPSE_RETENTION_TICKS: u64 = 432;

    /// Removes dead individuals once both: (a) no in-flight pregnancy
    /// still needs their traits as a father (`give_birth` reads the
    /// father's traits regardless of whether he's still alive — that's
    /// intentional, see `handle_births`), and (b)
    /// `CORPSE_RETENTION_TICKS` have passed since they died.
    fn prune_dead_individuals(&mut self, tick: u64) {
        let referenced_fathers: std::collections::HashSet<_> =
            self.pregnancies.values().map(|p| p.father).collect();

        // Record the tick a newly-dead individual was first noticed
        // dead — `or_insert` so an already-recorded death doesn't get
        // its countdown restarted every subsequent tick.
        for individual in &self.individuals {
            if !individual.biology.is_alive() {
                self.death_ticks.entry(individual.id).or_insert(tick);
            }
        }

        let death_ticks = &self.death_ticks;
        let keep_ids: std::collections::HashSet<_> = self
            .individuals
            .iter()
            .filter(|i| {
                i.biology.is_alive()
                    || referenced_fathers.contains(&i.id)
                    || death_ticks
                        .get(&i.id)
                        .is_some_and(|died_at| tick.saturating_sub(*died_at) < Self::CORPSE_RETENTION_TICKS)
            })
            .map(|i| i.id)
            .collect();

        self.individuals.retain(|i| keep_ids.contains(&i.id));
        self.death_ticks.retain(|id, _| keep_ids.contains(id));
    }

    /// Pairs an eligible female with an eligible male in this region and
    /// starts a pregnancy — same shape as `applications/experiment-runner`'s
    /// B5.3 reproduction wiring, single-region (this node only ever has
    /// its own region's individuals on hand). Capped at
    /// `carrying_capacity`: unbounded reproduction is a real memory-
    /// exhaustion bug on a node that runs forever, not a biologically
    /// meaningful outcome (see `culture_experiment.rs`'s own comment on
    /// the ~9GB RSS incident this exact pattern caused there).
    fn handle_conception(&mut self, tick: u64) {
        if self.living_count() >= self.carrying_capacity as usize {
            return;
        }
        let fertility_config = reproduction::FertilityConfig::default();
        let eligible_females: Vec<usize> = self
            .individuals
            .iter()
            .enumerate()
            .filter(|(_, i)| {
                i.biology.sex() == biology::Sex::Female
                    && i.biology.is_alive()
                    && !i.biology.is_pregnant()
            })
            .map(|(idx, _)| idx)
            .collect();
        for female_idx in eligible_females {
            let father_idx = self.individuals.iter().enumerate().position(|(idx, i)| {
                idx != female_idx
                    && i.biology.sex() == biology::Sex::Male
                    && i.biology.is_alive()
                    && reproduction::can_conceive(
                        self.individuals[female_idx].biology.is_alive(),
                        self.individuals[female_idx].biology.is_pregnant(),
                        self.individuals[female_idx].traits.fertility,
                        i.biology.is_alive(),
                        i.traits.fertility,
                        &fertility_config,
                    )
                    .is_ok()
            });
            let Some(father_idx) = father_idx else {
                continue;
            };
            let mother_id = self.individuals[female_idx].id;
            let father_id = self.individuals[father_idx].id;
            let _ = self.individuals[female_idx].biology.set_pregnant(true);
            self.pregnancies.insert(
                mother_id,
                reproduction::Pregnancy {
                    mother: mother_id,
                    father: father_id,
                    conceived_tick: tick,
                },
            );
        }
    }

    /// Delivers every pregnancy whose gestation has completed. A
    /// newborn is a brand-new individual with inherited (recombined,
    /// mutated) traits and recorded genealogy, but a fresh brain and
    /// fresh spatial memory — never inherited, see `reproduction`'s own
    /// module doc for why.
    fn handle_births(&mut self, tick: u64) {
        let fertility_config = reproduction::FertilityConfig::default();
        let mutation_config = genome::MutationConfig::default();
        let lifespan_range = biology::LifespanRange::default();
        let region_id = *self
            .regions
            .keys()
            .next()
            .expect("a region-node always has exactly its own region");

        // A mother who died mid-gestation does not give birth, and her
        // pregnancy can never complete — remove it here rather than
        // leaving it in `self.pregnancies` forever (an unbounded leak
        // on a node that runs forever, since nothing else ever clears
        // a dead mother's pregnancy).
        let dead_mothers: Vec<identifiers::IndividualId> = self
            .pregnancies
            .keys()
            .filter(|mother_id| {
                !self
                    .individuals
                    .iter()
                    .any(|i| i.id == **mother_id && i.biology.is_alive())
            })
            .copied()
            .collect();
        for mother_id in dead_mothers {
            self.pregnancies.remove(&mother_id);
        }

        let ready_mothers: Vec<identifiers::IndividualId> = self
            .pregnancies
            .iter()
            .filter(|(_, pregnancy)| pregnancy.is_ready_to_give_birth(tick, &fertility_config))
            .map(|(mother_id, _)| *mother_id)
            .collect();

        for mother_id in ready_mothers {
            // The cap is also checked at conception time, but several
            // pregnancies can mature in the same tick while the living
            // count didn't move in between (pregnancy isn't population
            // growth) — without re-checking here, all of them would be
            // born unconditionally, overshooting carrying_capacity in
            // one shot. A mother whose birth is deferred this way
            // simply tries again next tick; her pregnancy isn't lost.
            if self.living_count() >= self.carrying_capacity as usize {
                continue;
            }
            let pregnancy = self
                .pregnancies
                .remove(&mother_id)
                .expect("mother_id came from iterating self.pregnancies above");
            let Some(mother_idx) = self.individuals.iter().position(|i| i.id == mother_id) else {
                continue;
            };
            let Some(father) = self.individuals.iter().find(|i| i.id == pregnancy.father) else {
                continue;
            };
            let mother_generation = self.genealogies.get(&mother_id).map_or(0, |g| g.generation);
            let father_generation = self
                .genealogies
                .get(&pregnancy.father)
                .map_or(0, |g| g.generation);

            let child_id = identifiers::IndividualId::new(self.next_newborn_id);
            self.next_newborn_id += 1;
            let mut birth_seed_state = self.world_seed ^ child_id.value();
            let birth_seed = splitmix64(&mut birth_seed_state);

            let newborn = reproduction::give_birth(
                &pregnancy,
                tick,
                &self.individuals[mother_idx].traits,
                &father.traits,
                child_id,
                region_id,
                mother_generation.max(father_generation) + 1,
                &mutation_config,
                &lifespan_range,
                birth_seed,
                &fertility_config,
            )
            .expect("gestation readiness was just checked by the ready_mothers filter above");

            let _ = self.individuals[mother_idx].biology.set_pregnant(false);
            self.genealogies.insert(child_id, newborn.genealogy);

            let start = simulation_core::first_passable_tile(
                &self
                    .regions
                    .get(&region_id)
                    .expect("this node's own region always exists")
                    .map,
            );
            self.individuals.push(simulation_core::SimIndividual::new(
                child_id,
                region_id,
                start,
                newborn.traits,
                newborn.biology,
                Box::new(brain_tabular::TabularBrain::with_defaults(
                    self.world_seed ^ child_id.value().wrapping_mul(0x9E37_79B9_7F4A_7C15),
                )),
                None,
                memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
                None,
                social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
                memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
            ));
        }
    }

    fn living_count(&self) -> usize {
        self.individuals
            .iter()
            .filter(|i| i.biology.is_alive())
            .count()
    }

    /// Computes the derived chronicle snapshot a checkpoint actually
    /// carries (`persistence::RegionChronicleSnapshot`) —
    /// SPEC-discovery-and-chronicle.md's checkpoint gap-closing task.
    /// Deliberately just the CURRENT computed values, never
    /// `self.era_window`/`self.naming_window` themselves (see that
    /// struct's own doc comment: "do NOT persist full rolling-window
    /// history").
    ///
    /// `current_dynamics`'s `InteractionCounts` half is now real, not
    /// the permanent zero default it used to be: `advance_one_tick`'s
    /// `apply_tick_social_interactions` call feeds every real `Strike`/
    /// `PhysicalInteraction` consequence into each participant's own
    /// `SimIndividual::interaction_history`, and this just counts
    /// `social::InteractionKind::ResourceTransfer`/`Injury` occurrences
    /// across every *currently-living* individual's own history — the
    /// exact "caller assembles `InteractionCounts` from whatever real
    /// `social`/`biology` state it already holds" shape
    /// `chronicle::character`'s own module doc describes. `resource_
    /// inequality` is unaffected, still computed from every currently-
    /// living individual's actual `BiologicalState::carried_resources()`.
    ///
    /// **Honest double-counting, not a bug:** `InteractionHistory`
    /// records each real interaction from *both* participants' own
    /// perspective (see `apply_tick_social_interactions`'s own doc
    /// comment — "both participants' interaction_history"), so summing
    /// across every living individual's full history counts each real
    /// pairwise interaction twice (once per side). This is a simple,
    /// named approximation kept exactly because it was permanently zero
    /// before this task, not because it's the only possible rule — a
    /// future task could de-duplicate by pairing `other`/`tick` entries
    /// if a precisely-once count is ever needed. Also note this sums
    /// each living individual's *entire* bounded history
    /// (`InteractionHistoryConfig::default().capacity == 64` most-recent
    /// records), not just this tick's — a real rolling-window count, per
    /// the task's own "this tick's (or a rolling window's)" framing, not
    /// a single-tick-only measurement.
    fn chronicle_snapshot(&self, region: identifiers::RegionId) -> persistence::RegionChronicleSnapshot {
        let carried_resources: Vec<f32> = self
            .individuals
            .iter()
            .filter(|individual| individual.biology.is_alive())
            .map(|individual| individual.biology.carried_resources())
            .collect();
        let mut interaction_counts = chronicle::InteractionCounts::default();
        for individual in self.individuals.iter().filter(|i| i.biology.is_alive()) {
            for record in individual.interaction_history().records() {
                match record.kind {
                    social::InteractionKind::ResourceTransfer { .. } => {
                        interaction_counts.resource_transfers += 1;
                    }
                    social::InteractionKind::Injury { .. } => {
                        interaction_counts.injuries += 1;
                    }
                }
            }
        }
        let current_dynamics =
            chronicle::measure_social_dynamics(interaction_counts, &carried_resources);
        persistence::RegionChronicleSnapshot {
            current_era: self.era_window.classify(),
            current_dynamics,
            population_label: chronicle::population_label(&self.naming_window, region),
            event_log: self.event_log.clone(),
        }
    }

    /// Restores a population from a previously-written
    /// `--population-checkpoint-out` file if one exists and decodes
    /// cleanly, otherwise falls back to a fresh `bootstrap`. This is
    /// the read side of the checkpoint feature — until this existed,
    /// the flag only ever wrote a file nothing read back, so every
    /// restart silently re-bootstrapped a brand-new population and
    /// discarded the old one's identity/learned state entirely.
    /// Test-only, same reason as [`bootstrap`](Self::bootstrap).
    #[cfg(test)]
    fn restore_or_bootstrap(world_seed: u64, node_id: u64, checkpoint_path: Option<&str>) -> Self {
        Self::restore_or_bootstrap_with_config(
            world_seed,
            node_id,
            checkpoint_path,
            PopulationConfig::default(),
        )
    }

    /// Like [`restore_or_bootstrap`](Self::restore_or_bootstrap), but
    /// with an explicit [`PopulationConfig`] — applies even to a
    /// restored population, not just a fresh bootstrap, since the
    /// Q-table capacity is a runtime behavior control, not part of
    /// what a checkpoint persists.
    fn restore_or_bootstrap_with_config(
        world_seed: u64,
        node_id: u64,
        checkpoint_path: Option<&str>,
        config: PopulationConfig,
    ) -> Self {
        if let Some(path) = checkpoint_path {
            if let Ok(bytes) = std::fs::read(path) {
                if let Some(restored) =
                    Self::try_restore_from_bytes(&bytes, world_seed, node_id, config)
                {
                    println!(
                        "region-node {node_id}: restored {} individuals from population checkpoint at tick {}",
                        restored.individuals.len(),
                        restored.last_completed_tick.unwrap_or(0)
                    );
                    return restored;
                }
                println!(
                    "region-node {node_id}: population checkpoint at {path} exists but did not decode cleanly, starting fresh"
                );
            }
        }
        Self::bootstrap_with_config(world_seed, node_id, config)
    }

    fn try_restore_from_bytes(
        bytes: &[u8],
        world_seed: u64,
        node_id: u64,
        config: PopulationConfig,
    ) -> Option<Self> {
        config.validate();
        let checkpoint = persistence::Checkpoint::from_bytes(bytes).ok()?;
        let payload = checkpoint.decode_population().ok()?;
        let region_id = identifiers::RegionId::new(node_id);
        let runtime = simulation_core::RegionRuntime::generate(world_seed, region_id);
        let tabular_config = config.tabular_config();
        let mut individuals: Vec<_> = payload
            .population
            .iter()
            .filter_map(|record| record_to_individual(record, tabular_config.clone()))
            .collect();
        // `self.pregnancies` always starts empty on restore (in-flight
        // pregnancy details aren't persisted — a known, accepted
        // limitation), but `biology.pregnant` is a persisted bool that
        // survives the checkpoint round-trip untouched. Without this,
        // a mother who was pregnant at checkpoint time comes back
        // permanently marked pregnant with no corresponding entry in
        // `pregnancies` to ever complete or clear it — she'd be
        // silently excluded from `handle_conception`'s eligibility
        // filter for the rest of her simulated life. Resetting the
        // flag here keeps her reproductively available; she just has
        // to conceive again.
        for individual in &mut individuals {
            let _ = individual.biology.set_pregnant(false);
        }
        if individuals.is_empty() && !payload.population.is_empty() {
            // Every record failed to decode (e.g. an unsupported brain
            // architecture) — treat this as a decode failure rather
            // than silently restoring an empty region.
            return None;
        }
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);
        let newborn_base = region_id.value() * 1_000_000 + NEWBORN_ID_BASE_OFFSET as u64;
        // A restored checkpoint may already contain newborns from
        // before the restart — start past whichever is higher so a
        // freshly-assigned ID can never collide with one already in use.
        let next_newborn_id = individuals
            .iter()
            .map(|i| i.id.value())
            .max()
            .map_or(newborn_base, |highest| highest.max(newborn_base) + 1);
        Some(Self {
            regions,
            individuals,
            last_completed_tick: Some(checkpoint.captured_tick),
            pregnancies: HashMap::new(),
            genealogies: HashMap::new(),
            next_newborn_id,
            carrying_capacity: config.carrying_capacity(),
            world_seed,
            death_ticks: HashMap::new(),
            event_log: chronicle::EventLog::new(chronicle::EventLogConfig::default()),
            harvest_tracker: chronicle::SustainableHarvestTracker::new(),
            era_window: chronicle::ResourceUsageWindow::with_default_capacity(),
            naming_window: chronicle::SelfNamingWindow::with_default_capacity(),
            milestones_recorded: MilestoneFlags::default(),
            leadership_window: chronicle::LeadershipWindow::with_default_capacity(),
            election: social::ElectionState::new(),
        })
    }
}

/// Same splitmix64 mixing function `applications/experiment-runner` and
/// `crates/ecology` each already define privately — deterministic RNG
/// from a single `u64` state, not shared as a public crate since every
/// user so far has needed only this.
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The strongest current `memory::AssociativeMemory::strength_for`
/// value among `memory`'s learned associations for any signal in
/// `repertoire` — SPEC-communication-social.md's gap-closing task's
/// real feed for `chronicle::IndividualSnapshot::
/// strongest_signal_outcome_strength` (previously permanently `None`).
/// `memory::AssociativeMemory` has no enumeration API of its own
/// (`strength_for` only ever answers "what is the strength for THIS
/// specific signature"), so this scans every one of the repertoire's
/// own known signatures instead — cheap and exhaustive, since
/// `SignalRepertoire::len()` is small and fixed
/// (`communication::DEFAULT_REPERTOIRE_SIZE == 8`), and a real
/// `communication::VocalSignal` can only ever carry one of those exact
/// signatures (see `VocalSignal::vocalise`'s own signature). `None` if
/// this individual has never learned any real association at all —
/// genuinely unmeasurable, not a fabricated zero, same convention this
/// project uses for every other undefined ratio/measurement.
fn strongest_signal_outcome_strength(
    memory: &memory::AssociativeMemory,
    repertoire: &communication::SignalRepertoire,
) -> Option<f32> {
    (0..repertoire.len() as u8)
        .filter_map(|id| repertoire.signature_for(communication::SignalId(id)))
        .filter_map(|signature| memory.strength_for(&signature))
        .fold(None, |max, strength| {
            Some(max.map_or(strength, |current: f32| current.max(strength)))
        })
}

/// Records a real `chronicle::SignalAssociationFact` into `naming_window`
/// for every signal in `repertoire` whose current real
/// `memory::AssociativeMemory::strength_for` is at/above
/// `chronicle::SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD` — SPEC-communication-
/// social.md's gap-closing task's real feed for
/// `chronicle::SelfNamingWindow` (previously never fed at all).
///
/// Deliberately **level-triggered**, not edge-triggered: a real
/// association that stays above threshold is recorded again every tick,
/// not just the first tick it crosses — matching
/// `chronicle::detect_events`'s own `Event::SignalOutcomeAssociationLearned`
/// detection, which checks the identical threshold the same way, every
/// tick, with no "already recorded once" memory of its own (that policy
/// lives one layer up, in `RegionPopulation::record_events`'s
/// `MilestoneFlags`, which only governs `self.event_log` — not this
/// window). Because `SelfNamingWindow::distinct_association_count` is
/// `HashSet`-backed (see that method's own doc comment), re-recording an
/// already-counted `(individual, signal_id)` pair adds no new distinct
/// association — it only keeps the window's rolling FIFO contents "warm"
/// with real, current facts instead of letting them age out and evict
/// to empty the moment nothing *new* gets learned, which would make an
/// already-self-named population spuriously fall back to its default
/// label.
fn feed_naming_window(
    naming_window: &mut chronicle::SelfNamingWindow,
    individual: identifiers::IndividualId,
    memory: &memory::AssociativeMemory,
    repertoire: &communication::SignalRepertoire,
) {
    for id in 0..repertoire.len() as u8 {
        let Some(signature) = repertoire.signature_for(communication::SignalId(id)) else {
            continue;
        };
        let Some(strength) = memory.strength_for(&signature) else {
            continue;
        };
        if strength >= chronicle::SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD {
            naming_window.record(chronicle::SignalAssociationFact {
                individual,
                signal_id: id,
            });
        }
    }
}

/// Converts one in-process individual into its durable checkpoint
/// shape. `genealogy` is always `None` here even for a born (not
/// founder) individual — `RegionPopulation`'s own `genealogies` map
/// (in-memory only, not plumbed through this free function) is the
/// real record used for computing a newborn's own children's
/// generation. This is a genuine, known data-quality gap, not merely
/// cosmetic: since `genealogies` resets to empty on every restart, a
/// restored descendant's true generation is lost, and
/// `handle_births` then computes every *subsequent* child's
/// `generation` from a wrong (too-low) parent generation going
/// forward — it corrupts real stored data for the rest of that
/// lineage's post-restart life, not just how one individual displays
/// once in the replay UI.
fn individual_to_record(
    region: identifiers::RegionId,
    ind: &simulation_core::SimIndividual,
) -> persistence::IndividualRecord {
    let origin = geography::region_origin(region);
    persistence::IndividualRecord {
        id: ind.id,
        region,
        position: geography::GlobalPosition {
            x: origin.x + i64::from(ind.position.x),
            y: origin.y + i64::from(ind.position.y),
        },
        traits: ind.traits,
        biology: ind.biology,
        genealogy: None,
        brain: ind.brain.snapshot(),
        // Real, learned state (SPEC-communication-social.md's gap-
        // closing task): `ind.associative_memory()` now carries
        // whatever real signal/outcome associations this individual
        // actually learned via `simulation_core::apply_tick_communication`
        // — unlike `interaction_history`, which this binary deliberately
        // never round-trips (see that field's own doc comment), learned
        // associative memory is kept: it's the individual's own
        // genuinely-earned long-term state, not a rolling log of past
        // events, so losing it on every restart would silently erase
        // real learning for no structural reason `persistence::
        // IndividualRecord` doesn't already solve for (this field has
        // existed in the checkpoint format since before this task; it
        // was simply never fed anything but a fresh, empty placeholder
        // until now).
        associative_memory: ind.associative_memory().clone(),
        spatial_memory: ind.spatial_memory.clone(),
        held_object: ind.held_object(),
    }
}

/// The reverse of [`individual_to_record`] — reconstructs an
/// in-process `SimIndividual` from its durable checkpoint shape.
/// Returns `None` for anything this pass's restore path doesn't
/// support (e.g. a brain architecture other than `Tabular`, which is
/// the only one `RegionPopulation::bootstrap` ever actually produces)
/// rather than guessing or panicking.
fn record_to_individual(
    record: &persistence::IndividualRecord,
    tabular_config: brain_tabular::TabularConfig,
) -> Option<simulation_core::SimIndividual> {
    let origin = geography::region_origin(record.region);
    let local_x = u32::try_from(record.position.x - origin.x).ok()?;
    let local_y = u32::try_from(record.position.y - origin.y).ok()?;
    let brain =
        brain_tabular::TabularBrain::from_snapshot(&record.brain, record.id.value(), tabular_config)
            .ok()?;
    Some(simulation_core::SimIndividual::new(
        record.id,
        record.region,
        motor::LocalPosition {
            x: local_x,
            y: local_y,
        },
        record.traits,
        record.biology,
        Box::new(brain),
        None,
        record.spatial_memory.clone(),
        record.held_object,
        // Not part of `persistence::IndividualRecord` — see
        // `SimIndividual::interaction_history`'s own field doc for why
        // a restored individual always starts with a fresh, empty
        // history rather than a round-tripped one.
        social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
        // Unlike `interaction_history`, this IS round-tripped — see
        // `individual_to_record`'s matching doc comment for why learned
        // associative memory is persisted rather than reset.
        record.associative_memory.clone(),
    ))
}

/// Reads, increments, and durably persists a per-node incarnation
/// counter under `storage_dir`. A *fresh* `IncarnationId` is required
/// on every process start — reusing the same one across a restart (the
/// bug this fixes: the hardcoded `IncarnationId::new(1)` every process
/// used to pass to `ReliableChannel`) means peers' dedup/sequence
/// tracking for the old process instance can silently collide with the
/// new one's traffic, since both present identical (source,
/// incarnation) identity despite being unrelated processes. See
/// `identifiers::IncarnationId::next`'s own doc comment — this is
/// exactly the hardware-replacement fencing scenario it was built for,
/// just triggered by an ordinary container restart instead.
fn next_durable_incarnation(storage: &mut dyn platform_api::Storage) -> IncarnationId {
    const PATH: &str = "incarnation";
    let current = match storage.read(PATH) {
        Ok(bytes) => String::from_utf8_lossy(&bytes)
            .trim()
            .parse::<u64>()
            .map(IncarnationId::new)
            .unwrap_or(IncarnationId::new(0)),
        Err(_) => IncarnationId::new(0),
    };
    let next = current.next();
    let _ = storage.write_atomic(PATH, next.value().to_string().as_bytes());
    next
}

/// Builds the on-shutdown population-dump checkpoint bytes for
/// `--population-checkpoint-out` (see `Args`). Pure/unit-testable:
/// actually writing the bytes to disk happens in `main`.
///
/// `chronicle_snapshot` is the real derived chronicle state a caller
/// computed at this exact checkpoint-write instant — see
/// `RegionPopulation::chronicle_snapshot`, this binary's only producer
/// of one.
fn population_checkpoint_bytes(
    world_id: u64,
    region_id: identifiers::RegionId,
    captured_tick: u64,
    individuals: &[simulation_core::SimIndividual],
    chronicle_snapshot: persistence::RegionChronicleSnapshot,
) -> Vec<u8> {
    let records: Vec<_> = individuals
        .iter()
        .map(|ind| individual_to_record(region_id, ind))
        .collect();
    persistence::Checkpoint::new_with_population_and_chronicle(
        identifiers::CheckpointId::new(captured_tick),
        identifiers::WorldId::new(world_id),
        captured_tick,
        Vec::new(),
        records,
        chronicle_snapshot,
    )
    .to_bytes()
}

/// Path layout `observatory-api`'s replay endpoints expect: must match
/// `applications/observatory-api/src/replay.rs::checkpoint_path` exactly
/// or the API's reads silently 404.
fn replay_snapshot_path(
    dir: &str,
    world_id: u64,
    region_id: u64,
    tick: u64,
) -> std::path::PathBuf {
    std::path::Path::new(dir)
        .join(format!("world-{world_id}"))
        .join(format!("region-{region_id}"))
        .join(format!("tick-{tick}.bin"))
}

/// Pure/in-memory half of a replay snapshot: no I/O, so it's safe to call
/// directly from the async main loop without blocking a tokio worker
/// thread. Split out from the actual disk write (below) specifically so
/// the main loop can build these bytes inline, then hand only the
/// already-serialized `Vec<u8>` — not the `Box<dyn Brain>`-containing
/// `SimIndividual`s themselves, which aren't `Send`-cheap to clone —
/// off to `spawn_blocking` for the write.
fn replay_snapshot_bytes(
    world_id: u64,
    region_id: u64,
    tick: u64,
    individuals: &[simulation_core::SimIndividual],
    chronicle_snapshot: persistence::RegionChronicleSnapshot,
) -> Vec<u8> {
    population_checkpoint_bytes(
        world_id,
        identifiers::RegionId::new(region_id),
        tick,
        individuals,
        chronicle_snapshot,
    )
}

/// The blocking half: writes already-serialized snapshot bytes to disk
/// and prunes older ones for the same region, keeping only the most
/// recent `keep`. Call via `tokio::task::spawn_blocking` from async
/// code — this does real filesystem I/O (`create_dir_all`/`write`/
/// `read_dir`/`remove_file`), none of which is safe to run directly on
/// a tokio worker thread without stalling whatever else that thread was
/// about to poll (UDP reads, Raft RPCs, ...).
fn write_replay_snapshot_bytes(
    dir: &str,
    world_id: u64,
    region_id: u64,
    tick: u64,
    bytes: &[u8],
    keep: usize,
) -> std::io::Result<()> {
    let path = replay_snapshot_path(dir, world_id, region_id, tick);
    let parent = path.parent().expect("snapshot path always has a parent");
    std::fs::create_dir_all(parent)?;
    std::fs::write(&path, bytes)?;
    prune_old_snapshots(parent, keep)
}

/// Runs the disk-write half on the blocking pool and reports the
/// outcome — pulled out of the main loop so that loop body reads as one
/// call instead of an inline spawn+match. `bytes` is taken by value
/// since the blocking closure must be `'static`.
async fn write_replay_snapshot_in_background(
    dir: String,
    world_id: u64,
    node_id: u64,
    tick: u64,
    bytes: Vec<u8>,
    keep: usize,
) {
    let write_result = tokio::task::spawn_blocking(move || {
        write_replay_snapshot_bytes(&dir, world_id, node_id, tick, &bytes, keep)
    })
    .await;
    match write_result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!(
            "region-node {node_id}: failed to write replay snapshot at tick {tick}: {e}"
        ),
        Err(e) => {
            eprintln!("region-node {node_id}: replay snapshot write task panicked: {e}")
        }
    }
}

/// Convenience wrapper combining both halves synchronously — test-only;
/// the real async main loop calls the two halves separately instead (see
/// above), so this has no non-test caller.
#[cfg(test)]
fn write_replay_snapshot(
    dir: &str,
    world_id: u64,
    region_id: u64,
    tick: u64,
    individuals: &[simulation_core::SimIndividual],
    chronicle_snapshot: persistence::RegionChronicleSnapshot,
    keep: usize,
) -> std::io::Result<()> {
    let bytes = replay_snapshot_bytes(world_id, region_id, tick, individuals, chronicle_snapshot);
    write_replay_snapshot_bytes(dir, world_id, region_id, tick, &bytes, keep)
}

/// Deletes all but the `keep` most-recently-written `tick-*.bin` files in
/// `dir` — an unbounded per-tick archive on a long-running cluster would
/// otherwise grow disk usage without bound. Any entry that isn't a
/// well-formed `tick-<u64>.bin` name is ignored rather than erroring —
/// a stray file in this directory must never crash the simulation loop.
///
/// Recency is judged by file modification time, not by the tick number
/// in the filename. The tick counter restarts at 0 on every fresh
/// bootstrap (e.g. after `make reset`), while this directory is
/// deliberately preserved across resets so the Historic view keeps the
/// previous run's data — so a lower tick number does not mean an older
/// file. Sorting by parsed tick number instead would make every write
/// from a freshly-reset cluster get pruned immediately as "oldest",
/// since its tick numbers start back at 0 while a previous run's much
/// higher tick numbers are still sitting in the same directory.
fn prune_old_snapshots(dir: &std::path::Path, keep: usize) -> std::io::Result<()> {
    let mut snapshots: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let tick: u64 = name.strip_prefix("tick-")?.strip_suffix(".bin")?.parse().ok()?;
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, tick, e.path()))
        })
        .collect();
    // Sorted by (mtime, tick number): mtime is the real recency signal
    // (see the doc comment above); tick number is only a deterministic
    // tie-break for the rare case two writes land within the same
    // mtime granularity window. Without it, ties fell back to
    // `read_dir`'s OS-defined enumeration order (not write order),
    // which could disagree with `observatory-api::latest_snapshot_tick`
    // reading the same directory — an adversarial review caught this:
    // the original tests needed an artificial sleep between writes
    // specifically to avoid ever hitting that tie.
    snapshots.sort_by_key(|(modified, tick, _)| (*modified, *tick));
    if snapshots.len() > keep {
        for (_, _, path) in &snapshots[..snapshots.len() - keep] {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let args = parse_args();
    let node_id = NodeId::new(args.node_id);

    verify_local_checkpoint_or_die(args.node_id, &args.checkpoint_path, &args.manifest_path);

    let population_config = PopulationConfig {
        founders_per_region: args.founders_per_region,
        max_q_table_entries: args.max_q_table_entries,
    };
    population_config.log_memory_budget(args.node_id);

    let mut population = RegionPopulation::restore_or_bootstrap_with_config(
        args.world_id,
        args.node_id,
        args.population_checkpoint_out.as_deref(),
        population_config,
    );
    println!(
        "region-node {}: population ready: {} individuals ({} alive)",
        args.node_id,
        population.individuals.len(),
        population.living_count()
    );

    let mut udp = UdpTransport::bind(args.bind).expect("failed to bind UDP socket");
    for (peer_id, addr_spec) in &args.peers {
        udp.register_peer(NodeId::new(*peer_id), resolve_peer_addr(addr_spec));
    }

    // A dedicated, unframed side-channel for `RegionTickReport`s (see
    // its doc comment) — deliberately separate from the Raft RPC
    // `UdpTransport`/`ReliableChannel` stack above, which this node
    // still needs to actually reach consensus.
    let report_socket = UdpSocket::bind(SocketAddr::new(
        args.bind.ip(),
        report_port(args.bind.port()),
    ))
    .expect("failed to bind tick-report UDP socket");
    report_socket
        .set_nonblocking(true)
        .expect("failed to make tick-report socket non-blocking");
    let mut report_peer_addrs = HashMap::new();
    for (peer_id, addr_spec) in &args.peers {
        let base = resolve_peer_addr(addr_spec);
        report_peer_addrs.insert(
            *peer_id,
            SocketAddr::new(base.ip(), report_port(base.port())),
        );
    }
    println!(
        "region-node {} listening on {}",
        args.node_id,
        udp.local_addr()
    );

    let mut incarnation_storage = FilesystemStorage::new(&args.storage_dir);
    let incarnation = next_durable_incarnation(&mut incarnation_storage);
    println!(
        "region-node {}: incarnation {}",
        args.node_id,
        incarnation.value()
    );

    let channel = ReliableChannel::new(
        node_id,
        udp,
        WorldId::new(1),
        incarnation,
        ReliableChannelConfig {
            max_fragment_size: 1024,
            retry_interval_ticks: 50,
            inbound_queue_capacity: 256,
            dedup_cache_capacity: 2048,
            max_retries: 100,
        },
    );
    let shared = NetworkShared::new(channel);
    let factory = GenesisNetworkFactory::new(shared.clone());

    let storage_path = std::path::Path::new(&args.storage_dir).join("consensus.log");
    let storage = GenesisStorage::open_durable(&storage_path)
        .unwrap_or_else(|e| panic!("failed to open durable storage at {storage_path:?}: {e}"));
    let (log_store, state_machine) = Adaptor::new(storage.clone());

    let config = Arc::new(
        Config {
            heartbeat_interval: 250,
            election_timeout_min: 1000,
            election_timeout_max: 2000,
            ..Default::default()
        }
        .validate()
        .expect("config must be valid"),
    );
    let raft = Raft::new(args.node_id, config, factory, log_store, state_machine)
        .await
        .expect("raft construction should not fail");
    shared.attach_local_raft(raft.clone());

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    let pump = tokio::spawn(run_pump(shared, shutdown_rx));

    if args.bootstrap && storage.has_existing_state() {
        // This node has already been part of an initialized cluster in
        // a previous run (it has a saved vote and/or log entries on
        // disk) — openraft correctly refuses to re-initialize a cluster
        // that already has committed entries. Calling `initialize` here
        // unconditionally on every startup used to crash any full-cluster
        // restart that preserved its volumes, since this is exactly the
        // state a restart (not a true first boot) always finds. Skip
        // straight to normal rejoin, same as every non-bootstrap node.
        println!(
            "region-node {}: existing Raft state found, skipping initialize (this is a restart, not a first boot)",
            args.node_id
        );
    } else if args.bootstrap {
        let mut members = BTreeMap::new();
        for &voter in &args.voters {
            members.insert(voter, BasicNode::default());
        }
        raft.initialize(members)
            .await
            .expect("initialize should succeed");

        // `initialize` only commits the membership config; leader
        // election still happens asynchronously. The caught bug here
        // (found by the OS-process smoke test, not the in-process
        // simulated-network tests): calling a client_write before a
        // leader exists fails with "has to forward request to: None,
        // None", since there's no leader yet to forward to.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if raft.metrics().borrow().current_leader == Some(args.node_id) {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                panic!(
                    "bootstrap node {} never became leader after initialize",
                    args.node_id
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        println!(
            "region-node {}: cluster initialized, bootstrapping",
            args.node_id
        );

        world_clock::tick::set_world_identity(&raft, args.world_id)
            .await
            .expect("setting world identity should succeed right after initialize");

        for &learner in &args.learners {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                match raft.add_learner(learner, BasicNode::default(), true).await {
                    Ok(_) => break,
                    Err(_) if tokio::time::Instant::now() < deadline => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    Err(e) => panic!("adding learner {learner} should succeed: {e}"),
                }
            }
        }

        world_clock::tick::start_world(&raft)
            .await
            .expect("starting the world should succeed on a freshly initialized cluster");
        let all_regions: Vec<u64> = args
            .voters
            .iter()
            .chain(args.learners.iter())
            .copied()
            .collect();
        world_clock::tick::configure_required_regions(&raft, all_regions)
            .await
            .expect("configuring required regions should succeed right after StartWorld");
    }

    // Container runtimes (Podman/Docker `stop`) send SIGTERM, not
    // SIGINT — `ctrl_c()` alone never fires in that case, so the
    // process would always hit the orchestrator's SIGKILL timeout
    // instead of shutting down cleanly.
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("failed to install SIGTERM handler");

    let mut last_acked_tick = None;
    let mut last_logged_tick = None;
    let mut received_reports: HashMap<u64, u64> = HashMap::new();
    let mut telemetry_sink =
        build_telemetry_sink(args.node_id, args.mqtt_host.as_deref(), args.mqtt_port).await;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!("region-node {}: shutting down (SIGINT)", args.node_id);
                break;
            }
            _ = sigterm.recv() => {
                println!("region-node {}: shutting down (SIGTERM)", args.node_id);
                break;
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }

        let state = storage.management_state();
        // Computed once per loop pass and reused below (tick-ack
        // submission) — not just a micro-optimisation: every node runs
        // this same loop against identical replicated state, so without
        // a leader check here, all 6 would independently detect the same
        // tick change and each publish its own MQTT telemetry message.
        // That was confirmed happening in production (6 duplicate
        // `world_clock_history` rows per tick in Postgres, with no
        // retention policy to ever clean them up) — only the leader
        // should be the single source of truth for this world's telemetry.
        let is_leader = raft.metrics().borrow().current_leader == Some(args.node_id);
        if last_logged_tick != Some(state.authorized_tick) {
            println!(
                "region-node {}: lifecycle={:?} authorized_tick={}",
                args.node_id, state.lifecycle, state.authorized_tick
            );
            last_logged_tick = Some(state.authorized_tick);
            if is_leader {
                emit_telemetry(
                    &mut *telemetry_sink,
                    state.world_id,
                    state.lifecycle,
                    state.authorized_tick,
                );
            }
        }
        // Drain any `RegionTickReport`s other region-node processes have
        // sent us — harmless to do even while a follower, since a
        // leadership change simply means these become relevant (or stay
        // irrelevant) without needing to flush or reset anything.
        let mut report_buf = [0u8; 64];
        while let Ok((len, _from)) = report_socket.recv_from(&mut report_buf) {
            if let Ok(report) = postcard::from_bytes::<RegionTickReport>(&report_buf[..len]) {
                received_reports.insert(report.region_id, report.tick);
            }
        }

        // Actually advance this region's real population through the
        // tick the cluster has authorized, then tell whoever is leader
        // (possibly this same process) that this region is genuinely
        // done with it. This is the workload finding I1 flagged as
        // missing: previously nothing here ever ran a tick of biology.
        if matches!(
            state.lifecycle,
            consensus::LifecycleState::Running | consensus::LifecycleState::Pausing
        ) {
            if population.last_completed_tick != Some(state.authorized_tick) {
                population.advance_one_tick(state.authorized_tick);
                println!(
                    "region-node {}: advanced population to tick {} ({} alive)",
                    args.node_id,
                    state.authorized_tick,
                    population.living_count()
                );
                // Temporary observability addition: leadership_window has
                // no persisted/API-exposed path yet (coordinator note,
                // 2026-12-03) - log it directly once per simulated day
                // (DAILY_TICKS=144) so real imitation/influence data is
                // actually visible for this verification pass, not just
                // asserted. Safe to remove once a real API endpoint exists.
                if state.authorized_tick.is_multiple_of(144) {
                    let leaders = population.leadership_window.most_imitated();
                    println!(
                        "region-node {}: most-imitated individuals at tick {}: {:?}",
                        args.node_id, state.authorized_tick, leaders
                    );
                    println!(
                        "region-node {}: formal elected leader at tick {}: {:?}",
                        args.node_id,
                        state.authorized_tick,
                        population.election.leader()
                    );
                }
                if let Some(dir) = &args.replay_snapshot_dir {
                    if state
                        .authorized_tick
                        .is_multiple_of(args.replay_snapshot_interval)
                    {
                        // Serializing is pure/in-memory and cheap to do
                        // inline; only the actual disk write goes to the
                        // blocking pool (see replay_snapshot_bytes's doc
                        // comment for why individuals aren't moved there
                        // directly).
                        let bytes = replay_snapshot_bytes(
                            args.world_id,
                            args.node_id,
                            state.authorized_tick,
                            &population.individuals,
                            population.chronicle_snapshot(identifiers::RegionId::new(args.node_id)),
                        );
                        write_replay_snapshot_in_background(
                            dir.clone(),
                            args.world_id,
                            args.node_id,
                            state.authorized_tick,
                            bytes,
                            args.replay_snapshot_keep,
                        )
                        .await;
                    }
                }
            }
            // Must be checked independently of the advance-just-happened
            // branch above, not nested inside it: a node that restarts
            // with its population already restored to exactly the
            // currently-authorized tick (the normal case — checkpoint-on-
            // shutdown saves at the last authorized tick) never takes
            // that branch, yet the leader's own `received_reports` (a
            // fresh, empty map every process start, including the
            // leader's own restart) has no memory of this region's prior
            // report either. Without re-sending here, nobody ever reports
            // a tick every region has, in fact, already completed, and
            // the cluster deadlocks permanently — found via a real
            // cluster restart, not a simulated-transport test, since the
            // in-process suite always starts populations from empty.
            //
            // Deliberately resent on *every* loop pass (not just once per
            // tick): this side-channel is raw best-effort UDP with no
            // retry/ack of its own, and a real restart on this host has
            // been observed to drop exactly one such one-shot datagram
            // (the first packet on a cold ARP/network path after
            // container recreation), which previously deadlocked the
            // cluster permanently since nothing ever tried again. The
            // repeated send is cheap (one small datagram every 100ms per
            // node) and self-healing — it stops the moment
            // `population.last_completed_tick` moves past this tick.
            if population.last_completed_tick == Some(state.authorized_tick) {
                if let Some(leader_id) = raft.metrics().borrow().current_leader {
                    if leader_id == args.node_id {
                        received_reports.insert(args.node_id, state.authorized_tick);
                    } else if let Some(addr) = report_peer_addrs.get(&leader_id) {
                        let report = RegionTickReport {
                            region_id: args.node_id,
                            tick: state.authorized_tick,
                        };
                        if let Ok(bytes) = postcard::to_allocvec(&report) {
                            let _ = report_socket.send_to(&bytes, addr);
                        }
                    }
                }
            }
        }

        // Scoping note (originally found by this binary's own OS-process
        // smoke test, not caught by the in-process simulated-network
        // suites): openraft's `client_write` does NOT auto-forward to
        // the leader — a follower calling it on its own local `Raft`
        // handle always fails with a ForwardToLeader error. There is no
        // generic command-forwarding RPC in this build, so only the
        // leader process can submit any `AckTick` — the command still
        // carries each region's real id, it's only the *submission*
        // that's centralized. What used to be unconditional ("ack every
        // required region the instant the tick is authorized, since
        // there was no real regional workload to wait on") is now gated
        // on `should_ack_region`, which requires a real same-tick
        // `RegionTickReport` for every region, including this leader's
        // own (see above). Cross-region migration and reproduction are
        // still out of scope for this pass, so "the real workload" means
        // per-individual sense/decide/move/metabolize — not the full
        // simulation.
        if is_leader
            && matches!(
                state.lifecycle,
                consensus::LifecycleState::Running | consensus::LifecycleState::Pausing
            )
            && last_acked_tick != Some(state.authorized_tick)
        {
            let mut all_acked = true;
            for &region_id in &state.required_regions {
                if state.pending_tick_acks.contains(&region_id) {
                    continue;
                }
                if !should_ack_region(region_id, &received_reports, state.authorized_tick) {
                    all_acked = false;
                    continue;
                }
                if world_clock::tick::ack_tick(&raft, region_id, state.authorized_tick)
                    .await
                    .is_err()
                {
                    all_acked = false;
                }
            }
            if all_acked {
                last_acked_tick = Some(state.authorized_tick);
            }
        }
    }

    if let Some(path) = &args.population_checkpoint_out {
        let region_id = identifiers::RegionId::new(args.node_id);
        let bytes = population_checkpoint_bytes(
            args.world_id,
            region_id,
            storage.management_state().authorized_tick,
            &population.individuals,
            population.chronicle_snapshot(region_id),
        );
        match std::fs::write(path, &bytes) {
            Ok(()) => println!(
                "region-node {}: wrote {}-individual population dump to {path}",
                args.node_id,
                population.individuals.len()
            ),
            Err(e) => eprintln!(
                "region-node {}: failed to write population dump to {path}: {e}",
                args.node_id
            ),
        }
    }

    let _ = shutdown_tx.send(());
    let _ = pump.await;
}

#[cfg(test)]
mod tests {
    use super::{
        build_telemetry_sink, emit_telemetry, individual_to_record, mqtt_sink_config,
        next_durable_incarnation, population_checkpoint_bytes, prune_old_snapshots,
        record_to_individual, replay_snapshot_path, report_port, resolve_peer_addr,
        resolve_peer_addr_with_timeout, should_ack_region, strongest_signal_outcome_strength,
        write_replay_snapshot, MilestoneFlags, PopulationConfig, RegionPopulation,
        RegionTickReport, FOUNDERS_PER_REGION, NEWBORN_ID_BASE_OFFSET,
    };
    use platforms_linux::FilesystemStorage;
    use std::collections::HashMap;
    use std::time::Duration;

    #[test]
    fn next_durable_incarnation_starts_at_one_for_a_brand_new_storage_dir() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = FilesystemStorage::new(dir.path());
        assert_eq!(next_durable_incarnation(&mut storage).value(), 1);
    }

    #[test]
    fn next_durable_incarnation_strictly_increases_across_separate_storage_handles() {
        // Separate `FilesystemStorage` instances simulate separate process
        // starts against the same persistent `/data` volume — the real
        // scenario a container restart produces, and the exact case the
        // old hardcoded `IncarnationId::new(1)` got wrong every time.
        let dir = tempfile::tempdir().unwrap();
        let first = next_durable_incarnation(&mut FilesystemStorage::new(dir.path()));
        let second = next_durable_incarnation(&mut FilesystemStorage::new(dir.path()));
        let third = next_durable_incarnation(&mut FilesystemStorage::new(dir.path()));
        assert_eq!(first.value(), 1);
        assert_eq!(second.value(), 2);
        assert_eq!(third.value(), 3);
    }

    #[test]
    fn next_durable_incarnation_is_unaffected_by_unrelated_storage_dir_contents() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = FilesystemStorage::new(dir.path());
        platform_api::Storage::write_atomic(&mut storage, "consensus.log", b"unrelated").unwrap();
        assert_eq!(next_durable_incarnation(&mut storage).value(), 1);
    }

    #[test]
    fn report_port_is_the_raft_port_offset_by_one_thousand() {
        assert_eq!(report_port(9001), 10001);
    }

    #[test]
    fn report_port_saturates_instead_of_overflowing_near_the_top_of_the_range() {
        assert_eq!(report_port(u16::MAX), u16::MAX);
    }

    #[test]
    fn should_ack_region_is_true_once_a_report_for_the_exact_authorized_tick_arrives() {
        let mut received = HashMap::new();
        received.insert(3u64, 7u64);
        assert!(should_ack_region(3, &received, 7));
    }

    #[test]
    fn should_ack_region_rejects_a_report_for_an_older_tick() {
        let mut received = HashMap::new();
        received.insert(3u64, 6u64);
        assert!(!should_ack_region(3, &received, 7));
    }

    #[test]
    fn should_ack_region_rejects_a_region_with_no_report_at_all() {
        let received: HashMap<u64, u64> = HashMap::new();
        assert!(!should_ack_region(5, &received, 1));
    }

    #[test]
    fn replay_snapshot_path_matches_the_layout_observatory_api_reads() {
        let path = replay_snapshot_path("/snaps", 9, 3, 128);
        assert_eq!(
            path,
            std::path::Path::new("/snaps/world-9/region-3/tick-128.bin")
        );
    }

    #[test]
    fn write_replay_snapshot_creates_a_decodable_checkpoint_at_the_expected_path() {
        let dir = tempfile::tempdir().unwrap();
        let population = RegionPopulation::bootstrap(42, 7);
        write_replay_snapshot(
            dir.path().to_str().unwrap(),
            9,
            7,
            5,
            &population.individuals,
            population.chronicle_snapshot(identifiers::RegionId::new(7)),
            50,
        )
        .unwrap();
        let path = replay_snapshot_path(dir.path().to_str().unwrap(), 9, 7, 5);
        let bytes = std::fs::read(&path).unwrap();
        let checkpoint = persistence::Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(checkpoint.captured_tick, 5);
        let decoded = checkpoint.decode_population().unwrap();
        assert_eq!(decoded.population.len(), population.individuals.len());
    }

    #[test]
    fn write_replay_snapshot_prunes_older_ticks_beyond_the_keep_limit() {
        let dir = tempfile::tempdir().unwrap();
        let population = RegionPopulation::bootstrap(42, 7);
        for tick in [1, 2, 3] {
            write_replay_snapshot(
                dir.path().to_str().unwrap(),
                9,
                7,
                tick,
                &population.individuals,
                population.chronicle_snapshot(identifiers::RegionId::new(7)),
                2,
            )
            .unwrap();
        }
        let region_dir = dir.path().join("world-9").join("region-7");
        let mut remaining: Vec<u64> = std::fs::read_dir(&region_dir)
            .unwrap()
            .map(|e| {
                let name = e.unwrap().file_name().to_string_lossy().to_string();
                name.strip_prefix("tick-")
                    .unwrap()
                    .strip_suffix(".bin")
                    .unwrap()
                    .parse()
                    .unwrap()
            })
            .collect();
        remaining.sort();
        assert_eq!(remaining, vec![2, 3]);
    }

    #[test]
    fn prune_old_snapshots_ignores_malformed_filenames_instead_of_erroring() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("not-a-snapshot.txt"), b"stray file").unwrap();
        std::fs::write(dir.path().join("tick-abc.bin"), b"malformed tick").unwrap();
        std::fs::write(dir.path().join("tick-1.bin"), b"real").unwrap();
        prune_old_snapshots(dir.path(), 0).unwrap();
        // The one well-formed tick file is pruned (keep=0); the
        // malformed/stray entries are left untouched, not treated as
        // errors or as prunable snapshots.
        assert!(!dir.path().join("tick-1.bin").exists());
        assert!(dir.path().join("not-a-snapshot.txt").exists());
        assert!(dir.path().join("tick-abc.bin").exists());
    }

    #[test]
    fn a_freshly_reset_run_s_low_tick_numbers_are_not_pruned_as_older_than_a_stale_high_tick_file(
    ) {
        // Reproduces a real bug: `data/replay-snapshots` is deliberately
        // preserved across `make reset` (so the Historic view keeps the
        // previous run's data), but the new run's tick counter restarts
        // at 0. A leftover file from a previous run with a much higher
        // tick number is NOT more recently written just because its tick
        // number is numerically larger — pruning by parsed tick number
        // used to delete every write from the new run as "oldest" until
        // its tick count numerically caught up to the stale file.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tick-999999.bin"), b"stale run").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(dir.path().join("tick-0.bin"), b"fresh run").unwrap();
        prune_old_snapshots(dir.path(), 1).unwrap();
        assert!(
            dir.path().join("tick-0.bin").exists(),
            "the just-written fresh-run snapshot must survive pruning"
        );
        assert!(
            !dir.path().join("tick-999999.bin").exists(),
            "the genuinely older stale-run snapshot should be the one pruned"
        );
    }

    #[test]
    fn prune_old_snapshots_breaks_an_exact_mtime_tie_by_tick_number_not_read_dir_order() {
        // Reproduces a real gap an adversarial review found: without a
        // deterministic secondary key, two files sharing an mtime fall
        // back to `read_dir`'s OS-defined enumeration order, not write
        // order — this function and
        // `observatory-api::latest_snapshot_tick` reading the same
        // directory could then disagree about which file is "latest."
        // Forces an exact tie via `set_modified` rather than hoping a
        // tight write loop produces one, so this test is deterministic
        // regardless of the underlying filesystem's real timestamp
        // granularity.
        let dir = tempfile::tempdir().unwrap();
        let low_path = dir.path().join("tick-10.bin");
        let high_path = dir.path().join("tick-20.bin");
        std::fs::write(&low_path, b"x").unwrap();
        std::fs::write(&high_path, b"x").unwrap();
        let tied_time = std::fs::metadata(&low_path).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&high_path)
            .unwrap()
            .set_modified(tied_time)
            .unwrap();

        prune_old_snapshots(dir.path(), 1).unwrap();

        assert!(
            dir.path().join("tick-20.bin").exists(),
            "on an exact mtime tie, the higher tick number must be kept as the deterministic \
             tie-break, not whichever read_dir happened to enumerate second"
        );
        assert!(!dir.path().join("tick-10.bin").exists());
    }

    /// SPEC-energy-and-nutrition.md Task E5.2 / Success Criterion 6:
    /// re-measures the real `DeathCause::Unknown` fraction over a long
    /// real live run, the same kind this project's own investigation
    /// that motivated this spec already ran. Not part of the normal
    /// fast test suite (`#[ignore]`-gated — this is a slow, 20,000-tick
    /// diagnostic, not a pass/fail regression check): run explicitly
    /// with `cargo test -p region-node --release -- --ignored
    /// unknown_death_cause_fraction --nocapture` to see the printed
    /// tally. Builds its own `RegionPopulation` (mirroring `bootstrap_
    /// with_config`'s exact wiring) with a deliberately huge
    /// `EventLogConfig::capacity` so the real, already-wired
    /// `record_tick_events`/`chronicle::detect_events` pipeline this
    /// binary already uses in production never evicts a death event
    /// over the measurement window — no detection logic is
    /// reimplemented here, only real production code is driven and
    /// read.
    #[test]
    #[ignore = "slow (20k-tick) diagnostic measurement, not a regression check — run explicitly"]
    fn unknown_death_cause_fraction_over_a_long_live_run() {
        use std::collections::HashMap as Map;

        const TICKS: u64 = 20_000;
        let mut overall: Map<&'static str, u32> = Map::new();

        for seed in [1u64, 3, 7, 123, 1000] {
            let region_id = identifiers::RegionId::new(1);
            let runtime = simulation_core::RegionRuntime::generate(seed, region_id);
            let start = simulation_core::first_passable_tile(&runtime.map);
            let config = PopulationConfig::default();
            let tabular_config = config.tabular_config();
            let individuals = simulation_core::generate_population(
                seed,
                region_id,
                config.founders_per_region,
                start,
                |brain_seed| {
                    Box::new(brain_tabular::TabularBrain::new(
                        brain_seed,
                        tabular_config.clone(),
                    ))
                },
            );
            let mut regions = HashMap::new();
            regions.insert(region_id, runtime);
            let mut population = RegionPopulation {
                regions,
                individuals,
                last_completed_tick: None,
                pregnancies: HashMap::new(),
                genealogies: HashMap::new(),
                next_newborn_id: region_id.value() * 1_000_000 + NEWBORN_ID_BASE_OFFSET as u64,
                carrying_capacity: config.carrying_capacity(),
                world_seed: seed,
                death_ticks: HashMap::new(),
                event_log: chronicle::EventLog::new(chronicle::EventLogConfig { capacity: 2_000_000 }),
                harvest_tracker: chronicle::SustainableHarvestTracker::new(),
                era_window: chronicle::ResourceUsageWindow::with_default_capacity(),
                naming_window: chronicle::SelfNamingWindow::with_default_capacity(),
                milestones_recorded: MilestoneFlags::default(),
                leadership_window: chronicle::LeadershipWindow::with_default_capacity(),
                election: social::ElectionState::new(),
            };

            for tick in 1..=TICKS {
                population.advance_one_tick(tick);
            }

            for event in population.event_log.events() {
                if let chronicle::Event::IndividualDied { cause, .. } = event {
                    let key = match cause {
                        chronicle::DeathCause::Starvation => "Starvation",
                        chronicle::DeathCause::Exhaustion => "Exhaustion",
                        chronicle::DeathCause::Injury => "Injury",
                        chronicle::DeathCause::Predation => "Predation",
                        chronicle::DeathCause::OldAge => "OldAge",
                        chronicle::DeathCause::Unknown => "Unknown",
                    };
                    *overall.entry(key).or_insert(0) += 1;
                }
            }
        }

        let total: u32 = overall.values().sum();
        let unknown = *overall.get("Unknown").unwrap_or(&0);
        let fraction = if total > 0 { unknown as f64 / total as f64 } else { 0.0 };
        eprintln!("DeathCause tally across 5 seeds, {TICKS} ticks each: {overall:?}");
        eprintln!(
            "Unknown fraction: {unknown}/{total} = {:.4}",
            fraction
        );
        assert!(total > 0, "this run must produce at least some real deaths to measure against");
    }

    #[test]
    fn a_majority_of_founders_survive_past_the_tick_window_that_previously_killed_them_all() {
        // Reproduces a real bug, measured on the live cluster, not
        // guessed: at the old `ForagingConfig::default()` (placement
        // probability 0.08), 20-founder regions reliably went fully
        // extinct by tick ~1,900-2,300 regardless of brain quality —
        // confirmed against docs/experiments/survival-learning-
        // comparison.md showing random and tabular brains have the
        // *same* ~1,327-tick average lifespan at death, so better
        // foraging behavior alone couldn't have fixed this; the food
        // supply itself was the bottleneck. A 10-seed, 2,500-tick sweep
        // found 0.08 produced ~12% overall survival and 0.35 ~76% —
        // this pins a majority-survive outcome on several real seeds,
        // not just the one the bug was first noticed on.
        //
        // Per-seed living-founder counts at tick 2,500, with no
        // predators (SPEC-nature-predators-and-nightfall.md Task N2.1
        // added predators afterward): seed 1 -> 13/20, seed 3 -> 20/20,
        // seed 7 -> 12/20, seed 123 -> 24/20 (reproduction can exceed
        // the original founder count), seed 1000 -> ~10/20 (the
        // closest to this test's own >=50% bar). With
        // `ecology::PredatorConfig::default()` wired in, seed 1000
        // alone dips to 9/20 (just under 50%, still a real pass since
        // 4 of 5 seeds clear the bar) while the other four seeds are
        // unaffected within rounding — see
        // `simulation_core::BASE_PREDATOR_ATTACK_DAMAGE`'s doc comment
        // for the full sweep that produced this. Recorded here, not
        // just in that constant's doc comment, so a future citation of
        // "this test's own numbers" is actually accurate rather than
        // pointing at a comment with no per-seed breakdown (a real gap
        // an independent review caught — see this project's review
        // history for SPEC-nature-predators-and-nightfall.md).
        let mut majority_survived = 0;
        for seed in [1u64, 3, 7, 123, 1000] {
            let mut population = RegionPopulation::bootstrap(seed, 1);
            let founders = population.individuals.len();
            for tick in 1..=2_500 {
                population.advance_one_tick(tick);
            }
            if population.living_count() * 2 >= founders {
                majority_survived += 1;
            }
        }
        assert!(
            majority_survived >= 3,
            "expected a majority of founders to survive to tick 2,500 on at least 3 of 5 \
             seeds; got {majority_survived}/5 — the food supply may be under-provisioned again"
        );
    }

    #[test]
    fn a_real_population_eventually_produces_a_birth_with_default_fertility_config() {
        // Reproduces a real bug: this binary never called into
        // `reproduction` at all, so a founder population was a fixed,
        // non-renewable resource — guaranteed to reach zero eventually
        // no matter how good foraging behavior was, since nothing ever
        // added to it. `FertilityConfig::default()`'s 2,000-tick
        // gestation means a birth can't appear before tick 2,000 even
        // in the best case (instant conception at tick 0), so this runs
        // comfortably past that.
        let mut population = RegionPopulation::bootstrap(7, 1);
        for tick in 1..=2_500 {
            population.advance_one_tick(tick);
        }
        // Not asserting `individuals.len() > initial_count`: dead
        // individuals are pruned from memory after
        // `CORPSE_RETENTION_TICKS`, so the Vec's length no longer
        // monotonically tracks "any birth ever happened." `genealogies`
        // only ever gains an entry inside `handle_births`, so it's the
        // real, unambiguous signal.
        assert!(
            !population.genealogies.is_empty(),
            "a birth must record genealogy for its newborn"
        );
    }

    #[test]
    fn region_tick_report_round_trips_through_postcard() {
        let report = RegionTickReport {
            region_id: 4,
            tick: 123,
        };
        let bytes = postcard::to_allocvec(&report).unwrap();
        let decoded: RegionTickReport = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, report);
    }

    #[test]
    fn region_population_bootstrap_produces_the_configured_founder_count_all_alive() {
        let population = RegionPopulation::bootstrap(42, 7);
        assert_eq!(population.individuals.len(), FOUNDERS_PER_REGION as usize);
        assert_eq!(population.living_count(), FOUNDERS_PER_REGION as usize);
        assert_eq!(population.last_completed_tick, None);
    }

    #[test]
    fn bootstrap_with_config_honors_a_custom_founders_per_region() {
        let config = PopulationConfig {
            founders_per_region: 5,
            max_q_table_entries: PopulationConfig::default().max_q_table_entries,
        };
        let population = RegionPopulation::bootstrap_with_config(42, 7, config);
        assert_eq!(population.individuals.len(), 5);
        assert_eq!(population.living_count(), 5);
    }

    #[test]
    fn population_config_tabular_config_carries_the_configured_q_table_cap_through() {
        let config = PopulationConfig {
            founders_per_region: PopulationConfig::default().founders_per_region,
            max_q_table_entries: 7,
        };
        assert_eq!(config.tabular_config().max_q_table_entries, 7);
    }

    #[test]
    fn carrying_capacity_is_strictly_above_founders_per_region() {
        // Reproduces a real bug: a cap exactly equal to the founder
        // count means the population starts "at capacity" on day one,
        // so `handle_conception` refuses to even attempt conception
        // until the first death opens a slot — needlessly racing the
        // ~2,000-tick gestation clock instead of giving it a head
        // start. Must stay strictly greater for any founders_per_region
        // value, not just the default.
        for founders_per_region in [1, 5, 20, 100] {
            let config = PopulationConfig {
                founders_per_region,
                ..PopulationConfig::default()
            };
            assert!(
                config.carrying_capacity() > founders_per_region,
                "carrying_capacity ({}) must exceed founders_per_region ({founders_per_region})",
                config.carrying_capacity()
            );
        }
    }

    #[test]
    fn bootstrap_with_config_rejects_a_founders_per_region_that_would_collide_with_newborn_ids() {
        // Reproduces a real gap an adversarial review found: nothing
        // validated `founders_per_region` against the newborn ID base
        // offset (region*1_000_000 + 500_000) — a large enough value
        // would let a founder's own ID collide with the newborn ID
        // space, and separately could overflow `carrying_capacity`'s
        // `founders_per_region * 2` for an absurd enough input.
        let config = PopulationConfig {
            founders_per_region: NEWBORN_ID_BASE_OFFSET,
            ..PopulationConfig::default()
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            RegionPopulation::bootstrap_with_config(1, 1, config)
        }));
        assert!(
            result.is_err(),
            "a founders_per_region at the newborn ID base offset must be rejected, not silently \
             accepted into an ID-colliding configuration"
        );
    }

    #[test]
    fn restore_or_bootstrap_with_config_falls_back_to_the_configured_founder_count_with_no_checkpoint(
    ) {
        let config = PopulationConfig {
            founders_per_region: 3,
            max_q_table_entries: PopulationConfig::default().max_q_table_entries,
        };
        let population =
            RegionPopulation::restore_or_bootstrap_with_config(9, 2, None, config);
        assert_eq!(population.individuals.len(), 3);
    }

    #[test]
    fn region_population_bootstrap_is_deterministic_for_the_same_seed_and_node() {
        let a = RegionPopulation::bootstrap(42, 7);
        let b = RegionPopulation::bootstrap(42, 7);
        assert_eq!(
            a.individuals.iter().map(|i| i.id).collect::<Vec<_>>(),
            b.individuals.iter().map(|i| i.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn region_population_advance_one_tick_records_the_completed_tick() {
        let mut population = RegionPopulation::bootstrap(1, 1);
        population.advance_one_tick(5);
        assert_eq!(population.last_completed_tick, Some(5));
    }

    #[test]
    fn advance_one_tick_regenerates_partially_depleted_food() {
        // Reproduces a real bug: this binary's tick loop never called
        // `ForagingGrid::regenerate_all`, unlike every experiment
        // harness, so partially-foraged patches never recovered any of
        // their consumed quantity — a one-way ratchet toward total
        // regional starvation. (A patch driven all the way to literal
        // zero is a separate, intentional case — logistic regrowth
        // cannot restart from nothing, see
        // `crates/ecology`'s own `ResourcePool::regenerate` and
        // `repeated_consumption_without_regeneration_drives_a_patch_to_zero`
        // — so this test only covers the realistic "foraged some, not
        // all" case the live cluster actually hits continuously.)
        let region_id = identifiers::RegionId::new(1);
        let mut population = RegionPopulation::bootstrap(1, 1);
        let region = population.regions.get_mut(&region_id).unwrap();
        // `nearest_within(x, y, 0)` centered exactly on a patch's own
        // coordinates is the non-mutating way to read it (distance 0 is
        // always `<= max_range`); `consume_at(.., 0.0)` would NOT work
        // here since `ResourcePool::consume` returns `amount.min(quantity)`
        // — requesting 0 always returns 0, regardless of what's there.
        let (px, py) = (0..geography::REGION_SIZE)
            .flat_map(|y| (0..geography::REGION_SIZE).map(move |x| (x, y)))
            .find(|&(x, y)| region.food.nearest_within(x, y, 0).is_some())
            .expect("dense default placement must have at least one patch");

        // Partially deplete it — not to literal zero, since logistic
        // regrowth cannot restart from nothing (see
        // `ResourcePool::regenerate`'s doc comment); this is the
        // realistic case the live cluster hits continuously.
        region.food.consume_at(px, py, 1.0);
        let depleted = region
            .food
            .nearest_within(px, py, 0)
            .expect("patch still exists after a partial consume")
            .abundance_fraction;

        population.advance_one_tick(1);

        let region = population.regions.get(&region_id).unwrap();
        let after = region
            .food
            .nearest_within(px, py, 0)
            .expect("patch still exists after regeneration")
            .abundance_fraction;
        assert!(
            after > depleted,
            "a single tick must regenerate some of what was consumed (depleted={depleted}, \
             after={after}) — without the fix, consumed quantity never comes back"
        );
    }

    #[test]
    fn individual_to_record_round_trips_through_a_population_checkpoint() {
        let region_id = identifiers::RegionId::new(2);
        let population = RegionPopulation::bootstrap(9, 2);
        let records: Vec<_> = population
            .individuals
            .iter()
            .map(|ind| individual_to_record(region_id, ind))
            .collect();

        let checkpoint = persistence::Checkpoint::new_with_population(
            identifiers::CheckpointId::new(1),
            identifiers::WorldId::new(9),
            0,
            Vec::new(),
            records.clone(),
        );
        let decoded = checkpoint.decode_population().unwrap().population;

        assert_eq!(decoded.len(), records.len());
        for (original, round_tripped) in records.iter().zip(decoded.iter()) {
            assert_eq!(original.id, round_tripped.id);
            assert_eq!(original.region, round_tripped.region);
            assert_eq!(original.position, round_tripped.position);
            assert_eq!(original.genealogy, round_tripped.genealogy);
        }
    }

    #[test]
    fn record_to_individual_reconstructs_id_position_and_vitals() {
        let region_id = identifiers::RegionId::new(2);
        let population = RegionPopulation::bootstrap(9, 2);
        let original = &population.individuals[0];
        let record = individual_to_record(region_id, original);

        let restored = record_to_individual(&record, brain_tabular::TabularConfig::default())
            .expect("a Tabular record must decode");
        assert_eq!(restored.id, original.id);
        assert_eq!(restored.region, region_id);
        assert_eq!(restored.position, original.position);
        assert_eq!(restored.biology.is_alive(), original.biology.is_alive());
    }

    #[test]
    fn a_grasped_held_object_survives_an_individual_to_record_and_back_round_trip() {
        // End-to-end proof for SPEC-discovery-and-chronicle.md Task
        // D1.2's held-object slot: a real `Grasp` evaluated through
        // `motor::evaluate_action_with` populates a real
        // `SimIndividual`'s held slot, and that slot survives this
        // binary's actual checkpoint conversion (`individual_to_record`
        // -> `persistence::IndividualRecord` -> `record_to_individual`)
        // byte-identically, not just within `simulation-core`'s own
        // unit tests.
        let region_id = identifiers::RegionId::new(2);
        let mut population = RegionPopulation::bootstrap(9, 2);
        let region_map = population.regions.get(&region_id).unwrap().map.clone();
        let props = materials::MaterialProperties::new(2.0, 1.0, 0.7, 0.9, 0.0, 1.0).unwrap();

        let grasped = population.individuals[0]
            .apply_grasp_release(
                motor::ActionIntent {
                    kind: motor::ActionKind::Grasp,
                },
                &region_map,
                &motor::MotorConfig::default(),
                Some(props),
            )
            .is_ok();
        assert!(grasped, "a living founder's Grasp must be legal");
        assert_eq!(population.individuals[0].held_object(), Some(props));

        let record = individual_to_record(region_id, &population.individuals[0]);
        assert_eq!(record.held_object, Some(props));

        let restored = record_to_individual(&record, brain_tabular::TabularConfig::default())
            .expect("a Tabular record must decode");
        assert_eq!(restored.held_object(), Some(props));
    }

    /// End-to-end proof, half one of the round trip: a real `Vocalise`
    /// through several real `advance_one_tick` calls lets an adjacent
    /// listener learn a real signal/outcome association
    /// (`memory::AssociativeMemory`, via
    /// `simulation_core::apply_tick_communication`), and
    /// `individual_to_record` now carries that real learned value
    /// through to the checkpoint shape instead of the fresh, empty
    /// placeholder it used to hardcode.
    ///
    /// Uses a fixed-action `AlwaysAct` brain (same deterministic-action
    /// fixture `apply_tick_social_interactions`'s own tests above use)
    /// so the speaker reliably vocalises every tick — `AlwaysAct::
    /// snapshot` reports `BrainArchitecture::Random`, which
    /// `record_to_individual` legitimately refuses to decode back into a
    /// live individual (this binary's real population only ever uses
    /// `TabularBrain`), so the *restore* half of this round trip is
    /// proven separately below
    /// (`record_to_individual_restores_a_real_persisted_associative_memory`)
    /// against a real, decodable `Tabular` snapshot instead.
    #[test]
    fn individual_to_record_carries_a_real_learned_signal_association_not_a_fresh_placeholder() {
        let region_id = identifiers::RegionId::new(1);
        let runtime = simulation_core::RegionRuntime::generate(1, region_id);
        let speaker_position = motor::LocalPosition { x: 5, y: 5 };
        let listener_position = motor::LocalPosition { x: 6, y: 5 };

        let speaker = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            speaker_position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Vocalise(3))),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let listener = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(2),
            region_id,
            listener_position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Male),
            Box::new(AlwaysAct(motor::ActionKind::Rest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population =
            multi_individual_population(region_id, runtime, vec![speaker, listener]);

        for tick in 1..=5u64 {
            population.advance_one_tick(tick);
        }

        let repertoire = communication::SignalRepertoire::default_size();
        let signature = repertoire
            .signature_for(communication::SignalId(3))
            .unwrap();
        let learned = population.individuals[1].associative_memory().predict(&signature);
        assert!(
            learned.is_some(),
            "the listener must have learned a real association after several real ticks"
        );

        let record = individual_to_record(region_id, &population.individuals[1]);
        assert_eq!(
            record.associative_memory.predict(&signature),
            learned,
            "individual_to_record must carry the real learned memory, not a fresh placeholder"
        );
    }

    /// Other half of the round trip: `record_to_individual` must thread
    /// `persistence::IndividualRecord::associative_memory` into the
    /// reconstructed `SimIndividual` rather than discarding it (which is
    /// what it did before this task — see `record_to_individual`'s own
    /// call site, which used to always pass a fresh
    /// `AssociativeMemory::new(..)`). Builds a real, decodable `Tabular`
    /// record from a real bootstrapped founder (same base
    /// `individual_to_record` call the other persistence tests above
    /// use), then overrides only `associative_memory` with a real value
    /// seeded via that type's own public `observe` API — `memory::
    /// AssociativeMemory`'s own test module already proves `observe`/
    /// `predict` correct in isolation; this test proves `record_to_
    /// individual` actually uses the field, not that the field's own
    /// learning mechanism works.
    #[test]
    fn record_to_individual_restores_a_real_persisted_associative_memory() {
        let region_id = identifiers::RegionId::new(2);
        let population = RegionPopulation::bootstrap(9, 2);
        let mut record = individual_to_record(region_id, &population.individuals[0]);

        let mut seeded = memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default());
        seeded.observe([0.3; 8], 0.75, 0);
        record.associative_memory = seeded;

        let restored = record_to_individual(&record, brain_tabular::TabularConfig::default())
            .expect("a Tabular record must decode");
        assert_eq!(
            restored.associative_memory().predict(&[0.3; 8]),
            Some(0.75),
            "record_to_individual must restore the real persisted associative memory, not \
             discard it in favor of a fresh one"
        );
    }

    /// End-to-end proof that `chronicle_snapshot`'s
    /// `strongest_signal_outcome_strength`/`population_label` are now
    /// fed real data instead of the permanent `None`/`Default` this
    /// task found: several speakers, each vocalising a distinct signal,
    /// and two listeners who both perceive all of them over enough
    /// real ticks to cross both halves of `chronicle::
    /// SelfNamingWindow::crosses_self_naming_threshold` (enough
    /// *distinct* associations, earned by enough *distinct
    /// individuals*).
    #[test]
    fn repeated_real_vocalisation_feeds_the_naming_window_until_the_population_self_names() {
        let region_id = identifiers::RegionId::new(1);
        let runtime = simulation_core::RegionRuntime::generate(1, region_id);

        fn speaker(id: u64, position: motor::LocalPosition, signal_index: u8) -> simulation_core::SimIndividual {
            simulation_core::SimIndividual::new(
                identifiers::IndividualId::new(id),
                identifiers::RegionId::new(1),
                position,
                biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
                biology::BiologicalState::founder(biology::Sex::Female),
                Box::new(AlwaysAct(motor::ActionKind::Vocalise(signal_index))),
                None,
                memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
                None,
                social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
                memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
            )
        }
        fn listener(id: u64, position: motor::LocalPosition) -> simulation_core::SimIndividual {
            simulation_core::SimIndividual::new(
                identifiers::IndividualId::new(id),
                identifiers::RegionId::new(1),
                position,
                biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
                biology::BiologicalState::founder(biology::Sex::Male),
                Box::new(AlwaysAct(motor::ActionKind::Rest)),
                None,
                memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
                None,
                social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
                memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
            )
        }

        let individuals = vec![
            speaker(1, motor::LocalPosition { x: 5, y: 5 }, 0),
            speaker(2, motor::LocalPosition { x: 5, y: 6 }, 1),
            speaker(3, motor::LocalPosition { x: 5, y: 7 }, 2),
            listener(4, motor::LocalPosition { x: 5, y: 8 }),
            listener(5, motor::LocalPosition { x: 5, y: 9 }),
        ];
        let mut population = multi_individual_population(region_id, runtime, individuals);

        assert_eq!(
            population.chronicle_snapshot(region_id).population_label,
            chronicle::PopulationLabel::Default(region_id),
            "before any real learning, the population label must stay at its default"
        );

        // `AssociativeMemoryConfig::default().reinforcement_amount ==
        // 0.1`, so 6 consistent real observations comfortably clears
        // `chronicle::SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD == 0.5`.
        for tick in 1..=6u64 {
            population.advance_one_tick(tick);
        }

        let snapshot = population.chronicle_snapshot(region_id);
        match snapshot.population_label {
            chronicle::PopulationLabel::SelfChosen(name) => {
                assert!(
                    !name.is_empty(),
                    "a self-chosen name must be a real, non-empty derived string"
                );
            }
            chronicle::PopulationLabel::Default(_) => panic!(
                "after enough real, independently-learned signal/outcome associations, the \
                 population label must have replaced its default — naming_window is still not \
                 being fed real data"
            ),
        }

        let listener_four_strength = population
            .individuals
            .iter()
            .find(|i| i.id == identifiers::IndividualId::new(4))
            .map(|i| {
                strongest_signal_outcome_strength(
                    i.associative_memory(),
                    &communication::SignalRepertoire::default_size(),
                )
            })
            .unwrap();
        assert!(
            listener_four_strength.is_some_and(|s| s > 0.0),
            "strongest_signal_outcome_strength must now reflect real learned state, not the \
             permanent None this task found"
        );
    }

    #[test]
    fn restore_or_bootstrap_falls_back_to_a_fresh_population_with_no_checkpoint_path() {
        let population = RegionPopulation::restore_or_bootstrap(9, 2, None);
        assert_eq!(population.individuals.len(), FOUNDERS_PER_REGION as usize);
        assert_eq!(population.last_completed_tick, None);
    }

    #[test]
    fn restore_or_bootstrap_falls_back_to_a_fresh_population_when_the_file_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("population.checkpoint");
        std::fs::write(&path, b"not a valid checkpoint").unwrap();
        let population = RegionPopulation::restore_or_bootstrap(9, 2, Some(path.to_str().unwrap()));
        assert_eq!(population.individuals.len(), FOUNDERS_PER_REGION as usize);
        assert_eq!(population.last_completed_tick, None);
    }

    #[test]
    fn restore_or_bootstrap_genuinely_restores_a_real_written_checkpoint_not_a_fresh_bootstrap() {
        let region_id = identifiers::RegionId::new(3);
        let mut population = RegionPopulation::bootstrap(9, 3);
        population.advance_one_tick(1);
        population.advance_one_tick(2);
        let original_ids: Vec<_> = population.individuals.iter().map(|i| i.id).collect();

        let bytes = population_checkpoint_bytes(
            9,
            region_id,
            2,
            &population.individuals,
            population.chronicle_snapshot(region_id),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("population.checkpoint");
        std::fs::write(&path, &bytes).unwrap();

        let restored = RegionPopulation::restore_or_bootstrap(9, 3, Some(path.to_str().unwrap()));
        // The real assertion: this is the *same* population (same ids,
        // same count, already past tick 2), not a fresh bootstrap that
        // happens to also produce `FOUNDERS_PER_REGION` individuals.
        assert_eq!(restored.last_completed_tick, Some(2));
        let restored_ids: Vec<_> = restored.individuals.iter().map(|i| i.id).collect();
        assert_eq!(restored_ids, original_ids);
    }

    #[test]
    fn a_dead_individual_is_pruned_once_the_retention_window_elapses() {
        // Reproduces a real bug: births append to `individuals` but
        // nothing ever removed a death — on a node that runs forever,
        // that's unbounded memory growth, exactly the kind of
        // regression the commit adding reproduction warned about
        // (culture_experiment.rs's ~9GB RSS incident) but introduced
        // itself by capping only the *living* count.
        let mut population = RegionPopulation::bootstrap(1, 1);
        let dead_id = population.individuals[0].id;
        let _ = population.individuals[0].biology.adjust_health(-1.0);
        assert!(!population.individuals[0].biology.is_alive());

        population.advance_one_tick(1);
        assert!(
            population.individuals.iter().any(|i| i.id == dead_id),
            "a corpse must still be present immediately after death"
        );

        for tick in 2..=(RegionPopulation::CORPSE_RETENTION_TICKS + 1) {
            population.advance_one_tick(tick);
        }
        assert!(
            !population.individuals.iter().any(|i| i.id == dead_id),
            "a corpse must be pruned once CORPSE_RETENTION_TICKS have passed since death"
        );
    }

    #[test]
    fn a_dead_mothers_pregnancy_is_removed_rather_than_leaking_forever() {
        // Reproduces a real bug: a mother who dies mid-gestation never
        // gives birth (correct), but nothing used to remove her
        // now-permanently-stuck `Pregnancy` from `self.pregnancies`
        // either — an unbounded leak on a node that runs forever.
        let mut population = RegionPopulation::bootstrap(1, 1);
        let mother_id = population.individuals.iter().find(|i| i.biology.sex() == biology::Sex::Female).unwrap().id;
        let father_id = population.individuals.iter().find(|i| i.biology.sex() == biology::Sex::Male).unwrap().id;
        population.pregnancies.insert(
            mother_id,
            reproduction::Pregnancy {
                mother: mother_id,
                father: father_id,
                conceived_tick: 0,
            },
        );
        let mother = population.individuals.iter_mut().find(|i| i.id == mother_id).unwrap();
        let _ = mother.biology.adjust_health(-1.0);
        assert!(!mother.biology.is_alive());

        population.advance_one_tick(1);

        assert!(
            !population.pregnancies.contains_key(&mother_id),
            "a dead mother's pregnancy must be removed, not left to leak forever"
        );
    }

    #[test]
    fn restoring_a_checkpoint_clears_a_stuck_pregnant_flag() {
        // Reproduces a real bug: `pregnancies` always resets to empty on
        // restore (in-flight pregnancy details aren't persisted), but
        // `biology.pregnant` is a persisted bool that survived the
        // round-trip untouched — a mother pregnant at checkpoint time
        // came back permanently marked pregnant with no way to ever
        // clear it, silently excluding her from conception forever.
        let region_id = identifiers::RegionId::new(1);
        let mut population = RegionPopulation::bootstrap(1, 1);
        let mother = population
            .individuals
            .iter_mut()
            .find(|i| i.biology.sex() == biology::Sex::Female)
            .unwrap();
        mother.biology.set_pregnant(true).unwrap();
        let mother_id = mother.id;

        let bytes = population_checkpoint_bytes(
            1,
            region_id,
            0,
            &population.individuals,
            population.chronicle_snapshot(region_id),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("population.checkpoint");
        std::fs::write(&path, &bytes).unwrap();

        let restored = RegionPopulation::restore_or_bootstrap(1, 1, Some(path.to_str().unwrap()));
        let restored_mother = restored.individuals.iter().find(|i| i.id == mother_id).unwrap();
        assert!(
            !restored_mother.biology.is_pregnant(),
            "a restored individual must not come back permanently stuck pregnant"
        );
    }

    #[test]
    fn births_never_push_living_population_past_carrying_capacity_even_when_many_mature_at_once() {
        // Reproduces a real bug: the cap was only checked at conception
        // time. Gestation takes 2,000 ticks and doesn't move the living
        // count, so many pregnancies can mature in the very same tick —
        // without a second check at birth time, all of them would be
        // born unconditionally, overshooting carrying_capacity in one
        // shot.
        let mut population = RegionPopulation::bootstrap(1, 1);
        let father_id = population.individuals[0].id;
        // Lower the cap to just above the current living count — plenty
        // of headroom-respecting room for a *few* births, but this
        // test gives it many more ready pregnancies than that (reusing
        // all 20 existing founders as "mother" keys; `handle_births`
        // doesn't check sex, only that the id exists, is alive, and
        // gestation is complete, so this bypasses `can_conceive`
        // deliberately to construct the "many mature at once" scenario
        // without needing more individuals than already exist).
        let capacity = population.living_count() + 3;
        population.carrying_capacity = capacity as u32;
        for individual in &population.individuals {
            population.pregnancies.insert(
                individual.id,
                reproduction::Pregnancy {
                    mother: individual.id,
                    father: father_id,
                    conceived_tick: 0,
                },
            );
        }

        population.advance_one_tick(3_000); // well past any default gestation

        assert!(
            population.living_count() <= capacity,
            "living population ({}) must never exceed carrying_capacity ({})",
            population.living_count(),
            capacity
        );
        assert!(
            !population.pregnancies.is_empty(),
            "pregnancies that couldn't fit under the cap must be deferred, not dropped or born anyway"
        );
    }

    #[test]
    fn population_checkpoint_bytes_round_trips_the_real_bootstrapped_population() {
        let population = RegionPopulation::bootstrap(9, 2);
        let region_id = identifiers::RegionId::new(2);
        let bytes = population_checkpoint_bytes(
            9,
            region_id,
            0,
            &population.individuals,
            population.chronicle_snapshot(region_id),
        );

        let checkpoint = persistence::Checkpoint::from_bytes(&bytes).unwrap();
        let decoded = checkpoint.decode_population().unwrap().population;
        assert_eq!(decoded.len(), population.individuals.len());
        assert!(decoded.iter().all(|record| record.region == region_id));
    }

    #[test]
    fn population_checkpoint_bytes_is_empty_population_when_no_individuals_remain() {
        let empty_region = identifiers::RegionId::new(2);
        let bytes = population_checkpoint_bytes(
            9,
            empty_region,
            0,
            &[],
            persistence::RegionChronicleSnapshot::empty(empty_region),
        );
        let checkpoint = persistence::Checkpoint::from_bytes(&bytes).unwrap();
        assert!(checkpoint
            .decode_population()
            .unwrap()
            .population
            .is_empty());
    }

    #[test]
    fn mqtt_sink_config_uses_the_given_host_and_port() {
        let config = mqtt_sink_config(3, "mosquitto", Some(1884));
        assert_eq!(config.broker_host, "mosquitto");
        assert_eq!(config.broker_port, 1884);
        assert!(config.client_id.contains("region-node-3"));
    }

    #[test]
    fn mqtt_sink_config_defaults_port_to_1883_when_unset() {
        let config = mqtt_sink_config(1, "mosquitto", None);
        assert_eq!(config.broker_port, 1883);
    }

    #[test]
    fn mqtt_sink_config_gives_distinct_client_ids_for_distinct_nodes() {
        let a = mqtt_sink_config(1, "mosquitto", None);
        let b = mqtt_sink_config(2, "mosquitto", None);
        assert_ne!(a.client_id, b.client_id);
    }

    #[tokio::test]
    async fn no_mqtt_host_configured_falls_back_to_in_memory_without_connecting() {
        // Doesn't hang or error even with no broker anywhere — proves the
        // None path never attempts a connection at all.
        let mut sink = build_telemetry_sink(1, None, None).await;
        emit_telemetry(&mut *sink, Some(1), consensus::LifecycleState::Running, 1);
    }

    #[tokio::test]
    async fn an_unreachable_mqtt_broker_falls_back_to_in_memory_instead_of_panicking() {
        // Port 1 is a real, always-refused connection on localhost (no
        // listener can bind to it without root) — this proves a real
        // connection failure degrades gracefully rather than crashing the
        // whole node, per the hard rule that telemetry must never be able
        // to stop the simulation.
        let mut sink = build_telemetry_sink(1, Some("127.0.0.1"), Some(1)).await;
        emit_telemetry(&mut *sink, Some(1), consensus::LifecycleState::Running, 1);
    }

    #[test]
    fn emitting_telemetry_publishes_world_status_and_world_clock() {
        let mut sink = telemetry::InMemorySink::new(telemetry::SinkConfig::default());
        emit_telemetry(&mut sink, Some(42), consensus::LifecycleState::Running, 7);

        assert_eq!(sink.published.len(), 2);
        assert_eq!(sink.published[0].0, telemetry::world_status_topic(42));
        assert_eq!(sink.published[1].0, telemetry::world_clock_topic(42));

        let clock: telemetry::WorldClock = postcard::from_bytes(&sink.published[1].1).unwrap();
        assert_eq!(
            clock,
            telemetry::WorldClock {
                world_id: 42,
                authorized_tick: 7
            }
        );
    }

    #[test]
    fn emitting_telemetry_with_no_world_id_yet_publishes_nothing() {
        let mut sink = telemetry::InMemorySink::new(telemetry::SinkConfig::default());
        emit_telemetry(&mut sink, None, consensus::LifecycleState::Uninitialised, 0);
        assert!(sink.published.is_empty());
    }

    #[test]
    fn a_sink_that_always_rejects_never_panics_or_propagates_an_error() {
        struct AlwaysRejects;
        impl telemetry::TelemetrySink for AlwaysRejects {
            fn publish(
                &mut self,
                _topic: &str,
                _payload: &[u8],
            ) -> Result<(), telemetry::TelemetryError> {
                Err(telemetry::TelemetryError::PayloadTooLarge {
                    actual: 1,
                    limit: 0,
                })
            }
        }
        // The real assertion is that this doesn't panic: emit_telemetry's
        // return type is `()`, so a caller has no way to observe failure —
        // telemetry must never be able to stall or crash the real tick loop.
        let mut sink = AlwaysRejects;
        emit_telemetry(&mut sink, Some(1), consensus::LifecycleState::Running, 1);
    }

    #[test]
    fn an_ip_literal_resolves_without_touching_dns() {
        let addr = resolve_peer_addr("127.0.0.1:9001");
        assert_eq!(addr.to_string(), "127.0.0.1:9001");
    }

    #[test]
    fn localhost_hostname_resolves_via_dns() {
        // Exercises the ToSocketAddrs fallback path (not just the IP
        // literal fast path) using a hostname every environment can
        // resolve, without depending on container DNS being present.
        let addr = resolve_peer_addr("localhost:9001");
        assert_eq!(addr.port(), 9001);
        assert!(addr.ip().is_loopback());
    }

    #[test]
    #[should_panic(expected = "failed to resolve peer address")]
    fn an_unresolvable_hostname_panics_after_the_retry_window() {
        resolve_peer_addr_with_timeout(
            "this-host-does-not-exist.invalid:9001",
            Duration::from_millis(100),
        );
    }

    // --- SPEC-discovery-and-chronicle.md's gap-closing task: real
    // chronicle wiring, end to end through `advance_one_tick` ---
    //
    // Everything below drives a real `RegionPopulation`/`RegionRuntime`
    // through real ticks and asserts on `population.event_log`'s actual
    // contents afterward — not a synthetic `chronicle::IndividualSnapshot`
    // built by hand (every unit test in `crates/chronicle` already does
    // that; the real gap this task closes is that nothing in the live
    // tick loop ever called `chronicle::detect_events` at all).

    /// A brain that always proposes the same fixed action regardless of
    /// what it senses — the same controlled-brain pattern
    /// `crates/simulation-core`'s own tests use (`AlwaysAct`), needed
    /// here too since `brain_tabular::TabularBrain` makes no reliable,
    /// deterministic promise about which action it picks on a given
    /// tick.
    struct AlwaysAct(motor::ActionKind);
    impl brain_api::Brain for AlwaysAct {
        fn decide(&mut self, _observation: &senses::Observation) -> motor::ActionIntent {
            motor::ActionIntent { kind: self.0 }
        }
        fn learn(&mut self, _experience: &brain_api::Experience) {}
        fn snapshot(&self) -> brain_api::BrainSnapshot {
            brain_api::BrainSnapshot {
                architecture: brain_api::BrainArchitecture::Random,
                payload: Vec::new(),
            }
        }
    }

    /// A held object comfortably over both of `simulation_core`'s
    /// hunting-qualification floors — same fixture shape
    /// `simulation-core`'s own tests use.
    fn qualifying_held_object() -> materials::MaterialProperties {
        materials::MaterialProperties::new(1.0, 1.0, 0.8, 0.9, 0.0, 1.0)
            .expect("fixed sample values are always valid")
    }

    /// Searches a range of seeds for a real `RegionRuntime` whose `food`
    /// grid placed `kind` at some real tile — the same search
    /// `crates/simulation-core`'s own tests use to get a deterministic,
    /// real (not fabricated) patch of a specific kind to test against.
    fn region_runtime_with_a_guaranteed_patch_of_kind(
        region_id: identifiers::RegionId,
        starting_seed: u64,
        kind: ecology::ResourceKind,
    ) -> (simulation_core::RegionRuntime, motor::LocalPosition) {
        for seed in starting_seed..starting_seed + 500 {
            let mut probe = simulation_core::RegionRuntime::generate(seed, region_id);
            for y in 0..geography::REGION_SIZE {
                for x in 0..geography::REGION_SIZE {
                    let (_, found) = probe.food.consume_at_with_kind(x, y, 0.0);
                    if found == Some(kind) {
                        let runtime = simulation_core::RegionRuntime::generate(seed, region_id);
                        return (runtime, motor::LocalPosition { x, y });
                    }
                }
            }
        }
        panic!(
            "no seed in range placed a {kind:?} patch — RegionRuntime::generate's defaults may \
             have changed"
        );
    }

    /// Builds a minimal, otherwise-empty `RegionPopulation` wrapping one
    /// real `RegionRuntime` and one controlled individual — a direct
    /// struct literal (not `bootstrap_with_config`) so the test can hold
    /// an `AlwaysAct` brain and a chosen starting position/held object
    /// instead of a real, non-deterministic `TabularBrain` founder.
    fn single_individual_population(
        region_id: identifiers::RegionId,
        runtime: simulation_core::RegionRuntime,
        individual: simulation_core::SimIndividual,
    ) -> RegionPopulation {
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);
        RegionPopulation {
            regions,
            individuals: vec![individual],
            last_completed_tick: None,
            pregnancies: HashMap::new(),
            genealogies: HashMap::new(),
            next_newborn_id: region_id.value() * 1_000_000 + NEWBORN_ID_BASE_OFFSET as u64,
            carrying_capacity: 1_000,
            world_seed: 1,
            death_ticks: HashMap::new(),
            event_log: chronicle::EventLog::new(chronicle::EventLogConfig::default()),
            harvest_tracker: chronicle::SustainableHarvestTracker::new(),
            era_window: chronicle::ResourceUsageWindow::with_default_capacity(),
            naming_window: chronicle::SelfNamingWindow::with_default_capacity(),
            milestones_recorded: MilestoneFlags::default(),
            leadership_window: chronicle::LeadershipWindow::with_default_capacity(),
            election: social::ElectionState::new(),
        }
    }

    /// Like [`single_individual_population`], but for the `Strike`/
    /// `PhysicalInteraction` tests below, which need *two* controlled
    /// individuals in the same region at once (both actions require
    /// seeing another individual — see `simulation_core::
    /// apply_tick_social_interactions`'s own doc comment).
    fn multi_individual_population(
        region_id: identifiers::RegionId,
        runtime: simulation_core::RegionRuntime,
        individuals: Vec<simulation_core::SimIndividual>,
    ) -> RegionPopulation {
        let mut regions = HashMap::new();
        regions.insert(region_id, runtime);
        RegionPopulation {
            regions,
            individuals,
            last_completed_tick: None,
            pregnancies: HashMap::new(),
            genealogies: HashMap::new(),
            next_newborn_id: region_id.value() * 1_000_000 + NEWBORN_ID_BASE_OFFSET as u64,
            carrying_capacity: 1_000,
            world_seed: 1,
            death_ticks: HashMap::new(),
            event_log: chronicle::EventLog::new(chronicle::EventLogConfig::default()),
            harvest_tracker: chronicle::SustainableHarvestTracker::new(),
            era_window: chronicle::ResourceUsageWindow::with_default_capacity(),
            naming_window: chronicle::SelfNamingWindow::with_default_capacity(),
            milestones_recorded: MilestoneFlags::default(),
            leadership_window: chronicle::LeadershipWindow::with_default_capacity(),
            election: social::ElectionState::new(),
        }
    }

    /// End-to-end proof (not a synthetic fixture) of this task's real
    /// gap-closing wiring: a `Strike` chosen by a real individual
    /// through a real `advance_one_tick` call against a real adjacent
    /// individual in the same `RegionPopulation` actually lands —
    /// real injury via `social::inflict_injury`, a real
    /// `InteractionHistory` record on both sides, and a real,
    /// non-zero `chronicle_snapshot().current_dynamics` afterward
    /// (replacing the permanent `InteractionCounts::default()` this
    /// task found at that exact call site).
    #[test]
    fn a_real_strike_against_a_real_adjacent_individual_lands_through_a_real_tick_and_feeds_real_chronicle_dynamics(
    ) {
        let region_id = identifiers::RegionId::new(1);
        let runtime = simulation_core::RegionRuntime::generate(1, region_id);
        let striker_position = motor::LocalPosition { x: 5, y: 5 };
        let target_position = motor::LocalPosition { x: 6, y: 5 };

        let striker = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            striker_position,
            biology::Traits::new(1.0, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Strike(motor::Direction::East))),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let target = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(2),
            region_id,
            target_position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Male),
            Box::new(AlwaysAct(motor::ActionKind::Rest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population =
            multi_individual_population(region_id, runtime, vec![striker, target]);

        population.advance_one_tick(1);

        let target_health = population.individuals[1].biology.health();
        assert!(
            target_health < 1.0,
            "a real Strike against a real adjacent target must do real health damage, got \
             health {target_health}"
        );
        assert_eq!(
            population.individuals[0].interaction_history().len(),
            1,
            "the striker must get a real InteractionHistory record"
        );
        assert_eq!(
            population.individuals[1].interaction_history().len(),
            1,
            "the target must get a real InteractionHistory record"
        );

        let snapshot = population.chronicle_snapshot(region_id);
        assert_eq!(
            snapshot.current_dynamics.total_interactions, 2,
            "chronicle_snapshot must count the real injury from both participants' histories, \
             not stay at the permanent InteractionCounts::default() zero this task found"
        );
        assert!(
            snapshot.current_dynamics.aggression_rate > 0.0,
            "a real injury with zero real resource transfers must show up as real aggression, \
             not a silent zero"
        );
    }

    /// End-to-end proof of the `PhysicalInteraction` half: two real,
    /// adjacent individuals who both choose `PhysicalInteraction`
    /// through a real `advance_one_tick` call actually trigger a real
    /// `social::transfer_resources` call between them, a real
    /// `InteractionHistory` record on both sides, and a real,
    /// cooperation-only `chronicle_snapshot().current_dynamics`.
    #[test]
    fn mutual_physical_interaction_through_a_real_tick_transfers_real_resources_and_feeds_real_chronicle_dynamics(
    ) {
        let region_id = identifiers::RegionId::new(1);
        let runtime = simulation_core::RegionRuntime::generate(1, region_id);
        let position_a = motor::LocalPosition { x: 5, y: 5 };
        let position_b = motor::LocalPosition { x: 6, y: 5 };

        let mut a = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position_a,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::PhysicalInteraction)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        a.biology
            .adjust_carried_resources(10.0)
            .expect("adjusting a living founder's carried resources always succeeds");
        let b = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(2),
            region_id,
            position_b,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Male),
            Box::new(AlwaysAct(motor::ActionKind::PhysicalInteraction)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = multi_individual_population(region_id, runtime, vec![a, b]);

        population.advance_one_tick(1);

        assert_eq!(population.individuals[0].biology.carried_resources(), 5.0);
        assert_eq!(population.individuals[1].biology.carried_resources(), 5.0);
        assert_eq!(population.individuals[0].interaction_history().len(), 1);
        assert_eq!(population.individuals[1].interaction_history().len(), 1);

        let snapshot = population.chronicle_snapshot(region_id);
        assert_eq!(
            snapshot.current_dynamics.total_interactions, 2,
            "chronicle_snapshot must count the real transfer from both participants' \
             histories, not stay at the permanent InteractionCounts::default() zero this \
             task found"
        );
        assert_eq!(
            snapshot.current_dynamics.cooperation_rate, 1.0,
            "a real resource transfer with zero real injuries must show up as pure \
             cooperation, not a silent zero"
        );
    }

    /// SPEC-energy-and-nutrition.md Success Criterion 5, end to end
    /// through a real tick: a real individual with real foraged surplus
    /// (`carried_resources`, the same field Task E4.1's real `Ingest`
    /// overflow deposits into) can, through a real `PhysicalInteraction`
    /// against a real starving neighbor (`energy_capacity` driven down
    /// near zero beforehand, simulating sustained prior hunger), measurably
    /// restore that neighbor's `energy_capacity` — the real mechanical
    /// proof that "would sharing have saved them" is no longer merely
    /// hypothetical. Unlike the pre-existing `mutual_physical_
    /// interaction_through_a_real_tick...` test above (where the
    /// receiver starts at a full, unneedy `energy_capacity`, so nothing
    /// is actually absorbed — see `apply_tick_social_interactions`'s own
    /// E4.2 comment for why that's the correct, conservation-respecting
    /// behavior, not a bug), this test's receiver has a real deficit to
    /// absorb into.
    #[test]
    fn a_real_starving_neighbor_is_measurably_saved_by_a_real_physical_interaction_through_a_real_tick(
    ) {
        let region_id = identifiers::RegionId::new(1);
        let runtime = simulation_core::RegionRuntime::generate(1, region_id);
        let position_a = motor::LocalPosition { x: 5, y: 5 };
        let position_b = motor::LocalPosition { x: 6, y: 5 };

        let mut giver = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position_a,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::PhysicalInteraction)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        // Real foraged surplus — the same quantity a real Ingest beyond
        // immediate need (Task E4.1) would have deposited.
        giver
            .biology
            .adjust_carried_resources(10.0)
            .expect("adjusting a living founder's carried resources always succeeds");

        let mut starving_neighbor = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(2),
            region_id,
            position_b,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Male),
            Box::new(AlwaysAct(motor::ActionKind::PhysicalInteraction)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        // A real, sustained-prior-hunger deficit: capacity driven down
        // close to zero, same as real sustained starvation would leave
        // it at the moment just before the fatal tick.
        starving_neighbor
            .biology
            .adjust_energy_capacity(-0.95)
            .expect("adjusting a living founder's energy_capacity always succeeds");
        let capacity_before = starving_neighbor.biology.energy_capacity();
        assert!(capacity_before < 0.1, "fixture must start genuinely near starvation");

        let mut population =
            multi_individual_population(region_id, runtime, vec![giver, starving_neighbor]);

        population.advance_one_tick(1);

        let capacity_after = population.individuals[1].biology.energy_capacity();
        assert!(
            capacity_after > capacity_before,
            "a real PhysicalInteraction with a real surplus-carrying neighbor must measurably \
             restore the starving individual's energy_capacity: before {capacity_before}, \
             after {capacity_after}"
        );
        assert!(
            population.individuals[1].biology.is_alive(),
            "the whole point: real sharing must be able to prevent a starvation death that \
             would otherwise have been reached"
        );
    }

    /// Same real-patch scan `simulation_core`'s own `apply_tick_
    /// imitation` tests use internally (not reachable from this crate,
    /// since it's private to that crate's test module) — reimplemented
    /// here against the same public `RegionRuntime`/`ForagingGrid`
    /// surface, for the identical reason: a real guaranteed food patch
    /// to `Ingest` from, not a synthetic reward.
    fn region_runtime_with_a_guaranteed_patch(
        region_id: identifiers::RegionId,
        starting_seed: u64,
        kind: ecology::ResourceKind,
    ) -> (simulation_core::RegionRuntime, motor::LocalPosition) {
        for seed in starting_seed..starting_seed + 500 {
            let mut probe = simulation_core::RegionRuntime::generate(seed, region_id);
            for y in 0..32 {
                for x in 0..32 {
                    let (_, found) = probe.food.consume_at_with_kind(x, y, 0.0);
                    if found == Some(kind) {
                        let runtime = simulation_core::RegionRuntime::generate(seed, region_id);
                        return (runtime, motor::LocalPosition { x, y });
                    }
                }
            }
        }
        panic!("no seed in range placed a {kind:?} patch in a real RegionRuntime");
    }

    /// End-to-end proof of the formal election wiring: a real,
    /// hunger-deficient individual `Ingest`-ing at a real guaranteed
    /// food patch through a real `advance_one_tick` call produces a
    /// real positive reward, a real nearby observer genuinely imitates
    /// it (`simulation_core::apply_tick_imitation`, already proven in
    /// isolation), and that real imitation event is fed into
    /// `population.election` and produces a real `social::
    /// ElectionOutcome::FirstElection` — which must land as a real
    /// `chronicle::Event::LeadershipChanged` in `population.event_log`,
    /// not merely update `population.election`'s own private state.
    #[test]
    fn a_real_first_imitation_event_through_a_real_tick_produces_a_real_election_and_event_log_entry(
    ) {
        let region_id = identifiers::RegionId::new(1);
        let (runtime, patch_position) = region_runtime_with_a_guaranteed_patch(
            region_id,
            1,
            ecology::ResourceKind::Vegetation,
        );
        let observer_position = if patch_position.x > 0 {
            motor::LocalPosition {
                x: patch_position.x - 1,
                y: patch_position.y,
            }
        } else {
            motor::LocalPosition {
                x: patch_position.x + 1,
                y: patch_position.y,
            }
        };

        let mut demonstrator = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            patch_position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Ingest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        // A fresh founder starts already satiated, leaving `Ingest`
        // nothing real to restore (clamped, zero delta, zero reward) —
        // same deficit the existing `apply_tick_imitation` tests in
        // `simulation-core` already set up for the identical reason.
        demonstrator
            .biology
            .adjust_hunger(0.5)
            .expect("a founder starts alive, so the first adjustment always succeeds");
        let observer = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(2),
            region_id,
            observer_position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Male),
            Box::new(AlwaysAct(motor::ActionKind::Rest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population =
            multi_individual_population(region_id, runtime, vec![demonstrator, observer]);
        assert_eq!(
            population.election.leader(),
            None,
            "a fresh population must start with no formally elected leader"
        );

        population.advance_one_tick(1);

        assert!(
            population.election.leader().is_some(),
            "a real adjacent, rewarded demonstration with a real nearby observer must \
             produce a real first election, not leave population.election untouched"
        );
        assert!(
            population.event_log.events().iter().any(|event| matches!(
                event,
                chronicle::Event::LeadershipChanged {
                    reason: chronicle::LeadershipChangeReason::FirstElection,
                    ..
                }
            )),
            "the real FirstElection outcome must land in population.event_log, not only \
             update population.election's own private state: {:?}",
            population.event_log.events()
        );
    }

    /// The real bar this task closes: a tool-assisted hunt actually
    /// produces `chronicle::Event::ToolAssistedHuntSucceeded` in
    /// `population.event_log` after a real `advance_one_tick` call —
    /// not a synthetic snapshot handed straight to
    /// `chronicle::detect_events`.
    #[test]
    fn a_real_tool_assisted_hunt_lands_in_the_event_log_after_a_real_tick() {
        let region_id = identifiers::RegionId::new(1);
        let (runtime, position) = region_runtime_with_a_guaranteed_patch_of_kind(
            region_id,
            1,
            ecology::ResourceKind::AnimalBiomass,
        );

        let individual = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Ingest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            Some(qualifying_held_object()),
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = single_individual_population(region_id, runtime, individual);

        population.advance_one_tick(1);

        assert!(
            population.event_log.events().contains(&chronicle::Event::ToolAssistedHuntSucceeded {
                individual: identifiers::IndividualId::new(1),
                tick: 1,
            }),
            "a real tool-assisted hunt must be recorded into the real EventLog after a real \
             tick, got: {:?}",
            population.event_log.events()
        );
    }

    /// SPEC-discovery-and-chronicle.md's checkpoint gap-closing task:
    /// proves `era_window` is actually fed a real fact by a real tick
    /// (not left at its fresh, never-updated default), and that the
    /// derived `chronicle_snapshot` a checkpoint would carry reflects
    /// it — plus the honest `naming_window` limitation documented on
    /// that field: with no live `communication` call site in this
    /// binary (unlike `social`, which is now wired — see
    /// `apply_tick_social_interactions`), the population label must stay
    /// at its default, not a fabricated self-chosen name.
    #[test]
    fn a_real_tool_assisted_hunt_feeds_the_era_window_and_the_checkpoint_snapshot_reflects_it() {
        let region_id = identifiers::RegionId::new(1);
        let (runtime, position) = region_runtime_with_a_guaranteed_patch_of_kind(
            region_id,
            1,
            ecology::ResourceKind::AnimalBiomass,
        );

        let individual = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Ingest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            Some(qualifying_held_object()),
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = single_individual_population(region_id, runtime, individual);

        population.advance_one_tick(1);

        assert_eq!(
            population.era_window.classify(),
            chronicle::Era::RegularToolUse,
            "a real tool-assisted hunt must feed era_window a real used_tool=true fact, \
             classifying the population as RegularToolUse rather than its fresh NoToolUse \
             default"
        );

        let snapshot = population.chronicle_snapshot(region_id);
        assert_eq!(snapshot.current_era, chronicle::Era::RegularToolUse);
        assert_eq!(
            snapshot.population_label,
            chronicle::PopulationLabel::Default(region_id),
            "naming_window is never fed real data (this binary has no live communication \
             call site yet — see that field's doc comment), so the population label must \
             stay at its default, not a fabricated self-chosen name"
        );
        assert!(
            snapshot
                .event_log
                .events()
                .contains(&chronicle::Event::ToolAssistedHuntSucceeded {
                    individual: identifiers::IndividualId::new(1),
                    tick: 1,
                }),
            "the checkpoint snapshot's event_log must be the same real log advance_one_tick \
             already populated, not a fresh empty one"
        );
    }

    /// Dedup policy proof: the same individual succeeding at the exact
    /// same kind of milestone again on a later tick must NOT add a
    /// second `ToolAssistedHuntSucceeded` entry — Success Criterion 3
    /// frames this as a population-level "first" milestone, and
    /// `MilestoneFlags` is the caller-side policy that enforces it (see
    /// `RegionPopulation::record_events`'s doc comment).
    #[test]
    fn a_second_tool_assisted_hunt_does_not_duplicate_the_milestone_event() {
        let region_id = identifiers::RegionId::new(1);
        let (runtime, position) = region_runtime_with_a_guaranteed_patch_of_kind(
            region_id,
            1,
            ecology::ResourceKind::AnimalBiomass,
        );

        let individual = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Ingest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            Some(qualifying_held_object()),
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = single_individual_population(region_id, runtime, individual);

        population.advance_one_tick(1);
        population.advance_one_tick(2);

        let occurrences = population
            .event_log
            .events()
            .iter()
            .filter(|e| matches!(e, chronicle::Event::ToolAssistedHuntSucceeded { .. }))
            .count();
        assert_eq!(
            occurrences, 1,
            "a repeated real milestone must be recorded only once, got: {:?}",
            population.event_log.events()
        );
    }

    /// Same real-tick-loop bar for `Event::ScavengedCarrion`: no held
    /// tool is needed at all (per Success Criterion 2's "scavenging a
    /// corpse never requires having killed it"), so this exercises a
    /// genuinely different code path than the tool-assisted-hunt test
    /// above.
    #[test]
    fn a_real_carrion_scavenge_lands_in_the_event_log_after_a_real_tick() {
        let region_id = identifiers::RegionId::new(1);
        let (runtime, position) = region_runtime_with_a_guaranteed_patch_of_kind(
            region_id,
            1,
            ecology::ResourceKind::Carrion,
        );

        let individual = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Ingest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = single_individual_population(region_id, runtime, individual);

        population.advance_one_tick(1);

        assert!(
            population
                .event_log
                .events()
                .contains(&chronicle::Event::ScavengedCarrion {
                    individual: identifiers::IndividualId::new(1),
                    tick: 1,
                }),
            "a real Carrion scavenge must be recorded into the real EventLog after a real tick, \
             got: {:?}",
            population.event_log.events()
        );
    }

    /// Real-tick-loop bar for `Event::CraftedObject`: a real `Manipulate`
    /// combine, dispatched through `advance_one_tick`'s own real
    /// `simulation_core::advance_individual_one_tick` call, must show up
    /// in the real event log.
    #[test]
    fn a_real_manipulate_combine_lands_in_the_event_log_after_a_real_tick() {
        let region_id = identifiers::RegionId::new(1);
        let mut runtime = simulation_core::RegionRuntime::generate(11, region_id);
        let position = simulation_core::first_passable_tile(&runtime.map);
        let on_tile = materials::MaterialProperties::new(2.0, 1.5, 0.9, 0.3, -0.2, 0.4)
            .expect("fixed sample values are always valid");
        runtime.raw_materials.place_at(position.x, position.y, on_tile);

        let individual = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Manipulate)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            Some(qualifying_held_object()),
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = single_individual_population(region_id, runtime, individual);

        population.advance_one_tick(1);

        assert!(
            population
                .event_log
                .events()
                .contains(&chronicle::Event::CraftedObject {
                    individual: identifiers::IndividualId::new(1),
                    tick: 1,
                }),
            "a real Manipulate combine must be recorded into the real EventLog after a real \
             tick, got: {:?}",
            population.event_log.events()
        );
    }

    /// Real-tick-loop bar for SPEC-thermal-and-shelter.md Task T2.3: a
    /// real `Manipulate` by an individual holding a qualifying
    /// fire-starting tool, standing on a tile with a real
    /// `ecology::ResourceKind::Wood` patch, dispatched through
    /// `advance_one_tick`'s own real
    /// `simulation_core::advance_individual_one_tick` call, must leave a
    /// real, queryable `ecology::FireGrid` entry behind in the actual
    /// `RegionPopulation` this binary runs — not just in
    /// `simulation-core`'s own isolated tests.
    #[test]
    fn a_real_manipulate_with_a_qualifying_tool_on_a_real_wood_patch_ignites_a_real_fire_through_a_real_tick(
    ) {
        let region_id = identifiers::RegionId::new(1);
        let (runtime, position) =
            region_runtime_with_a_guaranteed_patch_of_kind(region_id, 1, ecology::ResourceKind::Wood);

        let individual = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position,
            biology::Traits::new(0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 100_000.0, 0.5),
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Manipulate)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            Some(qualifying_held_object()),
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = single_individual_population(region_id, runtime, individual);

        population.advance_one_tick(1);

        let fire_fuel = population
            .regions
            .get(&region_id)
            .unwrap()
            .fire
            .remaining_fuel_at(position.x, position.y);
        assert!(
            matches!(fire_fuel, Some(fuel) if fuel > 0.0),
            "a real Manipulate with a qualifying tool on a real Wood patch, driven through this \
             binary's own real advance_one_tick, must leave a real lit FireGrid entry behind, \
             got {fire_fuel:?}"
        );
    }

    /// Reproduces the same category of real gap
    /// `advance_one_tick_regenerates_partially_depleted_food` already
    /// found for `ForagingGrid::regenerate_all`: nothing in this
    /// binary's tick loop drove `ecology::FireGrid::advance_all`
    /// either, so a real lit fire would never consume fuel or ever
    /// extinguish, no matter how many real ticks passed.
    #[test]
    fn advance_one_tick_advances_real_fire_fuel_consumption_each_tick() {
        let region_id = identifiers::RegionId::new(1);
        let mut population = RegionPopulation::bootstrap(1, 1);
        let region = population.regions.get_mut(&region_id).unwrap();
        let position = simulation_core::first_passable_tile(&region.map);
        assert!(
            region.fire.ignite_at(position.x, position.y, 1.0),
            "test setup: igniting a fresh fire at an unlit real tile must succeed"
        );

        population.advance_one_tick(1);

        let region = population.regions.get(&region_id).unwrap();
        let remaining = region
            .fire
            .remaining_fuel_at(position.x, position.y)
            .expect(
                "the fire must still be lit after exactly one real tick of \
                 FireConfig::default()'s fuel_consumption_per_tick",
            );
        assert!(
            remaining < 1.0,
            "a real tick must have actually consumed real fuel via FireGrid::advance_all, got \
             remaining={remaining}"
        );
    }

    /// Real-tick-loop bar for `Event::IndividualDied`: a founder whose
    /// age is driven past its own inherited `lifespan_ticks` via the
    /// real tick loop's own `advance_age` call must produce a real
    /// `DeathCause::OldAge` event in the log on the exact tick death is
    /// first noticed — proving `detect_events` is actually wired to
    /// `self.death_ticks` (populated by `prune_dead_individuals`), not
    /// just reachable in isolation.
    #[test]
    fn a_real_old_age_death_lands_in_the_event_log_after_a_real_tick() {
        let region_id = identifiers::RegionId::new(1);
        let runtime = simulation_core::RegionRuntime::generate(11, region_id);
        let position = simulation_core::first_passable_tile(&runtime.map);
        let lifespan_ticks = 3.0;

        // `Traits::new` clamps `lifespan_ticks` to
        // `LifespanRange::default()` (20,000..=100,000 ticks) — far too
        // long to age past within this test's tick budget.
        // `with_lifespan_range` with a custom, tiny range is the real,
        // documented way to get a short-lived individual for a test
        // (see `crates/biology/src/traits.rs`'s own
        // `a_custom_lifespan_range_actually_changes_the_clamp_bounds`
        // test), not a backdoor.
        let traits = biology::Traits::with_lifespan_range(
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            0.5,
            lifespan_ticks,
            0.5,
            &biology::LifespanRange {
                min_ticks: lifespan_ticks,
                max_ticks: lifespan_ticks,
            },
        );
        let individual = simulation_core::SimIndividual::new(
            identifiers::IndividualId::new(1),
            region_id,
            position,
            traits,
            biology::BiologicalState::founder(biology::Sex::Female),
            Box::new(AlwaysAct(motor::ActionKind::Rest)),
            None,
            memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
            None,
            social::InteractionHistory::new(social::InteractionHistoryConfig::default()),
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        );
        let mut population = single_individual_population(region_id, runtime, individual);

        let mut died_at = None;
        for tick in 1..=10u64 {
            population.advance_one_tick(tick);
            if !population.individuals[0].biology.is_alive() && died_at.is_none() {
                died_at = Some(tick);
            }
        }
        let died_at = died_at.expect("a lifespan of 3.0 ticks must cause death within 10 ticks");

        assert!(
            population
                .event_log
                .events()
                .contains(&chronicle::Event::IndividualDied {
                    individual: identifiers::IndividualId::new(1),
                    cause: chronicle::DeathCause::OldAge,
                    tick: died_at,
                }),
            "a real old-age death must be recorded with DeathCause::OldAge at the real tick it \
             was first noticed dead, got: {:?}",
            population.event_log.events()
        );
    }

    // verify_local_checkpoint_or_die, exercised against real files on
    // disk — this is the actual production startup path, not a mock.

    use super::verify_local_checkpoint_or_die;
    use persistence::{Checkpoint, GlobalManifest, RegionCheckpointRef};

    fn write_checkpoint_and_manifest(
        dir: &tempfile::TempDir,
        name_suffix: &str,
        region_id: u64,
        tick: u64,
    ) -> (String, String) {
        let checkpoint = Checkpoint::new(
            identifiers::CheckpointId::new(region_id),
            identifiers::WorldId::new(1),
            tick,
            vec![4, 5, 6],
        );
        let checkpoint_path = dir.path().join(format!("checkpoint-{name_suffix}.bin"));
        std::fs::write(&checkpoint_path, checkpoint.to_bytes()).unwrap();

        let mut manifest = GlobalManifest::new(
            identifiers::WorldId::new(1),
            tick,
            [region_id].into_iter().collect(),
        );
        manifest.record(
            region_id,
            RegionCheckpointRef {
                checkpoint_id: checkpoint.checkpoint_id,
                checksum: persistence::content_checksum(&checkpoint.to_bytes()),
            },
        );
        let manifest_path = dir.path().join(format!("manifest-{name_suffix}.bin"));
        std::fs::write(&manifest_path, postcard::to_allocvec(&manifest).unwrap()).unwrap();

        (
            checkpoint_path.to_str().unwrap().to_string(),
            manifest_path.to_str().unwrap().to_string(),
        )
    }

    #[test]
    fn a_node_with_no_checkpoint_or_manifest_paths_starts_fine() {
        // Neither flag was passed — a genuinely fresh node. Must not panic.
        verify_local_checkpoint_or_die(1, &None, &None);
    }

    #[test]
    fn a_matching_checkpoint_and_manifest_on_real_disk_files_verifies_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let (checkpoint_path, manifest_path) = write_checkpoint_and_manifest(&dir, "a", 3, 9);
        verify_local_checkpoint_or_die(3, &Some(checkpoint_path), &Some(manifest_path));
    }

    #[test]
    #[should_panic(expected = "disagrees with the manifest")]
    fn a_checkpoint_disagreeing_with_the_manifest_panics_instead_of_starting() {
        let dir = tempfile::tempdir().unwrap();
        // Checkpoint recorded at tick 5, but pair it with a manifest for
        // a *different* tick (10) for the same region — simulating a
        // node that loaded a stale backup relative to the cluster's
        // manifest.
        let (checkpoint_path, _) = write_checkpoint_and_manifest(&dir, "stale", 3, 5);
        let (_, manifest_path) = write_checkpoint_and_manifest(&dir, "current", 3, 10);
        verify_local_checkpoint_or_die(3, &Some(checkpoint_path), &Some(manifest_path));
    }

    #[test]
    #[should_panic(expected = "failed to read checkpoint")]
    fn a_checkpoint_path_that_does_not_exist_panics_rather_than_silently_starting_fresh() {
        verify_local_checkpoint_or_die(1, &Some("/nonexistent/checkpoint.bin".to_string()), &None);
    }
}
