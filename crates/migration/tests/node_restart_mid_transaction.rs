//! SPEC-colonization-and-migration.md Task M4.3 / Success Criterion 4:
//! a migration transaction in flight survives a source *or*
//! destination node **restart** mid-transaction, without duplicating
//! or losing the individual.
//!
//! Distinct from `interrupted_migration_fault_injection.rs`'s own
//! `an_interrupted_migration_never_duplicates_or_loses_the_individual`
//! test: that one proves resilience to a *network* fault (partition/
//! heal) while every process stays up the whole time. This file proves
//! resilience to a *process* fault instead — the thing that actually
//! changes on a real restart: a brand-new, empty `ReliableChannel`
//! instance (in-memory channel state, e.g. `pending_outbound`/
//! `inbound_queue`, is never durable — exactly like a real
//! `region-node` process's channel, rebuilt fresh in `main` every
//! start) under a fresh `IncarnationId` (mirroring
//! `region-node::next_durable_incarnation` — a real restart must never
//! reuse the old process instance's incarnation). The replicated
//! `ManagementState` (the actual ownership *decision* — ownership
//! never lives in the channel) is untouched by this: `support::
//! single_node_cluster`'s `GenesisStorage` is reused as-is across the
//! simulated restart, the same way a real node's durable
//! `consensus.log` survives a container restart on its mounted volume.
//!
//! This is what lets `region-node::drive_migrations`'s own restart-
//! safety claim (see that function's doc comment) be more than
//! assertion-by-inspection: the exact mechanism it relies on —
//! replicated state surviving independently of any one side's process
//! lifecycle, with the FSM's own idempotent-step design absorbing a
//! restarted side simply resuming from wherever replicated state says
//! it is — is proven here directly against `migration::
//! MigrationCoordinator` itself, not against `region-node`'s own
//! (necessarily different, per `drive_migrations`'s doc comment)
//! multi-process re-sequencing of the same commands.

mod support;

use brain_api::Brain;
use consensus::MigrationTransactionState;
use identifiers::{IncarnationId, IndividualId, NodeId, RegionId, WorldId};
use migration::{MigrationCoordinator, SourceOutcome};
use persistence::IndividualRecord;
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

/// `incarnation` is a parameter (unlike `interrupted_migration_fault_
/// injection.rs`'s fixed `IncarnationId::new(1)`) specifically so a
/// simulated restart can rebuild under a genuinely new one — see this
/// file's own module doc on why that distinction is the point.
fn payload_channel(
    node_id: NodeId,
    incarnation: u64,
    net: &std::sync::Arc<std::sync::Mutex<transport::SimulatedNetwork>>,
) -> ReliableChannel<SimulatedTransport> {
    ReliableChannel::new(
        node_id,
        SimulatedTransport::new(node_id, net.clone()),
        WorldId::new(1),
        IncarnationId::new(incarnation),
        channel_config(),
    )
}

fn real_individual_payload() -> Vec<u8> {
    let individual = IndividualRecord {
        id: IndividualId::new(42),
        region: RegionId::new(0),
        position: geography::GlobalPosition { x: 1, y: 1 },
        traits: biology::Traits::new(0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 60_000.0, 0.6),
        biology: biology::BiologicalState::founder(biology::Sex::Male),
        genealogy: Some(reproduction::Genealogy {
            individual: IndividualId::new(42),
            parent_a: IndividualId::new(1),
            parent_b: IndividualId::new(2),
            generation: 1,
        }),
        brain: brain_tabular::TabularBrain::with_defaults(7).snapshot(),
        associative_memory: memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default()),
        spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
        held_object: None,
    };
    postcard::to_allocvec(&individual).expect("IndividualRecord always serializes")
}

fn tick(
    net: &std::sync::Arc<std::sync::Mutex<transport::SimulatedNetwork>>,
    a: &mut ReliableChannel<SimulatedTransport>,
    b: &mut ReliableChannel<SimulatedTransport>,
) {
    a.poll_transport();
    b.poll_transport();
    net.lock().unwrap().advance(1);
    a.advance(1);
    b.advance(1);
}

/// The destination process restarts after the source has already
/// frozen and sent the payload at least once, but *before* the
/// destination's original process ever got a chance to look at the
/// channel at all (the strictest version of "mid-transaction": the old
/// destination incarnation never touched this transaction in any way).
#[tokio::test]
async fn a_destination_restart_before_ever_seeing_the_payload_still_completes_exactly_once() {
    let net = new_network(10);
    let cluster = single_node_cluster(1, &net).await;

    let source_node = NodeId::new(10);
    let destination_node = NodeId::new(20);
    let mut source_channel = payload_channel(source_node, 1, &net);
    let old_destination_channel = payload_channel(destination_node, 1, &net);

    let coordinator = MigrationCoordinator {
        transaction_id: 1,
        individual_id: 42,
        source_region: 0,
        destination_region: 1,
        source_node,
        destination_node,
        message_id: 777,
    };
    let payload = real_individual_payload();

    // Advance the source several steps — real/replicated RequestMigration
    // + FreezeMigrationSource, and at least one real attempt to send the
    // payload — while deliberately never polling
    // `old_destination_channel`'s transport at all, so it provably never
    // reassembles or acks anything.
    for _ in 0..10 {
        source_channel.poll_transport();
        net.lock().unwrap().advance(1);
        source_channel.advance(1);
        let state = cluster.management_state();
        coordinator
            .drive_source(&cluster.raft, &mut source_channel, &payload, &state)
            .await
            .unwrap();
    }
    assert_eq!(
        cluster.management_state().migrations[&1].state,
        MigrationTransactionState::SourceFrozen,
        "the replicated decision must already be past Requested before the simulated restart"
    );

    // --- Simulated destination process restart ---
    // The old channel is simply dropped (a real process crash/restart
    // doesn't get to gracefully hand anything off); a fresh one is
    // built under a new incarnation, same NodeId. `cluster` (the
    // replicated `ManagementState`) is untouched — the same `Raft`/
    // storage the source already observed above.
    drop(old_destination_channel);
    let mut destination_channel = payload_channel(destination_node, 2, &net);

    let mut received_count = 0;
    let mut received_payload = None;
    let mut finalised = false;
    for _ in 0..200 {
        tick(&net, &mut source_channel, &mut destination_channel);

        if let Some(bytes) = coordinator
            .drive_destination(&cluster.raft, &mut destination_channel)
            .await
            .unwrap()
        {
            received_count += 1;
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
        "the migration must still complete after the destination's restart, not stall forever"
    );
    assert_eq!(
        received_count, 1,
        "the individual must be received exactly once — not lost, not duplicated"
    );
    assert_eq!(received_payload.as_deref(), Some(payload.as_slice()));
    assert_eq!(
        cluster.management_state().migrations[&1].state,
        MigrationTransactionState::SourceFinalised
    );
}

/// The source process restarts after freezing but before the
/// destination has activated. The test re-supplies the same payload
/// bytes on behalf of the restarted source — standing in for
/// `region-node`'s own real recovery path, where the individual
/// survives a restart because it's still sitting in
/// `RegionPopulation::individuals` (round-tripped through the
/// project's already-proven checkpoint encoding), not because this
/// crate persists the payload itself (it never did, and still
/// doesn't — SPEC-infrastructure.md's boundary).
#[tokio::test]
async fn a_source_restart_after_freezing_still_completes_exactly_once() {
    let net = new_network(11);
    let cluster = single_node_cluster(1, &net).await;

    let source_node = NodeId::new(10);
    let destination_node = NodeId::new(20);
    let old_source_channel = payload_channel(source_node, 1, &net);
    let mut destination_channel = payload_channel(destination_node, 1, &net);

    let coordinator = MigrationCoordinator {
        transaction_id: 1,
        individual_id: 42,
        source_region: 0,
        destination_region: 1,
        source_node,
        destination_node,
        message_id: 777,
    };
    let payload = real_individual_payload();

    // Freeze the source for real, replicated — but never let its
    // channel actually get far enough to deliver anything (deliberately
    // never pumped), then restart before any payload bytes ever existed
    // on the wire.
    {
        let mut old_source_channel = old_source_channel;
        let state = cluster.management_state();
        coordinator
            .drive_source(&cluster.raft, &mut old_source_channel, &payload, &state)
            .await
            .unwrap();
    }
    assert_eq!(
        cluster.management_state().migrations[&1].state,
        MigrationTransactionState::SourceFrozen
    );

    // --- Simulated source process restart ---
    let mut source_channel = payload_channel(source_node, 2, &net);

    let mut received_count = 0;
    let mut received_payload = None;
    let mut finalised = false;
    for _ in 0..200 {
        tick(&net, &mut source_channel, &mut destination_channel);

        if let Some(bytes) = coordinator
            .drive_destination(&cluster.raft, &mut destination_channel)
            .await
            .unwrap()
        {
            received_count += 1;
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
        "the migration must still complete after the source's restart, not stall forever"
    );
    assert_eq!(
        received_count, 1,
        "the individual must be received exactly once — not lost, not duplicated"
    );
    assert_eq!(received_payload.as_deref(), Some(payload.as_slice()));
    assert_eq!(
        cluster.management_state().migrations[&1].state,
        MigrationTransactionState::SourceFinalised
    );
}
