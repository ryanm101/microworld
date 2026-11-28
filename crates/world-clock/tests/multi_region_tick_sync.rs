//! A4.3 verification: `cargo test -p world-clock -- multi_region_tick_sync`.
//! The real distributed proof: six nodes (5 voters + 1 learner, mirroring
//! SPEC-infrastructure.md §9.1's actual cluster shape), each hosting one
//! region, communicating over the real `ReliableChannel` +
//! `SimulatedNetwork` stack — not an in-process shortcut.

mod support;

use consensus::ManagementCommand;
use std::time::Duration;
use support::{
    build_cluster_with_learners, client_write_via_leader, new_network, wait_for_leader,
    wait_for_lifecycle, wait_for_pending_ack_count, wait_for_tick,
};
use world_clock::tick::ack_tick;

const CONVERGE: Duration = Duration::from_secs(2);

const ALL_REGIONS: [u64; 6] = [1, 2, 3, 4, 5, 6];

#[tokio::test]
async fn six_regions_tick_in_lockstep_across_several_ticks() {
    let net = new_network(20);
    let nodes = build_cluster_with_learners(&net, 5, &[6]).await;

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

    for expected_tick in 0..3u64 {
        for &region in &ALL_REGIONS {
            let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
                .await
                .expect("a leader must remain available");
            let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
            ack_tick(&leader.raft, region, expected_tick).await.unwrap();
        }
        for node in &nodes {
            assert!(
                wait_for_tick(node, expected_tick + 1, CONVERGE).await,
                "node {} must reach tick {} once all six regions ack tick {}, got {}",
                node.id,
                expected_tick + 1,
                expected_tick,
                node.management_state().authorized_tick
            );
        }
    }
}

#[tokio::test]
async fn pausing_halts_progression_and_resuming_continues_it() {
    let net = new_network(21);
    let nodes = build_cluster_with_learners(&net, 5, &[6]).await;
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

    client_write_via_leader(&nodes, ManagementCommand::RequestPause)
        .await
        .unwrap();
    for &region in &ALL_REGIONS {
        let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
            .await
            .unwrap();
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        ack_tick(&leader.raft, region, 0).await.unwrap();
    }
    for node in &nodes {
        assert!(
            wait_for_lifecycle(node, consensus::LifecycleState::Checkpointing, CONVERGE).await,
            "the tick barrier alone must land every node in Checkpointing, node {} was {:?}",
            node.id,
            node.management_state().lifecycle
        );
    }
    for &region in &ALL_REGIONS {
        let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
            .await
            .unwrap();
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        world_clock::checkpoint::report_checkpoint_complete(
            &leader.raft,
            region,
            region,
            region as u32,
        )
        .await
        .unwrap();
    }
    for node in &nodes {
        assert!(
            wait_for_lifecycle(node, consensus::LifecycleState::Paused, CONVERGE).await,
            "every node's replicated state must show Paused, node {} was {:?}",
            node.id,
            node.management_state().lifecycle
        );
        assert_eq!(node.management_state().authorized_tick, 0);
    }

    client_write_via_leader(&nodes, ManagementCommand::RequestResume)
        .await
        .unwrap();
    client_write_via_leader(&nodes, ManagementCommand::CommitResume)
        .await
        .unwrap();
    for node in &nodes {
        assert!(wait_for_lifecycle(node, consensus::LifecycleState::Running, CONVERGE).await);
        assert!(wait_for_tick(node, 1, CONVERGE).await);
    }
}

#[tokio::test]
async fn an_unavailable_region_blocks_further_tick_authorization_without_corrupting_state() {
    let net = new_network(22);
    let mut nodes = build_cluster_with_learners(&net, 5, &[6]).await;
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

    // Crash region 6's node (the learner). Its region can no longer ack.
    let crashed_index = nodes.iter().position(|n| n.id == 6).unwrap();
    nodes[crashed_index].crash();

    for &region in &[1, 2, 3, 4, 5] {
        let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
            .await
            .expect("the remaining 5 voters must still elect/retain a leader");
        let leader = nodes.iter().find(|n| n.id == leader_id).unwrap();
        ack_tick(&leader.raft, region, 0).await.unwrap();
    }

    // Five of six required regions have acked; the sixth (crashed) never
    // will. The barrier must never be satisfied by a subset.
    for node in &nodes {
        if node.is_crashed() {
            continue;
        }
        assert!(
            wait_for_pending_ack_count(node, 5, CONVERGE).await,
            "node {}: exactly the five live regions should be recorded as acked, got {}",
            node.id,
            node.management_state().pending_tick_acks.len()
        );
        let state = node.management_state();
        assert_eq!(
            state.authorized_tick, 0,
            "node {}: tick must not advance while a required region is unavailable",
            node.id
        );
        assert!(
            !state.pending_tick_acks.contains(&6),
            "the crashed region must not somehow appear as acked"
        );
    }
}

#[tokio::test]
async fn gateway_loss_does_not_halt_tick_progression() {
    // Closes the open item left by A3.5: gateway selection
    // (`GatewayCapabilities`) shares no state with the tick barrier, so
    // losing gateway capability must have zero effect on ticking.
    use consensus::GatewayCapabilities;

    let net = new_network(23);
    let nodes = build_cluster_with_learners(&net, 5, &[6]).await;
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

    let leader_id = wait_for_leader(&nodes, Duration::from_secs(5))
        .await
        .unwrap();

    let mut gateway = GatewayCapabilities::new();
    gateway.advertise(leader_id, true);
    assert_eq!(gateway.select_gateway(Some(leader_id)), Some(leader_id));

    // The leader becomes gateway-incapable; a fallback node takes over.
    let fallback_id = nodes.iter().find(|n| n.id != leader_id).unwrap().id;
    gateway.advertise(leader_id, false);
    gateway.advertise(fallback_id, true);
    assert_eq!(
        gateway.select_gateway(Some(leader_id)),
        Some(fallback_id),
        "gateway must fail over without any Raft involvement"
    );

    // Ticking must be entirely unaffected: the barrier doesn't read
    // `GatewayCapabilities` at all.
    for &region in &ALL_REGIONS {
        let current_leader = wait_for_leader(&nodes, Duration::from_secs(5))
            .await
            .unwrap();
        let leader = nodes.iter().find(|n| n.id == current_leader).unwrap();
        ack_tick(&leader.raft, region, 0).await.unwrap();
    }
    for node in &nodes {
        assert!(
            wait_for_tick(node, 1, CONVERGE).await,
            "losing gateway capability must not have blocked tick progression, node {} stuck at {}",
            node.id,
            node.management_state().authorized_tick
        );
    }
}
