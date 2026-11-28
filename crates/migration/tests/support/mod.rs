//! Minimal single-cluster Raft test harness for migration's own
//! integration tests. Copied and trimmed from
//! `world-clock/tests/support/mod.rs` (that module's own doc comment
//! explains why this pattern is duplicated per test binary rather than
//! shared as a library: it's compiled fresh into whichever binary
//! declares `mod support;`). Migration doesn't need learners or
//! multi-voter elections — its own correctness property is about the
//! transfer/FSM layer, not Raft election itself (already covered by
//! `consensus`'s and `world-clock`'s own tests), so this only brings up
//! a single self-electing voter per "node" in the scenario.

#![allow(dead_code)]

use consensus::{run_pump, GenesisNetworkFactory, GenesisStorage, ManagementState, NetworkShared};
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
pub type TypeConfig = consensus::TypeConfig;

pub struct TestNode {
    pub id: NodeId,
    pub raft: Raft<TypeConfig>,
    pub storage: GenesisStorage,
    _shutdown: oneshot::Sender<()>,
}

impl TestNode {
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
        max_retries: 50,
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
    let storage = GenesisStorage::new_in_memory();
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
        _shutdown: shutdown_tx,
    }
}

/// Spawns a single self-electing one-voter Raft "cluster" at `id`.
/// Migration's own tests use one of these per simulated node in the
/// scenario (source region, destination region) — each is its own
/// trivially-electing cluster, standing in for "the replicated
/// management state as observed by this node," not a multi-node
/// consensus test (that's `consensus`'s and `world-clock`'s job).
pub async fn single_node_cluster(id: NodeId, net: &Arc<Mutex<SimulatedNetwork>>) -> TestNode {
    let node = spawn_node(id, net).await;
    let mut members = BTreeMap::new();
    members.insert(id, BasicNode::default());
    node.raft
        .initialize(members)
        .await
        .expect("single-node initialize should succeed");
    wait_for_leader(std::slice::from_ref(&node), Duration::from_secs(5))
        .await
        .expect("a single voter must elect itself");
    node
}

pub async fn wait_for_leader(nodes: &[TestNode], timeout: Duration) -> Option<NodeId> {
    tokio::time::timeout(timeout, async {
        loop {
            for node in nodes {
                let metrics = node.raft.metrics().borrow().clone();
                if let Some(leader) = metrics.current_leader {
                    return leader;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .ok()
}
