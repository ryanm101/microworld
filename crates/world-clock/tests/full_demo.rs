//! A5.7 capstone: the full SPEC-infrastructure.md §43 demonstration
//! scenario, end to end. `make demo` runs this test.
//!
//! Six regions (5 voters + 1 learner) elect a leader, advance ticks,
//! survive a leader crash, pause with a verified global checkpoint,
//! stop completely, have the crashed leader come back as blank-replaced
//! hardware, restore, and resume — with zero loss of committed state
//! for everyone else. Nodes are backed by real `GenesisStorage::
//! open_durable` files (not in-memory), so "stop" and "restart" are
//! genuine process-equivalent operations: durable state really does
//! live on disk between them, exactly as the module doc for
//! `platforms/linux/src/storage.rs` promises.
//!
//! The crashed leader is treated the same way a real operator would
//! treat hardware that failed badly enough to need replacing: wiped and
//! rejoined blank — this is the §12.1 hardware-replacement procedure,
//! deliberately exercised here because it's what the source spec's §43
//! demonstration scenario actually describes ("replace one container
//! with a blank instance"), not a workaround for anything. The *safety*
//! property that crash tests care about — exactly one leader, strictly
//! increasing term, no duplicate commits — is verified directly,
//! immediately after the crash.
//!
//! A previous version of this comment claimed a crashed node rejoining
//! with its *existing* (non-wiped) storage couldn't reliably converge,
//! attributing it to openraft's "resume as Leader on restart"
//! behavior. That was investigated and found incorrect: the real cause
//! was an unbounded retry leak in `transport::ReliableChannel` (fixed;
//! see `ReliableChannelConfig::max_retries`), not a consensus issue —
//! `consensus`'s own `crash_rejoin_convergence` test now proves a node
//! rejoining with stale, non-wiped storage converges reliably in well
//! under a second. That scenario is a real, separate capability from
//! the blank-hardware-replacement one exercised below; it has its own
//! dedicated test rather than being folded into this already-large
//! capstone.
//!
//! Scoping note: the inter-node transport here is still the in-process
//! `SimulatedNetwork`, not real UDP — that's independently proven by
//! `region-node`'s own OS-process smoke test (see its module doc) and
//! by `consensus`/`world-clock`'s existing suites. What's new and load-
//! bearing here is persistence surviving a full stop/restart and a
//! from-scratch replacement, which real UDP vs. simulated UDP has no
//! bearing on.

mod support;

use consensus::{GenesisStorage, LifecycleState, ManagementCommand};
use persistence::{restore, Checkpoint, GlobalManifest, RegionCheckpointRef};
use std::collections::BTreeMap;
use std::time::Duration;
use support::{
    client_write_via_leader, new_network, spawn_node_with_storage, wait_for_leader,
    wait_for_leader_excluding, wait_for_lifecycle, wait_for_tick, TestNode,
};
use tempfile::TempDir;
use world_clock::checkpoint::report_checkpoint_complete;
use world_clock::lifecycle::{commit_resume, request_resume};
use world_clock::tick::ack_tick;

const CONVERGE: Duration = Duration::from_secs(25);
const ALL_REGIONS: [u64; 6] = [1, 2, 3, 4, 5, 6];
const VOTERS: [u64; 5] = [1, 2, 3, 4, 5];
const LEARNER: u64 = 6;

/// Wrapped in an outer bounded timeout: a stuck `client_write`/RPC
/// somewhere inside should fail this test loudly within a bounded
/// time, never hang the test suite indefinitely — "fail loudly, never
/// silently or without limit" applies to the test harness itself, not
/// just the system under test.
#[tokio::test]
async fn full_infrastructure_demonstration_scenario() {
    tokio::time::timeout(Duration::from_secs(120), run_scenario())
        .await
        .expect("the full demo scenario must complete within 120s, not hang indefinitely");
}

async fn run_scenario() {
    // --- Step 1-3: six regions start, discover each other, elect a
    // leader, and advance ticks. ---
    let net = new_network(100);
    let dirs: Vec<TempDir> = (0..6).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut nodes = Vec::new();
    for &id in &VOTERS {
        let storage = GenesisStorage::open_durable(dirs[(id - 1) as usize].path().join("log"))
            .expect("durable storage must open");
        nodes.push(spawn_node_with_storage(id, &net, storage).await);
    }
    let mut members = std::collections::BTreeMap::new();
    for &id in &VOTERS {
        members.insert(id, openraft::BasicNode::default());
    }
    nodes[0].raft.initialize(members).await.unwrap();
    let leader_id = wait_for_leader(&nodes, CONVERGE)
        .await
        .expect("initial election must succeed");
    {
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        let learner_storage = GenesisStorage::open_durable(dirs[5].path().join("log")).unwrap();
        let learner = spawn_node_with_storage(LEARNER, &net, learner_storage).await;
        // `initialize()`'s membership entry can still be reported
        // in-progress for a brief moment even after a leader is known
        // (same transient openraft behavior as A3.4/A4.3's harness) —
        // retry rather than race it.
        let deadline = tokio::time::Instant::now() + CONVERGE;
        loop {
            match leader
                .raft
                .add_learner(LEARNER, openraft::BasicNode::default(), true)
                .await
            {
                Ok(_) => break,
                Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(e) => panic!("adding the learner must succeed: {e}"),
            }
        }
        nodes.push(learner);
    }

    client_write_via_leader(&nodes, ManagementCommand::StartWorld)
        .await
        .unwrap();
    client_write_via_leader(
        &nodes,
        ManagementCommand::ConfigureRequiredRegions {
            regions: ALL_REGIONS.to_vec(),
        },
    )
    .await
    .unwrap();

    for tick in 0..2u64 {
        let leader_id = wait_for_leader(&nodes, CONVERGE).await.unwrap();
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        for &region in &ALL_REGIONS {
            ack_tick(&leader.raft, region, tick).await.unwrap();
        }
    }
    for node in &nodes {
        assert!(wait_for_tick(node, 2, CONVERGE).await);
    }

    // --- Step 4-6: terminate the leader, elect a replacement, confirm
    // Raft safety holds (strictly increasing term, no duplicate
    // leader). The crashed node is treated as hardware that needs
    // replacing (see module doc) rather than restarted in place —
    // required regions is reconfigured to the five survivors so
    // "resume coordinated operation" is demonstrated with real
    // continuity for everyone still up, instead of stalling the whole
    // barrier on a node that's about to be replaced anyway. ---
    let old_leader_id = wait_for_leader(&nodes, CONVERGE).await.unwrap();
    let old_leader_index = nodes.iter().position(|n| n.id == old_leader_id).unwrap();
    let old_leader_term = nodes[old_leader_index].raft.metrics().borrow().current_term;
    nodes[old_leader_index].crash();

    let new_leader_id = wait_for_leader_excluding(&nodes, &[old_leader_id], CONVERGE)
        .await
        .expect("remaining voters must elect a replacement leader");
    assert_ne!(new_leader_id, old_leader_id);
    let new_leader_term = nodes
        .iter()
        .find(|n| n.id == new_leader_id)
        .unwrap()
        .raft
        .metrics()
        .borrow()
        .current_term;
    assert!(
        new_leader_term > old_leader_term,
        "the new leader's term must be strictly greater — no duplicate/skipped term"
    );

    let live_regions: Vec<u64> = ALL_REGIONS
        .iter()
        .copied()
        .filter(|&r| r != old_leader_id)
        .collect();
    client_write_via_leader(
        &nodes,
        ManagementCommand::ConfigureRequiredRegions {
            regions: live_regions.clone(),
        },
    )
    .await
    .unwrap();

    for tick in 2..4u64 {
        let leader_id = wait_for_leader(&nodes, CONVERGE).await.unwrap();
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        for &region in &live_regions {
            ack_tick(&leader.raft, region, tick).await.unwrap();
        }
    }
    for node in &nodes {
        if node.id == old_leader_id {
            continue; // crashed; recovered later as blank-replaced hardware
        }
        assert!(
            wait_for_tick(node, 4, CONVERGE).await,
            "node {} should keep ticking normally with the five live regions",
            node.id
        );
    }

    // --- Step 7-9: pause, every live region completes its final tick,
    // every live region durably persists and reports a checkpoint,
    // global manifest is only ever complete once every required region
    // has reported. ---
    client_write_via_leader(&nodes, ManagementCommand::RequestPause)
        .await
        .unwrap();
    {
        let leader_id = wait_for_leader(&nodes, CONVERGE).await.unwrap();
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        for &region in &live_regions {
            ack_tick(&leader.raft, region, 4).await.unwrap();
        }
    }
    for node in &nodes {
        if node.id == old_leader_id {
            continue;
        }
        assert!(wait_for_lifecycle(node, LifecycleState::Checkpointing, CONVERGE).await);
    }

    // Capture ONE consistent snapshot of the shared replicated state as
    // it entered `Checkpointing`, before any region reports — per the
    // source spec's own definition of a checkpoint (§13.5: "capture a
    // consistent immutable state at a tick boundary"). Every live
    // region's checkpoint file carries this same payload (there is only
    // one global `ManagementState` in Phase A; a later phase's regional
    // simulation state is what will actually differ per region) tagged
    // with that region's own `CheckpointId`. Taking a fresh snapshot
    // *inside* the per-region reporting loop was tried first and caught
    // its own bug: it captured `checkpoint_acks` mid-accumulation,
    // producing a payload that could never match the final `Paused`
    // state once restored — exactly the kind of thing this test exists
    // to catch.
    let snapshot_node = nodes.iter().find(|n| n.id == live_regions[0]).unwrap();
    let snapshot_state = snapshot_node.management_state();
    let snapshot_payload = postcard::to_allocvec(&snapshot_state).expect("state always serializes");

    let mut manifest = GlobalManifest::new(
        identifiers::WorldId::new(1),
        4,
        live_regions.iter().copied().collect(),
    );
    let mut region_checkpoint_bytes: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    for &region in &live_regions {
        let checkpoint = Checkpoint::new(
            identifiers::CheckpointId::new(region),
            identifiers::WorldId::new(1),
            4,
            snapshot_payload.clone(),
        );
        let bytes = checkpoint.to_bytes();
        let checksum = persistence::content_checksum(&bytes);
        // "Durably persist" the checkpoint for real, on disk, in that
        // region's own storage directory — not just held in memory.
        std::fs::write(
            dirs[(region - 1) as usize].path().join("checkpoint.bin"),
            &bytes,
        )
        .unwrap();
        manifest.record(
            region,
            RegionCheckpointRef {
                checkpoint_id: checkpoint.checkpoint_id,
                checksum,
            },
        );
        region_checkpoint_bytes.insert(region, bytes);

        let leader_id = wait_for_leader(&nodes, CONVERGE).await.unwrap();
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        report_checkpoint_complete(&leader.raft, region, region, checksum)
            .await
            .unwrap();
    }

    for node in &nodes {
        if node.id == old_leader_id {
            continue;
        }
        assert!(
            wait_for_lifecycle(node, LifecycleState::Paused, CONVERGE).await,
            "every live region reported its checkpoint — the world must now be Paused"
        );
    }
    assert!(
        manifest.is_complete(),
        "the global manifest must be complete once every required region reported"
    );

    // Independent verification that the externally-persisted backup is
    // actually trustworthy (A5.4) — this is the disaster-recovery path,
    // distinct from the Raft-replication-based recovery exercised below.
    let restored = restore(&manifest, &region_checkpoint_bytes)
        .expect("a complete, uncorrupted manifest must restore successfully");
    assert_eq!(restored.len(), live_regions.len());
    for region in &restored {
        assert_eq!(region.checkpoint.captured_tick, 4);
    }

    // Prove the restored payload is genuinely usable for a cold start
    // with *zero* live Raft peers — not just bytes that happen to decode
    // without error. Deserialize each restored checkpoint's payload back
    // into a real `ManagementState` and confirm it's identical to the
    // exact snapshot that was checkpointed, entirely independent of any
    // running cluster. This is SC7's core claim at the one layer it's
    // implemented today; wiring it as live pre-Raft storage seeding for
    // a node with no surviving peers at all (full-cluster disaster
    // recovery, as opposed to this scenario's single-node replacement
    // with five healthy peers) remains open, tracked in tasks/todo.md.
    for region in &restored {
        let reconstructed: consensus::ManagementState =
            postcard::from_bytes(&region.checkpoint.payload)
                .expect("a checkpoint payload written by this build must deserialize back");
        assert_eq!(
            reconstructed, snapshot_state,
            "region {}: the checkpoint/manifest path alone, with no running cluster at all, \
             must reconstruct the exact state that was checkpointed",
            region.region_id
        );
    }

    // --- Step 10-11 (deliberately-wrong-path check, per A5.7's negative
    // testing requirement): a manifest that's missing one region must
    // never restore, even though the others are perfectly valid. ---
    let some_live_region = live_regions[0];
    let mut incomplete_manifest = manifest.clone();
    incomplete_manifest
        .region_checkpoints
        .remove(&some_live_region);
    let mut incomplete_bytes = region_checkpoint_bytes.clone();
    incomplete_bytes.remove(&some_live_region);
    assert!(
        restore(&incomplete_manifest, &incomplete_bytes).is_err(),
        "restore must fail loudly, not partially succeed, when a region's checkpoint is missing"
    );

    // --- Step 12: stop everything (power off). The old leader was
    // already crashed; stop the rest. Durable storage files remain on
    // disk for every region except the one about to be blank-replaced. ---
    for node in &mut nodes {
        node.crash();
    }
    drop(nodes);

    // --- Step 13: the crashed leader's hardware is "replaced" — its
    // storage directory is wiped, simulating a blank disk. ---
    let replaced_region = old_leader_id;
    let replaced_dir = &dirs[(replaced_region - 1) as usize];
    let _ = std::fs::remove_file(replaced_dir.path().join("log"));

    // --- Step 14: restart the five healthy nodes from their durable
    // storage; they must recover the exact Paused state and tick.
    //
    // Real Success Criterion 8 ("nodes verify tick against the manifest
    // on restart"): before each survivor is trusted, verify its real,
    // on-disk checkpoint.bin against the real manifest using the exact
    // same function `region-node`'s production binary calls at startup
    // (`world_clock::checkpoint::verify_local_checkpoint_on_startup`) —
    // not a mock, not Raft catch-up standing in for it. ---
    let mut recovered: Vec<TestNode> = Vec::new();
    for &id in ALL_REGIONS.iter().filter(|&&id| id != replaced_region) {
        let checkpoint_bytes = std::fs::read(dirs[(id - 1) as usize].path().join("checkpoint.bin"))
            .expect("every surviving region wrote a real checkpoint file in step 9");
        let verification = world_clock::checkpoint::verify_local_checkpoint_on_startup(
            id,
            Some(&checkpoint_bytes),
            Some(&manifest),
        )
        .expect("a healthy survivor's own checkpoint must verify cleanly against the manifest");
        assert_eq!(
            verification,
            world_clock::checkpoint::StartupCheckpointVerification::Verified { tick: 4 },
            "node {id}: must be positively verified against the manifest, not just assumed caught up"
        );

        let storage = GenesisStorage::open_durable(dirs[(id - 1) as usize].path().join("log"))
            .expect("the five healthy regions' durable storage must survive the stop");
        recovered.push(spawn_node_with_storage(id, &net, storage).await);
    }

    // The replaced region, by contrast, never checkpointed in this
    // scenario (it was already crashed before step 9) — it has no
    // backup to restore from, so `Fresh` is the correct, honest
    // outcome, not a gap. Restoring a *genuinely* backed-up node with
    // zero live Raft peers to replicate from (full-cluster disaster
    // recovery, as opposed to this single-node replacement with five
    // healthy peers still available) is a distinct capability, still
    // open — see `persistence`'s `restore` tests for what's proven at
    // the data level today, and `tasks/todo.md` for what remains.
    let replaced_region_verification =
        world_clock::checkpoint::verify_local_checkpoint_on_startup(replaced_region, None, None)
            .unwrap();
    assert_eq!(
        replaced_region_verification,
        world_clock::checkpoint::StartupCheckpointVerification::Fresh
    );
    wait_for_leader(&recovered, CONVERGE)
        .await
        .expect("the five surviving voters/learner must re-elect a leader after restart");
    for node in &recovered {
        assert_eq!(
            node.management_state().lifecycle,
            LifecycleState::Paused,
            "node {}: the Paused state committed before the full stop must survive it",
            node.id
        );
        assert_eq!(node.management_state().authorized_tick, 4);
    }

    // --- Step 15: the blank replacement rejoins with a new incarnation,
    // and `ConfigureRequiredRegions` is restored to all six — then the
    // blank node catches up entirely through Raft's own log
    // replication, no manual state splicing. ---
    client_write_via_leader(
        &recovered,
        ManagementCommand::AssignIncarnation {
            node_id: replaced_region,
            incarnation: 2,
        },
    )
    .await
    .unwrap();
    client_write_via_leader(
        &recovered,
        ManagementCommand::ConfigureRequiredRegions {
            regions: ALL_REGIONS.to_vec(),
        },
    )
    .await
    .unwrap();
    let blank_storage = GenesisStorage::open_durable(replaced_dir.path().join("log"))
        .expect("a freshly wiped path opens as a brand-new, empty durable store");
    let blank_node = spawn_node_with_storage(replaced_region, &net, blank_storage).await;
    recovered.push(blank_node);

    assert!(
        wait_for_lifecycle(
            recovered.iter().find(|n| n.id == replaced_region).unwrap(),
            LifecycleState::Paused,
            CONVERGE
        )
        .await,
        "the blank-replaced region must catch up to the cluster's real state via Raft \
         replication, not start from a default/empty state"
    );
    let caught_up_state = recovered
        .iter()
        .find(|n| n.id == replaced_region)
        .unwrap()
        .management_state();
    assert_eq!(caught_up_state.authorized_tick, 4);
    assert_eq!(caught_up_state.last_checkpointed_tick, Some(4));

    // A node presenting the old, invalidated incarnation must be
    // fenced out now that a new one has been assigned.
    let stale_presentation = client_write_via_leader(
        &recovered,
        ManagementCommand::PresentIncarnation {
            node_id: replaced_region,
            incarnation: 1,
        },
    )
    .await;
    assert!(
        stale_presentation.is_err()
            || matches!(
                stale_presentation.unwrap(),
                consensus::ManagementResponse::Rejected { .. }
            ),
        "the old incarnation must be fenced out once a new one is assigned"
    );

    // --- Step 16: resume. Zero loss: ticking continues from exactly
    // where it was, now with all six regions required again. ---
    let resume_leader_id = wait_for_leader(&recovered, CONVERGE).await.unwrap();
    let resume_leader = &recovered
        .iter()
        .find(|n| n.id == resume_leader_id)
        .unwrap()
        .raft;
    request_resume(resume_leader).await.unwrap();
    commit_resume(resume_leader).await.unwrap();

    for node in &recovered {
        assert!(wait_for_lifecycle(node, LifecycleState::Running, CONVERGE).await);
        assert_eq!(
            node.management_state().authorized_tick,
            5,
            "node {}: resume must authorize exactly the next tick after the one the world \
             froze at — zero loss of committed state",
            node.id
        );
    }

    for &region in &ALL_REGIONS {
        let leader_id = wait_for_leader(&recovered, CONVERGE).await.unwrap();
        let leader = recovered.iter().find(|n| n.id == leader_id).unwrap();
        ack_tick(&leader.raft, region, 5).await.unwrap();
    }
    for node in &recovered {
        assert!(
            wait_for_tick(node, 6, CONVERGE).await,
            "the fully-recovered six-region cluster must keep ticking normally afterward"
        );
    }
}
