//! A4.2/A5.3 verification: `cargo test -p world-clock -- lifecycle`.

mod support;

use consensus::LifecycleState;
use support::{build_cluster, new_network};
use world_clock::checkpoint::report_checkpoint_complete;
use world_clock::lifecycle::{commit_resume, request_pause, request_resume, LifecycleError};
use world_clock::tick::{ack_tick, configure_required_regions, start_world};

#[tokio::test]
async fn pausing_waits_for_the_in_flight_tick_to_complete_before_checkpointing() {
    let net = new_network(10);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1, 2])
        .await
        .unwrap();

    request_pause(&nodes[0].raft).await.unwrap();
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Pausing
    );

    ack_tick(&nodes[0].raft, 1, 0).await.unwrap();
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Pausing,
        "must still be Pausing until every region completes the in-flight tick"
    );

    ack_tick(&nodes[0].raft, 2, 0).await.unwrap();
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Checkpointing,
        "once every region completes the final tick, the world must freeze into \
         Checkpointing — not Paused directly; checkpoints still need to be confirmed"
    );
    assert_eq!(
        nodes[0].management_state().authorized_tick,
        0,
        "the authorized tick must not advance past the one just completed"
    );
}

#[tokio::test]
async fn checkpointing_waits_for_every_region_before_freezing_to_paused() {
    let net = new_network(16);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1, 2])
        .await
        .unwrap();
    request_pause(&nodes[0].raft).await.unwrap();
    ack_tick(&nodes[0].raft, 1, 0).await.unwrap();
    ack_tick(&nodes[0].raft, 2, 0).await.unwrap();
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Checkpointing
    );

    report_checkpoint_complete(&nodes[0].raft, 1, 100, 0xAAAA)
        .await
        .unwrap();
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Checkpointing,
        "one of two required regions' checkpoints is not enough to reach Paused"
    );

    report_checkpoint_complete(&nodes[0].raft, 2, 200, 0xBBBB)
        .await
        .unwrap();
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Paused,
        "every required region's checkpoint reported — now it's safe to call Paused"
    );
}

async fn pause_tick_and_checkpoint_single_node(nodes: &[support::TestNode]) {
    request_pause(&nodes[0].raft).await.unwrap();
    ack_tick(&nodes[0].raft, 1, 0).await.unwrap();
    report_checkpoint_complete(&nodes[0].raft, 1, 1, 1)
        .await
        .unwrap();
}

#[tokio::test]
async fn no_tick_advancing_operation_succeeds_while_paused() {
    let net = new_network(11);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1])
        .await
        .unwrap();
    pause_tick_and_checkpoint_single_node(&nodes).await; // -> Paused
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Paused
    );

    let result = ack_tick(&nodes[0].raft, 1, 0).await;
    assert!(
        result.is_err(),
        "no tick-advancing operation may succeed while the world is Paused, got {result:?}"
    );
}

#[tokio::test]
async fn requesting_pause_when_not_running_is_rejected() {
    let net = new_network(12);
    let nodes = build_cluster(&net, 1).await;
    // World is still Uninitialised: start_world was never called.
    let result = request_pause(&nodes[0].raft).await;
    assert!(matches!(result, Err(LifecycleError::Rejected(_))));
}

#[tokio::test]
async fn requesting_resume_when_not_paused_is_rejected() {
    let net = new_network(13);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    let result = request_resume(&nodes[0].raft).await;
    assert!(matches!(result, Err(LifecycleError::Rejected(_))));
}

#[tokio::test]
async fn committing_resume_without_requesting_it_first_is_rejected() {
    let net = new_network(14);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1])
        .await
        .unwrap();
    pause_tick_and_checkpoint_single_node(&nodes).await; // -> Paused
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Paused
    );

    // Skip request_resume entirely: Paused -> Running directly must be impossible.
    let result = commit_resume(&nodes[0].raft).await;
    assert!(
        matches!(result, Err(LifecycleError::Rejected(_))),
        "commit_resume must require request_resume first, got {result:?}"
    );
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Paused
    );
}

#[tokio::test]
async fn a_full_pause_then_resume_cycle_returns_to_running_and_authorizes_the_next_tick() {
    let net = new_network(15);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1])
        .await
        .unwrap();

    pause_tick_and_checkpoint_single_node(&nodes).await; // -> Paused at tick 0
    request_resume(&nodes[0].raft).await.unwrap();
    assert_eq!(
        nodes[0].management_state().lifecycle,
        LifecycleState::Resuming
    );
    commit_resume(&nodes[0].raft).await.unwrap();

    let state = nodes[0].management_state();
    assert_eq!(state.lifecycle, LifecycleState::Running);
    assert_eq!(
        state.authorized_tick, 1,
        "resume must authorize the tick after the one the world froze at"
    );
}
