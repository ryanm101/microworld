//! Tests `cluster_health_command` and `status_command` against a real
//! 5-voter + 1-learner Raft cluster (in-process, simulated transport) —
//! the actual Genesis cluster shape (SPEC-infrastructure.md §9.1), not
//! just the single-node setup `cli_commands.rs` uses for command-logic
//! tests. This file owns its own minimal cluster harness rather than
//! importing `world-clock`'s `tests/support/mod.rs`, which is private
//! to that crate's own test binaries and not reachable from here.

use consensus::{
    run_pump, GenesisNetworkFactory, GenesisStorage, ManagementCommand, NetworkShared, TypeConfig,
};
use genesis_cli::cluster_health::QuorumStatus;
use identifiers::{IncarnationId, NodeId, WorldId};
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

type RawNodeId = u64;

struct TestNode {
    id: RawNodeId,
    raft: Raft<TypeConfig>,
    storage: GenesisStorage,
    shutdown: Option<oneshot::Sender<()>>,
}

impl TestNode {
    /// Stops both the network pump and the openraft core itself. Stopping
    /// only the pump leaves the core's internal tick/election task alive
    /// in the background for an unbounded window after this call returns
    /// (the pump notices and exits asynchronously, on its own schedule) --
    /// during that window a "crashed" leader can still relay one more
    /// heartbeat and reset a survivor's election timer, which is exactly
    /// the kind of real scheduling-dependent race that caused this test
    /// to be flaky. Awaiting `raft.shutdown()` makes the crash observably
    /// complete before this returns, matching the pattern already used in
    /// `crates/consensus/tests/crash_rejoin_convergence.rs`.
    async fn crash(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        let _ = self.raft.shutdown().await;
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

async fn spawn_node(id: RawNodeId, net: &Arc<Mutex<SimulatedNetwork>>) -> TestNode {
    let transport = SimulatedTransport::new(NodeId::new(id), net.clone());
    let channel = ReliableChannel::new(
        NodeId::new(id),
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
        shutdown: Some(shutdown_tx),
    }
}

/// 5 voters (ids 1-5) + 1 learner (id 6), matching Genesis's real shape.
async fn build_cluster(net: &Arc<Mutex<SimulatedNetwork>>) -> Vec<TestNode> {
    let mut nodes = Vec::new();
    for id in 1..=5u64 {
        nodes.push(spawn_node(id, net).await);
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

    let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("voter election must succeed before adding the learner");
    let leader_raft = nodes
        .iter()
        .find(|n| n.id == leader_id)
        .unwrap()
        .raft
        .clone();

    nodes.push(spawn_node(6, net).await);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match leader_raft.add_learner(6, BasicNode::default(), true).await {
            Ok(_) => break,
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(e) => panic!("adding the learner must succeed: {e}"),
        }
    }
    nodes
}

async fn wait_for_leader(nodes: &[TestNode], timeout: Duration) -> Option<RawNodeId> {
    tokio::time::timeout(timeout, async {
        loop {
            for node in nodes {
                let metrics = node.raft.metrics().borrow().clone();
                if let Some(leader) = metrics.current_leader {
                    let all_agree = nodes
                        .iter()
                        .all(|n| n.raft.metrics().borrow().current_leader == Some(leader));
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

/// Writes `count` Noop management commands through the leader, purely
/// to advance `last_log_index` observably — no tick-barrier semantics
/// involved, so this works regardless of which regions are configured.
async fn write_noop_entries(leader: &Raft<TypeConfig>, count: u32) {
    for _ in 0..count {
        leader
            .client_write::<tokio::sync::oneshot::error::RecvError>(ManagementCommand::Noop)
            .await
            .expect("noop write through the leader should succeed");
    }
}

#[tokio::test]
async fn a_healthy_five_voter_cluster_reports_intact_quorum_with_no_unresponsive_voters() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        0,
    )));
    let nodes = build_cluster(&net).await;
    let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("cluster must elect a leader");
    let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();

    write_noop_entries(&leader.raft, 5).await;
    // Give followers a moment to replicate before asserting on the
    // leader's view of their progress.
    tokio::time::sleep(Duration::from_millis(100)).await;

    let report = genesis_cli::cluster_health_command(&leader.raft, 50);
    assert_eq!(report.quorum, QuorumStatus::Intact);
    assert_eq!(report.current_leader, Some(leader_id));
    assert_eq!(report.voters.len(), 5);
    assert_eq!(report.learners, [6].into_iter().collect());
    assert_eq!(report.unresponsive_voters, Some(Default::default()));
}

#[tokio::test]
async fn a_crashed_follower_is_reported_as_an_unresponsive_voter_while_quorum_stays_intact() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        0,
    )));
    let mut nodes = build_cluster(&net).await;
    let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("cluster must elect a leader");

    // Crash a non-leader voter, then keep writing through the leader so
    // the crashed node's replicated position observably falls behind —
    // without new writes, a caught-up-then-crashed follower would still
    // *look* caught up, since there'd be nothing new to lag on.
    let victim_id = *nodes
        .iter()
        .map(|n| n.id)
        .filter(|&id| id != leader_id && id != 6)
        .collect::<Vec<_>>()
        .first()
        .expect("there must be at least one non-leader voter");
    nodes
        .iter_mut()
        .find(|n| n.id == victim_id)
        .unwrap()
        .crash()
        .await;

    let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
    write_noop_entries(&leader.raft, 20).await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    let report = genesis_cli::cluster_health_command(&leader.raft, 5);
    assert_eq!(
        report.quorum,
        QuorumStatus::Degraded,
        "4 of 5 voters still responsive must be reported as degraded, not lost"
    );
    assert_eq!(
        report.unresponsive_voters,
        Some([victim_id].into_iter().collect()),
        "the crashed voter must be named explicitly"
    );
}

#[tokio::test]
async fn a_minority_partition_reports_quorum_lost_rather_than_a_false_healthy_status() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        0,
    )));
    let mut nodes = build_cluster(&net).await;
    let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("cluster must elect a leader");

    // Crash the leader itself plus one more voter, leaving exactly 2 of
    // 5 voters alive -- a minority that can never elect a leader
    // (mirrors the existing consensus::tests minority-partition safety
    // test). Crucially, the leader MUST be among the crashed: an
    // isolated leader doesn't self-detect isolation through metrics
    // alone (only a failed write would reveal that) -- it keeps
    // believing `current_leader == Some(itself)` until it steps down.
    // The real "Lost" signal comes from survivors who were *followers*:
    // once their election timeout fires with no heartbeats, they
    // campaign, fail to reach a majority, and their own `current_leader`
    // clears to `None`.
    let mut to_crash: Vec<u64> = vec![leader_id];
    for id in 1..=5u64 {
        if id != leader_id && to_crash.len() < 3 {
            to_crash.push(id);
        }
    }
    for node in nodes.iter_mut() {
        if to_crash.contains(&node.id) {
            node.crash().await;
        }
    }

    let survivor = nodes
        .iter()
        .find(|n| n.shutdown.is_some() && n.id != 6)
        .expect("at least one voter must have survived");

    // No leader can ever be (re-)elected among the 2 surviving
    // followers; poll rather than guess a fixed sleep duration, since
    // this depends on the survivor's own election-timeout firing.
    //
    // Poll for `current_leader == None`, not `state == Candidate`: with
    // only one other voter possibly reachable, a campaign is decided
    // (and lost) almost immediately, so `Candidate` is a genuinely
    // transient state the survivor may occupy for under a millisecond
    // before reverting to `Follower` -- a 10ms poll can easily step
    // over that window (this was the actual flakiness, not a shutdown-
    // ordering race). `current_leader` clearing to `None` is the stable
    //, persistent fact that actually matters: once it fires, no leader
    // can ever be re-established with a 2-of-5 minority, so unlike
    // `Candidate` this condition can't be missed by polling too coarsely.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let metrics = survivor.raft.metrics().borrow().clone();
        if metrics.current_leader.is_none() {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            panic!(
                "survivor never lost its leader; current_leader: {:?}, state: {:?}",
                metrics.current_leader, metrics.state
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let report = genesis_cli::cluster_health_command(&survivor.raft, 50);
    assert_eq!(
        report.quorum,
        QuorumStatus::Lost,
        "a minority partition must report quorum lost, never a false healthy status"
    );
    assert_eq!(report.current_leader, None);
}

#[tokio::test]
async fn status_command_reflects_real_replicated_state_from_a_multi_voter_cluster() {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        0,
    )));
    let nodes = build_cluster(&net).await;
    let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .expect("cluster must elect a leader");
    let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();

    world_clock::tick::start_world(&leader.raft)
        .await
        .expect("starting the world should succeed");

    // Poll a follower's *own* locally-applied state machine, not the
    // leader's -- `status` must reflect real replication, not just the
    // leader's local view of itself.
    let follower = nodes.iter().find(|n| n.id != leader_id).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let state = follower.storage.management_state();
        if state.lifecycle == consensus::LifecycleState::Running {
            let report = genesis_cli::status_command(&state);
            assert_eq!(report.lifecycle, consensus::LifecycleState::Running);
            return;
        }
        if tokio::time::Instant::now() > deadline {
            panic!("follower never replicated the StartWorld transition");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
