//! Shared multi-node Raft test harness, reused by `tick_barrier.rs`,
//! `lifecycle.rs`, and `multi_region_tick_sync.rs`. Mirrors the pattern
//! established by `consensus`'s own A3.4 integration test, extended with
//! a `storage` handle on each node so tests can inspect `ManagementState`
//! (`authorized_tick`, `lifecycle`, etc.) directly rather than only
//! through Raft metrics. Lives under `tests/support/mod.rs` (not
//! `tests/support.rs`) so cargo treats it as a shared module, not its own
//! test binary.
//!
//! This module is compiled fresh into every test binary that declares
//! `mod support;`, so any one binary only using a subset of these helpers
//! is expected, not a real dead-code issue — hence the blanket allow.

#![allow(dead_code)]

use consensus::{
    run_pump, GenesisNetworkFactory, GenesisStorage, ManagementState, NetworkShared, TypeConfig,
};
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

pub type NodeId = u64;

pub struct TestNode {
    pub id: NodeId,
    pub raft: Raft<TypeConfig>,
    pub storage: GenesisStorage,
    shutdown: Option<oneshot::Sender<()>>,
}

impl TestNode {
    /// Simulates a crash: stops this node's network pump, so it can
    /// neither send nor receive any further RPCs.
    pub fn crash(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }

    pub fn is_crashed(&self) -> bool {
        self.shutdown.is_none()
    }

    pub fn management_state(&self) -> ManagementState {
        self.storage.management_state()
    }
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

/// Fast timeouts so tests don't take real minutes — a test-speed knob
/// only, not a claim about production election timing.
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

pub fn new_network(seed: u64) -> Arc<Mutex<SimulatedNetwork>> {
    Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        seed,
    )))
}

pub async fn spawn_node(id: NodeId, net: &Arc<Mutex<SimulatedNetwork>>) -> TestNode {
    spawn_node_with_storage(id, net, GenesisStorage::new_in_memory()).await
}

/// Like `spawn_node`, but with caller-supplied storage — used by the
/// A5.7 capstone demo to back nodes with real `GenesisStorage::
/// open_durable` files, so a node can be "stopped" (crashed, process
/// dropped) and later "restarted" by reopening the same path, or
/// "replaced with blank hardware" by opening a fresh empty path.
pub async fn spawn_node_with_storage(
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
    tokio::spawn(run_pump(shared, shutdown_rx));

    TestNode {
        id,
        raft,
        storage,
        shutdown: Some(shutdown_tx),
    }
}

/// Spawns `voter_count` nodes (ids `1..=voter_count`) and initializes
/// Raft membership over all of them. Returns the nodes with the cluster
/// already electing a leader.
pub async fn build_cluster(net: &Arc<Mutex<SimulatedNetwork>>, voter_count: u64) -> Vec<TestNode> {
    let mut nodes = Vec::new();
    for id in 1..=voter_count {
        nodes.push(spawn_node(id, net).await);
    }
    let mut members = BTreeMap::new();
    for id in 1..=voter_count {
        members.insert(id, BasicNode::default());
    }
    nodes[0]
        .raft
        .initialize(members)
        .await
        .expect("initialize should succeed");
    nodes
}

/// Spawns `voter_count` voting nodes (ids `1..=voter_count`) plus
/// `learner_ids.len()` non-voting learners (the given ids), initializes
/// Raft over the voters, waits for an initial election, then adds each
/// learner via `add_learner`. Mirrors Genesis's real 5-voter + 1-learner
/// shape (SPEC-infrastructure.md §9.1) — every node still hosts a region
/// and participates in the tick barrier regardless of voter status.
pub async fn build_cluster_with_learners(
    net: &Arc<Mutex<SimulatedNetwork>>,
    voter_count: u64,
    learner_ids: &[NodeId],
) -> Vec<TestNode> {
    let mut nodes = build_cluster(net, voter_count).await;
    for &learner_id in learner_ids {
        nodes.push(spawn_node(learner_id, net).await);
    }
    let leader_id = wait_for_leader(&nodes[..voter_count as usize], Duration::from_secs(5))
        .await
        .expect("voter election must succeed before adding learners");
    let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
    for &learner_id in learner_ids {
        // The initial `initialize()` membership entry can still be
        // reported "in progress" by openraft for a brief moment even
        // after a leader is known (electing a leader and fully
        // committing the membership change are not the same instant).
        // Retry rather than race it.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            match leader
                .raft
                .add_learner(learner_id, BasicNode::default(), true)
                .await
            {
                Ok(_) => break,
                Err(e) if tokio::time::Instant::now() < deadline => {
                    let _ = e; // transient (e.g. ChangeMembershipError::InProgress); retry
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(e) => panic!("adding a learner must succeed: {e}"),
            }
        }
    }
    nodes
}

pub async fn wait_for_leader_excluding(
    nodes: &[TestNode],
    excluding: &[NodeId],
    timeout: Duration,
) -> Option<NodeId> {
    tokio::time::timeout(timeout, async {
        loop {
            for node in nodes {
                if node.is_crashed() {
                    continue;
                }
                let metrics = node.raft.metrics().borrow().clone();
                if let Some(leader) = metrics.current_leader {
                    if excluding.contains(&leader) {
                        continue;
                    }
                    let all_agree = nodes.iter().all(|n| {
                        n.is_crashed() || n.raft.metrics().borrow().current_leader == Some(leader)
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

pub async fn wait_for_leader(nodes: &[TestNode], timeout: Duration) -> Option<NodeId> {
    wait_for_leader_excluding(nodes, &[], timeout).await
}

/// Polls `condition` every 5ms until it's true or `timeout` elapses.
/// Shared by `wait_for_tick`/`wait_for_lifecycle`/
/// `wait_for_pending_ack_count` below, which only differ in which part
/// of `ManagementState` they're waiting to converge — see
/// `wait_for_tick`'s doc comment for why polling (rather than reading
/// once) is required at all.
async fn poll_until(timeout: Duration, condition: impl Fn() -> bool) -> bool {
    tokio::time::timeout(timeout, async {
        loop {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok()
}

/// Polls `node`'s locally-applied state until `authorized_tick` reaches
/// `tick` or `timeout` elapses. A leader's `client_write` returning
/// success only means *the leader* has committed the entry — followers
/// (and learners) apply replicated entries to their local state machine
/// asynchronously, so reading a follower's state immediately after a
/// leader-side write can observe stale data. This is normal eventual
/// consistency, not a bug; tests must wait for it explicitly.
pub async fn wait_for_tick(node: &TestNode, tick: u64, timeout: Duration) -> bool {
    poll_until(timeout, || node.management_state().authorized_tick == tick).await
}

pub async fn wait_for_lifecycle(
    node: &TestNode,
    lifecycle: consensus::LifecycleState,
    timeout: Duration,
) -> bool {
    poll_until(timeout, || node.management_state().lifecycle == lifecycle).await
}

/// Polls `node` until its `pending_tick_acks` reaches exactly `count`
/// entries or `timeout` elapses (same replication-lag rationale as
/// `wait_for_tick`).
pub async fn wait_for_pending_ack_count(node: &TestNode, count: usize, timeout: Duration) -> bool {
    poll_until(timeout, || {
        node.management_state().pending_tick_acks.len() == count
    })
    .await
}

/// Issues `command` against whichever node is currently leader. Follower
/// -> leader request *forwarding* isn't implemented yet (no task in A4
/// covers it), so tests drive writes directly against the leader — an
/// explicit, documented simplification, not an oversight.
pub async fn client_write_via_leader(
    nodes: &[TestNode],
    command: consensus::ManagementCommand,
) -> Result<consensus::ManagementResponse, String> {
    let leader_id = wait_for_leader(nodes, Duration::from_secs(5))
        .await
        .ok_or("no leader elected")?;
    let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
    leader
        .raft
        .client_write::<tokio::sync::oneshot::error::RecvError>(command)
        .await
        .map(|resp| resp.data)
        .map_err(|e| e.to_string())
}
