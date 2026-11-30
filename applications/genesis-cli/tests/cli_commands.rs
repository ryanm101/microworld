//! Tests genesis-cli's command functions against a real single-node
//! Raft cluster (in-process, simulated transport — multi-node
//! consensus/election correctness is already covered by `consensus`'s
//! and `world-clock`'s own test suites; what's under test here is the
//! command logic itself: idempotency, status reporting, and restore
//! validation).

use consensus::{
    run_pump, GenesisNetworkFactory, GenesisStorage, LifecycleState, NetworkShared, TypeConfig,
};
use identifiers::{CheckpointId, IncarnationId, NodeId, WorldId};
use openraft::storage::Adaptor;
use openraft::{BasicNode, Config, Raft};
use persistence::{Checkpoint, GlobalManifest, RegionCheckpointRef, RestoreError};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use transport::{
    ReliableChannel, ReliableChannelConfig, SimulatedNetwork, SimulatedNetworkConfig,
    SimulatedTransport,
};

async fn single_node_cluster() -> (
    Raft<TypeConfig>,
    GenesisStorage,
    tokio::sync::oneshot::Sender<()>,
) {
    let net = Arc::new(Mutex::new(SimulatedNetwork::new(
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 1,
        },
        0,
    )));
    let transport = SimulatedTransport::new(NodeId::new(1), net.clone());
    let channel = ReliableChannel::new(
        NodeId::new(1),
        transport,
        WorldId::new(1),
        IncarnationId::new(1),
        ReliableChannelConfig {
            max_fragment_size: 1024,
            retry_interval_ticks: 2,
            inbound_queue_capacity: 64,
            dedup_cache_capacity: 512,
            max_retries: 20,
        },
    );
    let shared = NetworkShared::new(channel);
    let factory = GenesisNetworkFactory::new(shared.clone());
    let storage = GenesisStorage::new_in_memory();
    let (log_store, state_machine) = Adaptor::new(storage.clone());
    let config = Arc::new(Config::default().validate().unwrap());
    let raft = Raft::new(1, config, factory, log_store, state_machine)
        .await
        .unwrap();
    shared.attach_local_raft(raft.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(run_pump(shared, shutdown_rx));

    let mut members = BTreeMap::new();
    members.insert(1u64, BasicNode::default());
    raft.initialize(members).await.unwrap();

    world_clock::tick::start_world(&raft).await.unwrap();
    world_clock::tick::configure_required_regions(&raft, vec![1])
        .await
        .unwrap();

    (raft, storage, shutdown_tx)
}

#[tokio::test]
async fn status_command_reflects_the_replicated_state() {
    let (_raft, storage, shutdown) = single_node_cluster().await;
    let state = storage.management_state();
    let report = genesis_cli::status_command(&state);
    assert_eq!(report.lifecycle, LifecycleState::Running);
    assert_eq!(report.authorized_tick, 0);
    assert!(!report.safe_to_power_off());
    let _ = shutdown.send(());
}

#[tokio::test]
async fn pause_command_drives_the_tick_barrier_and_checkpoint_report_to_paused() {
    let (raft, storage, shutdown) = single_node_cluster().await;

    let state = storage.management_state();
    genesis_cli::pause_command(&raft, &state).await.unwrap();
    world_clock::tick::ack_tick(&raft, 1, 0).await.unwrap();

    let state = storage.management_state();
    assert_eq!(state.lifecycle, LifecycleState::Checkpointing);

    genesis_cli::report_checkpoint(&raft, 1, 42, 0xABCD)
        .await
        .unwrap();

    let state = storage.management_state();
    assert_eq!(state.lifecycle, LifecycleState::Paused);
    assert!(genesis_cli::status_command(&state).safe_to_power_off());

    let _ = shutdown.send(());
}

#[tokio::test]
async fn pause_command_is_idempotent_and_never_produces_a_second_checkpoint_cycle() {
    let (raft, storage, shutdown) = single_node_cluster().await;

    let state = storage.management_state();
    genesis_cli::pause_command(&raft, &state).await.unwrap();
    world_clock::tick::ack_tick(&raft, 1, 0).await.unwrap();
    genesis_cli::report_checkpoint(&raft, 1, 1, 1)
        .await
        .unwrap();

    let paused_state = storage.management_state();
    assert_eq!(paused_state.lifecycle, LifecycleState::Paused);

    // Calling pause again while already Paused must be a harmless no-op,
    // not an error and not a second checkpoint cycle.
    genesis_cli::pause_command(&raft, &paused_state)
        .await
        .unwrap();
    let state_after = storage.management_state();
    assert_eq!(state_after.lifecycle, LifecycleState::Paused);
    assert_eq!(
        state_after.last_checkpointed_tick, paused_state.last_checkpointed_tick,
        "repeating pause while already Paused must not create a second checkpoint cycle"
    );

    let _ = shutdown.send(());
}

#[tokio::test]
async fn resume_command_drives_both_protocol_steps_and_authorizes_the_next_tick() {
    let (raft, storage, shutdown) = single_node_cluster().await;

    let state = storage.management_state();
    genesis_cli::pause_command(&raft, &state).await.unwrap();
    world_clock::tick::ack_tick(&raft, 1, 0).await.unwrap();
    genesis_cli::report_checkpoint(&raft, 1, 1, 1)
        .await
        .unwrap();
    let paused_state = storage.management_state();
    assert_eq!(paused_state.lifecycle, LifecycleState::Paused);

    genesis_cli::resume_command(&raft, &paused_state)
        .await
        .unwrap();

    let state = storage.management_state();
    assert_eq!(state.lifecycle, LifecycleState::Running);
    assert_eq!(state.authorized_tick, 1);

    let _ = shutdown.send(());
}

#[tokio::test]
async fn resume_command_is_idempotent_while_already_running() {
    let (raft, storage, shutdown) = single_node_cluster().await;
    let state = storage.management_state();
    assert_eq!(state.lifecycle, LifecycleState::Running);
    genesis_cli::resume_command(&raft, &state).await.unwrap();
    assert_eq!(
        storage.management_state().lifecycle,
        LifecycleState::Running
    );
    let _ = shutdown.send(());
}

#[tokio::test]
async fn checkpoint_command_is_an_alias_for_pause() {
    let (raft, storage, shutdown) = single_node_cluster().await;
    let state = storage.management_state();
    genesis_cli::checkpoint_command(&raft, &state)
        .await
        .unwrap();
    assert_eq!(
        storage.management_state().lifecycle,
        LifecycleState::Pausing
    );
    let _ = shutdown.send(());
}

#[test]
fn step_command_reports_unsupported_rather_than_silently_no_opping() {
    let result = genesis_cli::step_command();
    assert!(matches!(
        result,
        Err(genesis_cli::CommandError::StepNotSupported)
    ));
}

#[test]
fn restore_command_rejects_an_incomplete_manifest() {
    let manifest = GlobalManifest::new(WorldId::new(1), 10, [1, 2].into_iter().collect());
    let bytes = BTreeMap::new();
    let result = genesis_cli::restore_command(&manifest, &bytes);
    assert!(matches!(
        result,
        Err(RestoreError::IncompleteManifest { .. })
    ));
}

#[test]
fn restore_command_succeeds_for_a_fully_matching_manifest() {
    let checkpoint = Checkpoint::new(CheckpointId::new(1), WorldId::new(1), 10, vec![1, 2, 3]);
    let checkpoint_bytes = checkpoint.to_bytes();
    let mut manifest = GlobalManifest::new(WorldId::new(1), 10, [1].into_iter().collect());
    manifest.record(
        1,
        RegionCheckpointRef {
            checkpoint_id: checkpoint.checkpoint_id,
            checksum: persistence::content_checksum(&checkpoint_bytes),
        },
    );
    let mut bytes = BTreeMap::new();
    bytes.insert(1, checkpoint_bytes);

    let restored = genesis_cli::restore_command(&manifest, &bytes).unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].checkpoint.captured_tick, 10);
}
