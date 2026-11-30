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
//! reachable by `genesis-cli` over the network. Each region acks every
//! tick immediately (there is no biology/simulation workload in Phase A
//! to wait on), which is enough to prove the distributed tick barrier,
//! consensus, and persistence actually work across real processes.

use consensus::{run_pump, GenesisNetworkFactory, GenesisStorage, NetworkShared};
use identifiers::{IncarnationId, NodeId, WorldId};
use openraft::storage::Adaptor;
use openraft::{BasicNode, Config, Raft};
use platforms_linux::UdpTransport;
use std::collections::BTreeMap;
use std::net::{SocketAddr, ToSocketAddrs};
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

#[tokio::main]
async fn main() {
    let args = parse_args();
    let node_id = NodeId::new(args.node_id);

    verify_local_checkpoint_or_die(args.node_id, &args.checkpoint_path, &args.manifest_path);

    let mut udp = UdpTransport::bind(args.bind).expect("failed to bind UDP socket");
    for (peer_id, addr_spec) in &args.peers {
        udp.register_peer(NodeId::new(*peer_id), resolve_peer_addr(addr_spec));
    }
    println!(
        "region-node {} listening on {}",
        args.node_id,
        udp.local_addr()
    );

    let channel = ReliableChannel::new(
        node_id,
        udp,
        WorldId::new(1),
        IncarnationId::new(1),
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

    if args.bootstrap {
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
        if last_logged_tick != Some(state.authorized_tick) {
            println!(
                "region-node {}: lifecycle={:?} authorized_tick={}",
                args.node_id, state.lifecycle, state.authorized_tick
            );
            last_logged_tick = Some(state.authorized_tick);
            emit_telemetry(
                &mut *telemetry_sink,
                state.world_id,
                state.lifecycle,
                state.authorized_tick,
            );
        }
        // Scoping note (found by this binary's own OS-process smoke
        // test, not caught by the in-process simulated-network suites):
        // openraft's `client_write` does NOT auto-forward to the leader
        // — a follower calling it on its own local `Raft` handle always
        // fails with a ForwardToLeader error. There is no command-
        // forwarding RPC in this build yet, so only the leader process
        // can submit any `AckTick`. Since Phase A has no real per-region
        // simulation workload to gate on, the leader acks on behalf of
        // every required region as soon as it observes the tick is
        // authorized — the command still carries each region's real id,
        // it's only the *submission* that's centralized. Once Phase B
        // adds real regional workload, each region's own process will
        // need to submit its own ack, which requires building that
        // forwarding path — tracked as an open item, not silently
        // papered over.
        let is_leader = raft.metrics().borrow().current_leader == Some(args.node_id);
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

    let _ = shutdown_tx.send(());
    let _ = pump.await;
}

#[cfg(test)]
mod tests {
    use super::{
        build_telemetry_sink, emit_telemetry, mqtt_sink_config, resolve_peer_addr,
        resolve_peer_addr_with_timeout,
    };
    use std::time::Duration;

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
