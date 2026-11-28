//! A3.4: multi-node leader election integration test. Six nodes (five
//! voting + one non-voting/learner), all communicating over the real
//! `ReliableChannel` + `SimulatedNetwork` stack from `transport`, not raw
//! in-process shortcuts — this is the same code path that will eventually
//! run over real UDP/ESP-NOW.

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
    // Fast timeouts so the test doesn't take real minutes: this is purely
    // a test-speed knob, not a claim about production election timing.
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

async fn spawn_node(id: NodeId, net: &Arc<Mutex<SimulatedNetwork>>) -> TestNode {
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
    let (log_store, state_machine) = Adaptor::new(storage);
    let raft = Raft::new(id, raft_config(), factory, log_store, state_machine)
        .await
        .expect("raft construction should not fail");
    shared.attach_local_raft(raft.clone());

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    tokio::spawn(consensus::run_pump(shared, shutdown_rx));

    TestNode {
        id,
        raft,
        shutdown: Some(shutdown_tx),
    }
}

/// Simulates a crash: the node's pump task stops servicing the network,
/// so it can neither send nor receive any further RPCs. Indistinguishable
/// from a crash to the rest of the cluster.
fn crash(node: &mut TestNode) {
    if let Some(tx) = node.shutdown.take() {
        let _ = tx.send(());
    }
}

/// Waits until every live node agrees on a leader other than any id in
/// `excluding` (used after a crash, so a not-yet-timed-out stale
/// `current_leader` pointing at the dead node doesn't satisfy the wait).
async fn wait_for_leader_excluding(
    nodes: &[TestNode],
    excluding: &[NodeId],
    timeout: Duration,
) -> Option<NodeId> {
    tokio::time::timeout(timeout, async {
        loop {
            for node in nodes {
                if node.shutdown.is_none() {
                    continue; // crashed, skip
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

#[tokio::test]
async fn five_voters_elect_exactly_one_leader() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        42,
    )));

    let mut nodes = Vec::new();
    for id in 1..=5u64 {
        nodes.push(spawn_node(id, &net).await);
    }

    let mut members = BTreeMap::new();
    for id in 1..=5u64 {
        members.insert(id, BasicNode::default());
    }
    nodes[0]
        .raft
        .initialize(members)
        .await
        .expect("initialize should succeed");

    let leader = wait_for_leader(&nodes, Duration::from_secs(5)).await;
    assert!(leader.is_some(), "the 5-voter cluster must elect a leader");
    assert!(
        (1..=5).contains(&leader.unwrap()),
        "the elected leader must be one of the 5 voters"
    );
}

#[tokio::test]
async fn killing_the_leader_triggers_a_new_election_without_duplicate_terms() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        7,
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

    let first_leader = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("initial election must succeed");
    let first_term = nodes
        .iter()
        .find(|n| n.id == first_leader)
        .unwrap()
        .raft
        .metrics()
        .borrow()
        .current_term;

    let leader_index = nodes.iter().position(|n| n.id == first_leader).unwrap();
    crash(&mut nodes[leader_index]);

    let second_leader = wait_for_leader_excluding(&nodes, &[first_leader], Duration::from_secs(10))
        .await
        .expect("a replacement leader must be elected after the original leader crashes");
    assert_ne!(
        second_leader, first_leader,
        "the crashed node must not still be reported as leader"
    );
    let second_term = nodes
        .iter()
        .find(|n| n.id == second_leader)
        .unwrap()
        .raft
        .metrics()
        .borrow()
        .current_term;
    assert!(
        second_term > first_term,
        "a new leader must be elected in a strictly higher term, got first={first_term} second={second_term}"
    );
}

#[tokio::test]
async fn a_minority_partition_cannot_commit_writes() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        99,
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
    let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("initial election must succeed");

    // Partition the cluster into {majority of 3} / {minority of 2},
    // choosing the minority so it does NOT contain the current leader —
    // the majority side should keep functioning normally.
    let mut minority: Vec<u64> = (1..=5).filter(|id| *id != leader_id).take(2).collect();
    minority.sort_unstable();
    let majority: Vec<u64> = (1..=5).filter(|id| !minority.contains(id)).collect();

    {
        let mut net = net.lock().unwrap();
        for &a in &minority {
            for &b in &majority {
                net.partition(GenesisNodeId::new(a), GenesisNodeId::new(b));
            }
        }
    }

    // The majority side (still holding the original leader) must still be
    // able to commit a write.
    let leader_node = nodes.iter().find(|n| n.id == leader_id).unwrap();
    let write_result = tokio::time::timeout(
        Duration::from_secs(5),
        leader_node
            .raft
            .client_write::<tokio::sync::oneshot::error::RecvError>(
                consensus::ManagementCommand::SetWorldIdentity { world_id: 123 },
            ),
    )
    .await;
    assert!(
        matches!(write_result, Ok(Ok(_))),
        "the majority partition must still be able to commit writes, got {write_result:?}"
    );

    // A node on the minority side must NOT be able to commit anything:
    // if it's a follower it can't reach the leader to forward the write
    // (and there's no leader on its side at all, since 2 nodes can never
    // reach the 3-vote quorum needed to elect one).
    let minority_node = nodes.iter().find(|n| n.id == minority[0]).unwrap();
    let minority_write = tokio::time::timeout(
        Duration::from_secs(3),
        minority_node
            .raft
            .client_write::<tokio::sync::oneshot::error::RecvError>(
                consensus::ManagementCommand::Noop,
            ),
    )
    .await;
    let minority_committed = matches!(minority_write, Ok(Ok(_)));
    assert!(
        !minority_committed,
        "a minority partition (2 of 5 voters) must never be able to commit a write"
    );
}

#[tokio::test]
async fn a_non_voting_learner_never_becomes_leader() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        123,
    )));

    let mut nodes = Vec::new();
    for id in 1..=6u64 {
        nodes.push(spawn_node(id, &net).await);
    }
    let mut members = BTreeMap::new();
    for id in 1..=5u64 {
        members.insert(id, BasicNode::default());
    }
    nodes[0].raft.initialize(members).await.unwrap();
    wait_for_leader(&nodes[..5], Duration::from_secs(5))
        .await
        .expect("5-voter election must succeed before adding the learner");

    // Add node 6 as a non-voting learner. The initial `initialize()`
    // membership entry can still be reported "in progress" by openraft
    // for a brief moment even after a leader is known (electing a
    // leader and fully committing the membership change are not the
    // same instant) — retry rather than race it. Found via repeated runs
    // of this exact test while building A4.3's related test harness,
    // which hit the identical race.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match nodes[0]
            .raft
            .add_learner(6, BasicNode::default(), true)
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

    // Observe for a while: the learner must never report itself (or be
    // reported by anyone else) as the current leader, and the effective
    // membership must show it outside the voter set.
    tokio::time::sleep(Duration::from_millis(500)).await;
    for node in &nodes {
        let metrics = node.raft.metrics().borrow().clone();
        assert_ne!(
            metrics.current_leader,
            Some(6),
            "node 6 is a learner and must never be reported as leader"
        );
    }
    let membership = nodes[0].raft.metrics().borrow().membership_config.clone();
    assert!(
        !membership.voter_ids().any(|id| id == 6),
        "node 6 must not appear in the voter set"
    );
    assert!(
        membership.nodes().any(|(id, _)| *id == 6),
        "node 6 must still appear in cluster membership as a non-voter"
    );
}
