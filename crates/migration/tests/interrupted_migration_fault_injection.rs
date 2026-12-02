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
use identifiers::{IncarnationId, IndividualId, NodeId, RegionId, WorldId};
use migration::{MigrationCoordinator, SourceOutcome};
use persistence::IndividualRecord;
use support::{new_network, single_node_cluster};
use transport::{ReliableChannel, ReliableChannelConfig, SimulatedTransport};

/// A real individual — trained brain, populated memory, real genealogy —
/// serialized the same way `persistence::Checkpoint` serializes one
/// (`postcard`), so migration genuinely moves the production payload
/// shape rather than an arbitrary placeholder string. This closes the
/// gap both B4.3 and B4.4 flagged: the coordinator's `&[u8]`/`Vec<u8>`
/// signature is deliberately payload-agnostic (it doesn't need to know
/// what's inside — that's `persistence`'s concern, not `migration`'s),
/// but the *tests* exercising it were using opaque bytes instead of a
/// real `IndividualRecord`. `migration` still has no production
/// dependency on `persistence`; this is dev-only, proving the two
/// crates compose correctly without coupling them structurally.
fn real_individual_payload() -> Vec<u8> {
    use brain_api::Brain;

    let mut brain = brain_tabular::TabularBrain::with_defaults(7);
    let action = brain_api::ALL_ACTIONS[0];
    for i in 0..5 {
        let mut internal = [0.0; senses::INTERNAL_LEN];
        internal[0] = i as f32 * 0.1;
        let obs = senses::Observation::new(
            internal,
            [0.0; senses::VISUAL_LEN],
            [0.0; senses::AUDITORY_LEN],
            [0.0; senses::TACTILE_LEN],
            [0.0; senses::SMELL_LEN],
        );
        brain.learn(&brain_api::Experience {
            observation: obs,
            action: motor::ActionIntent { kind: action },
            reward: i as f32,
            next_observation: obs,
            next_action: None,
            terminal: true,
        });
    }

    let mut associative =
        memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default());
    associative.observe([1.0; 8], 0.5, 10);
    let mut spatial = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());
    spatial.remember((3, 4), 0.7, 11);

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
        brain: brain.snapshot(),
        associative_memory: associative,
        spatial_memory: spatial,
        held_object: None,
    };

    postcard::to_allocvec(&individual).expect("IndividualRecord always serializes")
}

/// Asserts `bytes` deserializes back into exactly the same individual
/// `real_individual_payload()` built: same identity/genealogy/biology,
/// and — behavioral proof, not just byte presence, same standard B4.4
/// held itself to — a brain reconstructed from the restored snapshot
/// reproduces the same learned Q-values as the original.
fn assert_matches_real_individual(bytes: &[u8]) {
    use brain_api::Brain;

    let restored: IndividualRecord =
        postcard::from_bytes(bytes).expect("a fault-free transfer must decode cleanly");

    assert_eq!(restored.id, IndividualId::new(42));
    assert_eq!(restored.region, RegionId::new(0));
    assert_eq!(
        restored.genealogy,
        Some(reproduction::Genealogy {
            individual: IndividualId::new(42),
            parent_a: IndividualId::new(1),
            parent_b: IndividualId::new(2),
            generation: 1,
        })
    );
    assert_eq!(restored.biology.health(), 1.0);

    let restored_brain = brain_tabular::TabularBrain::from_snapshot(
        &restored.brain,
        999,
        brain_tabular::TabularConfig::default(),
    )
    .unwrap();
    let original_brain = {
        let mut b = brain_tabular::TabularBrain::with_defaults(7);
        let action = brain_api::ALL_ACTIONS[0];
        for i in 0..5 {
            let mut internal = [0.0; senses::INTERNAL_LEN];
            internal[0] = i as f32 * 0.1;
            let obs = senses::Observation::new(
                internal,
                [0.0; senses::VISUAL_LEN],
                [0.0; senses::AUDITORY_LEN],
                [0.0; senses::TACTILE_LEN],
                [0.0; senses::SMELL_LEN],
            );
            b.learn(&brain_api::Experience {
                observation: obs,
                action: motor::ActionIntent { kind: action },
                reward: i as f32,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        }
        b
    };
    for i in 0..5 {
        let mut internal = [0.0; senses::INTERNAL_LEN];
        internal[0] = i as f32 * 0.1;
        let obs = senses::Observation::new(
            internal,
            [0.0; senses::VISUAL_LEN],
            [0.0; senses::AUDITORY_LEN],
            [0.0; senses::TACTILE_LEN],
            [0.0; senses::SMELL_LEN],
        );
        assert_eq!(
            restored_brain.q_value(&obs, brain_api::ALL_ACTIONS[0]),
            original_brain.q_value(&obs, brain_api::ALL_ACTIONS[0]),
            "restored brain must have learned exactly what the original did"
        );
    }
}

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
        source_node,
        destination_node,
        message_id: 777,
    };
    let payload = real_individual_payload();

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
    assert_matches_real_individual(
        received_payload
            .as_deref()
            .expect("payload must have arrived"),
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
        source_node,
        destination_node,
        message_id: 777,
    };
    let payload = real_individual_payload();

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
    assert_matches_real_individual(
        received_payload
            .as_deref()
            .expect("payload must have arrived after healing"),
    );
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
    let source_node = NodeId::new(10);
    let destination_node = NodeId::new(20);

    let coordinator = MigrationCoordinator {
        transaction_id: 5,
        individual_id: 1,
        source_region: 0,
        destination_region: 1,
        source_node,
        destination_node,
        message_id: 1,
    };
    let mut source_channel = payload_channel(source_node, &net);
    let payload = real_individual_payload();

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

#[tokio::test]
async fn a_coordinator_never_consumes_a_concurrent_transactions_message() {
    // R1 regression: `drive_destination` used to pop whatever was next
    // in the channel's inbound queue and treat it as its own, so a
    // second transaction's message arriving first could be consumed
    // and activated by the wrong coordinator. Two independent
    // transactions share one destination channel here — exactly the
    // scenario that triggers the bug if it regresses.
    let net = new_network(4);
    let cluster = single_node_cluster(1, &net).await;

    let source_a = NodeId::new(11);
    let source_b = NodeId::new(12);
    let destination_node = NodeId::new(21);
    let mut source_a_channel = payload_channel(source_a, &net);
    let mut source_b_channel = payload_channel(source_b, &net);
    let mut destination_channel = payload_channel(destination_node, &net);

    let coordinator_a = MigrationCoordinator {
        transaction_id: 101,
        individual_id: 1,
        source_region: 0,
        destination_region: 9,
        source_node: source_a,
        destination_node,
        message_id: 1,
    };
    let coordinator_b = MigrationCoordinator {
        transaction_id: 102,
        individual_id: 2,
        source_region: 0,
        destination_region: 9,
        source_node: source_b,
        destination_node,
        message_id: 1, // deliberately colliding message_id, distinct source
    };

    let payload_a = {
        let mut p = real_individual_payload();
        p.extend_from_slice(b"-A");
        p
    };
    let payload_b = {
        let mut p = real_individual_payload();
        p.extend_from_slice(b"-B");
        p
    };

    // Establish transaction A (request+freeze) and let its payload
    // actually arrive at the destination. Transaction B is deliberately
    // left un-requested and unsent for now — its message must not be
    // needed, and must not be impersonated, for A's transfer to work.
    for _ in 0..20 {
        tick(&net, &mut source_a_channel, &mut destination_channel);
        let state = cluster.management_state();
        coordinator_a
            .drive_source(&cluster.raft, &mut source_a_channel, &payload_a, &state)
            .await
            .unwrap();
    }

    // B's coordinator must report nothing arrived — never A's payload
    // under B's identity — even though A's message is sitting in the
    // same destination channel and both share message_id 1.
    let b_result = coordinator_b
        .drive_destination(&cluster.raft, &mut destination_channel)
        .await
        .unwrap();
    assert_eq!(
        b_result, None,
        "B's coordinator must not consume A's message just because it's next in the queue"
    );

    // A's own coordinator must still be able to claim it afterward —
    // the message wasn't lost by B's failed match attempt.
    let a_result = coordinator_a
        .drive_destination(&cluster.raft, &mut destination_channel)
        .await
        .unwrap();
    assert_eq!(a_result.as_deref(), Some(payload_a.as_slice()));

    // Now establish and deliver B's transaction too, and confirm it
    // still resolves correctly to B, not to A (already finished).
    for _ in 0..20 {
        tick(&net, &mut source_b_channel, &mut destination_channel);
        let state = cluster.management_state();
        coordinator_b
            .drive_source(&cluster.raft, &mut source_b_channel, &payload_b, &state)
            .await
            .unwrap();
    }
    let b_result_2 = coordinator_b
        .drive_destination(&cluster.raft, &mut destination_channel)
        .await
        .unwrap();
    assert_eq!(b_result_2.as_deref(), Some(payload_b.as_slice()));
}

#[test]
fn a_corrupted_individual_record_is_rejected_at_decode_not_silently_accepted() {
    // Transport-level corruption is already caught by A1.3's envelope
    // checksum (proven in `protocol`'s own tests) before a payload ever
    // reaches `drive_destination`. This test is about a different,
    // equally real failure mode: the payload-*semantic* layer. Even if
    // truncated/malformed bytes somehow arrived intact as far as the
    // transport is concerned, decoding them back into an
    // `IndividualRecord` must fail cleanly (`Err`), never panic and
    // never silently produce a wrong-but-valid-looking individual.
    let good_bytes = real_individual_payload();

    let truncated = &good_bytes[..good_bytes.len() - 4];
    assert!(
        postcard::from_bytes::<IndividualRecord>(truncated).is_err(),
        "truncated individual bytes must fail to decode, not panic or decode wrong"
    );

    let empty: [u8; 0] = [];
    assert!(
        postcard::from_bytes::<IndividualRecord>(&empty).is_err(),
        "an empty payload must be rejected cleanly"
    );
}
