//! Regression test for a reported slow/hanging convergence after a node
//! crashes and later rejoins a cluster *with its prior persisted storage
//! intact* (not wiped) while the rest of the cluster has moved on to a
//! much higher term.
//!
//! Root cause, found by investigation (not the original hypothesis):
//! it was **not** openraft's documented "resume directly as Leader of
//! the last committed term on restart" behavior — a rejoining node here
//! reliably resumes as `Follower` and converges within tens of
//! milliseconds (see the test below), with no special handling needed.
//!
//! The real cause lived in `transport::ReliableChannel`:
//! `pending_outbound` was keyed by `(destination, message_id)` with a
//! *fresh, unique* `message_id` per RPC attempt (see
//! `consensus::NetworkShared`'s correlation-id counter), and nothing
//! ever removed an entry except receiving its ack. Against a
//! destination that never acks — crashed, partitioned, or simply gone —
//! every single heartbeat/replication attempt sent to it for as long as
//! it remained a known cluster member added a *permanent* entry,
//! retried forever on every tick. The longer a peer stayed unreachable,
//! the more these accumulated, and the more work every `advance()` call
//! did — exactly the "sat out longer, takes longer to reconcile"
//! symptom originally reported, except the mechanism was a transport-
//! layer resource leak degrading the sender, not a consensus
//! convergence problem on the rejoining side. Fixed in
//! `transport::reliable` by giving up on (and removing) a pending send
//! after `ReliableChannelConfig::max_retries` attempts — closing
//! "message expiry," a requirement `SPEC-infrastructure.md` §8.4 always
//! named but A2.5 never actually implemented.
//!
//! A second, unrelated harness bug was found and fixed along the way:
//! the original `TestNode::crash()` pattern (here and in
//! `world-clock`'s shared test support) only stopped the custom network
//! pump task, never the Raft core task itself (`Raft::new` spawns its
//! own task independently). Reusing a "crashed" node's storage for a
//! new `Raft` instance while the old core was still alive left two
//! cores contending over the same `Mutex`-guarded storage — a test-only
//! hazard with no real-world analog (an actual process crash or ESP32
//! reboot terminates everything at once), but one that would have made
//! any attempt to reproduce this scenario unreliable. `crash()` below
//! calls `Raft::shutdown()` to close that gap.

use consensus::{GenesisNetworkFactory, GenesisStorage, NetworkShared};
use identifiers::{IncarnationId, NodeId as GenesisNodeId, WorldId};
use openraft::storage::Adaptor;
use openraft::{BasicNode, Config, Raft};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;
use transport::{
    ReliableChannel, ReliableChannelConfig, SimulatedNetwork, SimulatedNetworkConfig,
    SimulatedTransport,
};

type NodeId = u64;

struct TestNode {
    id: NodeId,
    raft: Raft<consensus::TypeConfig>,
    storage: GenesisStorage,
    shutdown: Option<oneshot::Sender<()>>,
}

fn channel_config() -> ReliableChannelConfig {
    ReliableChannelConfig {
        max_fragment_size: 1024,
        retry_interval_ticks: 2,
        inbound_queue_capacity: 64,
        dedup_cache_capacity: 512,
        max_retries: 20,
    }
}

fn raft_config() -> Arc<Config> {
    Arc::new(
        Config {
            heartbeat_interval: 20,
            election_timeout_min: 60,
            election_timeout_max: 120,
            ..Default::default()
        }
        .validate()
        .expect("test config must be valid"),
    )
}

async fn spawn_node_with_storage(
    id: NodeId,
    net: &Arc<Mutex<SimulatedNetwork>>,
    storage: GenesisStorage,
) -> TestNode {
    let transport = SimulatedTransport::new(GenesisNodeId::new(id), net.clone());
    let channel = ReliableChannel::new(
        GenesisNodeId::new(id),
        transport,
        WorldId::new(1),
        IncarnationId::new(1),
        channel_config(),
    );
    let shared = NetworkShared::new(channel);
    let factory = GenesisNetworkFactory::new(shared.clone());
    let (log_store, state_machine) = Adaptor::new(storage.clone());
    let raft = Raft::new(id, raft_config(), factory, log_store, state_machine)
        .await
        .expect("raft construction should not fail");
    shared.attach_local_raft(raft.clone());

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    tokio::spawn(consensus::run_pump(shared, shutdown_rx));

    TestNode {
        id,
        raft,
        storage,
        shutdown: Some(shutdown_tx),
    }
}

async fn spawn_node(id: NodeId, net: &Arc<Mutex<SimulatedNetwork>>) -> TestNode {
    spawn_node_with_storage(id, net, GenesisStorage::new_in_memory()).await
}

/// Simulates a crash thoroughly enough to safely reuse this node's
/// storage afterward — see the module doc's second finding for why
/// stopping only the network pump isn't enough.
async fn crash(node: &mut TestNode) {
    if let Some(tx) = node.shutdown.take() {
        let _ = tx.send(());
    }
    let _ = node.raft.shutdown().await;
}

async fn wait_for_leader_excluding(
    nodes: &[TestNode],
    excluding: &[NodeId],
    timeout: Duration,
) -> Option<NodeId> {
    tokio::time::timeout(timeout, async {
        loop {
            for node in nodes {
                if node.shutdown.is_none() {
                    continue;
                }
                let metrics = node.raft.metrics().borrow().clone();
                if let Some(leader) = metrics.current_leader {
                    if excluding.contains(&leader) {
                        continue;
                    }
                    let all_agree = nodes.iter().all(|n| {
                        n.shutdown.is_none()
                            || n.raft.metrics().borrow().current_leader == Some(leader)
                    });
                    if all_agree {
                        return leader;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .ok()
}

async fn wait_for_leader(nodes: &[TestNode], timeout: Duration) -> Option<NodeId> {
    wait_for_leader_excluding(nodes, &[], timeout).await
}

/// Polls `node`'s own view of `current_leader` until it matches
/// `expected_leader`, returning how long that took, or `None` on timeout.
async fn wait_for_node_to_recognize_leader(
    node: &TestNode,
    expected_leader: NodeId,
    timeout: Duration,
) -> Option<Duration> {
    let start = tokio::time::Instant::now();
    tokio::time::timeout(timeout, async {
        loop {
            if node.raft.metrics().borrow().current_leader == Some(expected_leader) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .ok()?;
    Some(start.elapsed())
}

/// Builds a 5-voter cluster, crashes the leader (keeping its storage so
/// it can be "rejoined" later), then crashes *one more* leader among the
/// 4 survivors — advancing the term by at least two elections beyond
/// what the first crashed node ever knew, while the remaining 3 nodes
/// (exactly quorum) keep the cluster alive. Reproduces "sat out several
/// elections," not just one.
async fn build_cluster_then_crash_leader_and_advance_term(
    seed: u64,
) -> (
    Vec<TestNode>,
    GenesisStorage,
    NodeId,
    NodeId,
    Arc<Mutex<SimulatedNetwork>>,
) {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        seed,
    )));

    let mut nodes = Vec::new();
    for id in 1..=5u64 {
        nodes.push(spawn_node(id, &net).await);
    }
    let mut members = BTreeMap::new();
    for id in 1..=5u64 {
        members.insert(id, BasicNode::default());
    }
    nodes[0].raft.initialize(members).await.unwrap();

    let stale_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("initial election must succeed");
    let stale_index = nodes.iter().position(|n| n.id == stale_id).unwrap();
    let stale_storage = nodes[stale_index].storage.clone();
    crash(&mut nodes[stale_index]).await;

    let second_leader = wait_for_leader_excluding(&nodes, &[stale_id], Duration::from_secs(10))
        .await
        .expect("the 4 survivors must elect a replacement leader");
    let second_index = nodes.iter().position(|n| n.id == second_leader).unwrap();
    crash(&mut nodes[second_index]).await;

    let final_leader =
        wait_for_leader_excluding(&nodes, &[stale_id, second_leader], Duration::from_secs(10))
            .await
            .expect("the remaining 3 (exactly quorum) must elect a third leader");

    (nodes, stale_storage, stale_id, final_leader, net)
}

/// The permanent regression test. A node that crashes and rejoins with
/// its prior (non-wiped) storage intact — no special pre-processing,
/// just a plain restart over the same storage — converges to recognize
/// the cluster's real, current leader within a small bounded multiple
/// of the election timeout, every time. Run across multiple seeds so
/// this isn't a single lucky pass.
#[tokio::test]
async fn a_rejoining_node_with_stale_storage_converges_quickly_and_reliably() {
    // election_timeout_max is 120ms in this test's Config; 2s is a very
    // generous multiple (~16x) that would comfortably catch "still
    // basically hanging," while being nowhere near tight enough to be
    // flaky on a loaded CI machine.
    const CONVERGENCE_BOUND: Duration = Duration::from_secs(2);

    for seed in 0..5u64 {
        let (nodes, stale_storage, stale_id, final_leader, net) =
            build_cluster_then_crash_leader_and_advance_term(300 + seed).await;
        drop(nodes);

        let rejoined = spawn_node_with_storage(stale_id, &net, stale_storage).await;
        let elapsed =
            wait_for_node_to_recognize_leader(&rejoined, final_leader, CONVERGENCE_BOUND).await;
        assert!(
            elapsed.is_some(),
            "seed {seed}: node {stale_id} must recognize the cluster's real leader \
             ({final_leader}) within {CONVERGENCE_BOUND:?} after rejoining with stale \
             storage, but it never did"
        );
        assert_eq!(
            rejoined.raft.metrics().borrow().state,
            openraft::ServerState::Follower,
            "seed {seed}: a node rejoining with stale, not-reset storage must settle as a \
             Follower of the real cluster, not get stuck believing it's still Leader"
        );
    }
}
