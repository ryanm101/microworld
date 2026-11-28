//! A4.1 verification: `cargo test -p world-clock -- tick_barrier`.
//! Exercises `world_clock::tick`'s client API against a real (if small)
//! Raft cluster — the deeper state-machine logic itself is unit-tested in
//! `consensus::type_config`; this proves the wrapper correctly surfaces
//! that logic's accept/reject outcomes to a caller.

mod support;

use support::{build_cluster, new_network};
use world_clock::tick::{ack_tick, configure_required_regions, start_world, ClockError};

#[tokio::test]
async fn ack_tick_barrier_advances_the_authorized_tick_once_all_regions_ack() {
    let net = new_network(1);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1, 2])
        .await
        .unwrap();

    assert_eq!(nodes[0].management_state().authorized_tick, 0);
    ack_tick(&nodes[0].raft, 1, 0).await.unwrap();
    assert_eq!(
        nodes[0].management_state().authorized_tick,
        0,
        "barrier not yet satisfied with only one of two regions acked"
    );
    ack_tick(&nodes[0].raft, 2, 0).await.unwrap();
    assert_eq!(
        nodes[0].management_state().authorized_tick,
        1,
        "barrier satisfied, tick must advance"
    );
}

#[tokio::test]
async fn acking_a_tick_ahead_of_the_authorized_one_is_rejected_through_the_wrapper() {
    let net = new_network(2);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1])
        .await
        .unwrap();

    let result = ack_tick(&nodes[0].raft, 1, 1).await;
    assert!(
        matches!(result, Err(ClockError::Rejected(_))),
        "a region must not be able to advance past the currently authorized tick, got {result:?}"
    );
    assert_eq!(nodes[0].management_state().authorized_tick, 0);
}

#[tokio::test]
async fn acking_before_the_world_has_started_is_rejected() {
    let net = new_network(3);
    let nodes = build_cluster(&net, 1).await;
    // Deliberately skip start_world: the world is still Uninitialised.
    configure_required_regions(&nodes[0].raft, vec![1])
        .await
        .unwrap();

    let result = ack_tick(&nodes[0].raft, 1, 0).await;
    assert!(
        matches!(result, Err(ClockError::Rejected(_))),
        "ticking must not be possible before the world has started, got {result:?}"
    );
}

#[tokio::test]
async fn tick_authorization_commits_as_a_single_small_log_entry() {
    // A4.1's second acceptance criterion: tick authorization must not
    // require a large durable entry per individual action. `AckTick` is
    // a 16-byte struct (two u64s) serialized through the same `postcard`
    // path as every other management command — verified structurally by
    // the type itself carrying no per-individual payload, and
    // behaviorally here by confirming a single `ack_tick` call produces
    // exactly one committed log entry advancing the index by one.
    let net = new_network(4);
    let nodes = build_cluster(&net, 1).await;
    start_world(&nodes[0].raft).await.unwrap();
    configure_required_regions(&nodes[0].raft, vec![1])
        .await
        .unwrap();

    let before = nodes[0].raft.metrics().borrow().last_log_index;
    ack_tick(&nodes[0].raft, 1, 0).await.unwrap();
    let after = nodes[0].raft.metrics().borrow().last_log_index;
    assert_eq!(
        after,
        before.map(|b| b + 1),
        "a single tick ack must advance the log by exactly one entry"
    );
}
