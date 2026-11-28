//! Proves the acceptance criteria from tasks/todo.md's B4.3: a
//! migrating individual's payload arrives intact under normal
//! conditions, and an interrupted migration never duplicates or loses
//! the individual — tested via real fault injection (a network
//! partition), not by inspecting code and asserting it "should" be
//! fine.
//!
//! One shared single-node Raft cluster stands in for the replicated
//! management plane (the ownership *decision*, reliably replicated —
//! already proven correct by `consensus`'s own tests, not re-tested
//! here). Two separate `ReliableChannel`s over a shared, fault-
//! injectable `SimulatedNetwork` stand in for the source and
//! destination region-node processes' payload transport — this is
//! where "interrupted" actually happens, per SPEC-infrastructure.md's
//! boundary between the two.

mod support;

use consensus::MigrationTransactionState;
use identifiers::{IncarnationId, NodeId, WorldId};
use migration::{MigrationCoordinator, SourceOutcome};
use support::{new_network, single_node_cluster};
use transport::{ReliableChannel, ReliableChannelConfig, SimulatedTransport};

fn channel_config() -> ReliableChannelConfig {
    ReliableChannelConfig {
        max_fragment_size: 1024,
        retry_interval_ticks: 2,
        inbound_queue_capacity: 16,
        dedup_cache_capacity: 64,
        max_retries: 50,
    }
}

fn payload_channel(
    node_id: NodeId,
    net: &std::sync::Arc<std::sync::Mutex<transport::SimulatedNetwork>>,
) -> ReliableChannel<SimulatedTransport> {
    ReliableChannel::new(
        node_id,
        SimulatedTransport::new(node_id, net.clone()),
        WorldId::new(1),
        IncarnationId::new(1),
        channel_config(),
    )
}

/// Drives both payload channels and the shared virtual clock one tick.
fn tick(
    net: &std::sync::Arc<std::sync::Mutex<transport::SimulatedNetwork>>,
    source: &mut ReliableChannel<SimulatedTransport>,
    destination: &mut ReliableChannel<SimulatedTransport>,
) {
    source.poll_transport();
    destination.poll_transport();
    net.lock().unwrap().advance(1);
    source.advance(1);
    destination.advance(1);
}

#[tokio::test]
async fn a_migration_with_no_faults_completes_and_delivers_the_payload_intact() {
    let net = new_network(1);
    let cluster = single_node_cluster(1, &net).await;

    let source_node = NodeId::new(10);
    let destination_node = NodeId::new(20);
    let mut source_channel = payload_channel(source_node, &net);
    let mut destination_channel = payload_channel(destination_node, &net);

    let coordinator = MigrationCoordinator {
        transaction_id: 1,
        individual_id: 42,
        source_region: 0,
        destination_region: 1,
        destination_node,
        message_id: 777,
    };
    let payload = b"serialized biology+brain+genome+memory bytes".to_vec();

    let mut received_payload = None;
    let mut finalised = false;
    for _ in 0..100 {
        tick(&net, &mut source_channel, &mut destination_channel);

        if let Some(bytes) = coordinator
            .drive_destination(&cluster.raft, &mut destination_channel)
            .await
            .unwrap()
        {
            received_payload = Some(bytes);
        }

        let state = cluster.management_state();
        let outcome = coordinator
            .drive_source(&cluster.raft, &mut source_channel, &payload, &state)
            .await
            .unwrap();
        if outcome == SourceOutcome::Finalised {
            finalised = true;
            break;
        }
    }

    assert!(
        finalised,
        "migration should complete with no faults present"
    );
    assert_eq!(
        received_payload.as_deref(),
        Some(payload.as_slice()),
        "the destination must receive the exact bytes the source sent"
    );
    let final_state = cluster.management_state();
    assert_eq!(
        final_state.migrations[&1].state,
        MigrationTransactionState::SourceFinalised
    );
}

#[tokio::test]
async fn an_interrupted_migration_never_duplicates_or_loses_the_individual() {
    let net = new_network(2);
    let cluster = single_node_cluster(1, &net).await;

    let source_node = NodeId::new(10);
    let destination_node = NodeId::new(20);
    let mut source_channel = payload_channel(source_node, &net);
    let mut destination_channel = payload_channel(destination_node, &net);

    // Sever the payload path entirely — simulates the destination
    // region's node being unreachable for an extended period.
    net.lock().unwrap().partition(source_node, destination_node);

    let coordinator = MigrationCoordinator {
        transaction_id: 1,
        individual_id: 42,
        source_region: 0,
        destination_region: 1,
        destination_node,
        message_id: 777,
    };
    let payload = b"serialized biology+brain+genome+memory bytes".to_vec();

    // Drive many ticks while partitioned. The payload can never arrive,
    // so the transaction must never advance past the point where the
    // source has frozen but the destination has not yet (and cannot
    // have) received anything.
    for _ in 0..300 {
        tick(&net, &mut source_channel, &mut destination_channel);

        let destination_result = coordinator
            .drive_destination(&cluster.raft, &mut destination_channel)
            .await
            .unwrap();
        assert!(
            destination_result.is_none(),
            "the destination cannot possibly have received anything through a full partition"
        );

        let state = cluster.management_state();
        let outcome = coordinator
            .drive_source(&cluster.raft, &mut source_channel, &payload, &state)
            .await
            .unwrap();
        assert_ne!(
            outcome,
            SourceOutcome::Finalised,
            "must never finalize while the destination could not have activated"
        );
    }

    let stuck_state = cluster.management_state();
    let transaction = stuck_state
        .migrations
        .get(&1)
        .expect("the transaction should have been requested even though it's stuck");
    assert_eq!(
        transaction.state,
        MigrationTransactionState::SourceFrozen,
        "stuck exactly where it should be — requested and frozen, nothing beyond, \
         since the payload genuinely never arrived. The individual is not lost: the \
         source never finalized (never dropped its copy). It is not duplicated: the \
         destination never activated (never has a copy to begin with)."
    );

    // Heal the partition and show the migration now completes for
    // real — this is recovery, not permanent breakage.
    net.lock().unwrap().heal(source_node, destination_node);
    let mut finalised = false;
    let mut received_payload = None;
    for _ in 0..200 {
        tick(&net, &mut source_channel, &mut destination_channel);

        if let Some(bytes) = coordinator
            .drive_destination(&cluster.raft, &mut destination_channel)
            .await
            .unwrap()
        {
            received_payload = Some(bytes);
        }

        let state = cluster.management_state();
        let outcome = coordinator
            .drive_source(&cluster.raft, &mut source_channel, &payload, &state)
            .await
            .unwrap();
        if outcome == SourceOutcome::Finalised {
            finalised = true;
            break;
        }
    }

    assert!(
        finalised,
        "the migration must complete once connectivity is restored, not stay stuck forever"
    );
    assert_eq!(received_payload.as_deref(), Some(payload.as_slice()));
    let final_state = cluster.management_state();
    assert_eq!(
        final_state.migrations[&1].state,
        MigrationTransactionState::SourceFinalised
    );
}

#[tokio::test]
async fn retrying_drive_source_repeatedly_is_safe_and_does_not_duplicate_the_transaction() {
    // Idempotency from the caller's side, not just the FSM's: calling
    // drive_source many times in a row before any network progress
    // happens must not create extra transactions or corrupt state.
    let net = new_network(3);
    let cluster = single_node_cluster(1, &net).await;
    let destination_node = NodeId::new(20);

    let coordinator = MigrationCoordinator {
        transaction_id: 5,
        individual_id: 1,
        source_region: 0,
        destination_region: 1,
        destination_node,
        message_id: 1,
    };
    let mut source_channel = payload_channel(NodeId::new(10), &net);
    let payload = b"x".to_vec();

    for _ in 0..10 {
        let state = cluster.management_state();
        coordinator
            .drive_source(&cluster.raft, &mut source_channel, &payload, &state)
            .await
            .unwrap();
    }

    let state = cluster.management_state();
    assert_eq!(
        state.migrations.len(),
        1,
        "repeated drive_source calls must not create duplicate transactions"
    );
    assert_eq!(
        state.migrations[&5].state,
        MigrationTransactionState::SourceFrozen
    );
}
