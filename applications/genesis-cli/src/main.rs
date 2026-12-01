//! Thin CLI wrapper over `genesis_cli`'s command library.
//!
//! Scoping note: there is no remote admin protocol yet (see
//! `lib.rs`'s module doc), so this binary demonstrates the command
//! surface against a throwaway single-node cluster it spins up itself
//! — it is not yet able to attach to an already-running, separately
//! deployed cluster. That remains future work.

use consensus::{run_pump, GenesisNetworkFactory, GenesisStorage, NetworkShared};
use identifiers::{IncarnationId, NodeId, WorldId};
use openraft::storage::Adaptor;
use openraft::{BasicNode, Config, Raft};
use std::collections::BTreeMap;
use std::sync::Arc;
use transport::{
    ReliableChannel, ReliableChannelConfig, SimulatedNetwork, SimulatedNetworkConfig,
    SimulatedTransport,
};

#[tokio::main]
async fn main() {
    let command = std::env::args().nth(1).unwrap_or_else(|| "status".into());

    let net = Arc::new(std::sync::Mutex::new(SimulatedNetwork::new(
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
    let config = Arc::new(
        Config::default()
            .validate()
            .expect("default config is valid"),
    );
    let raft = Raft::new(1, config, factory, log_store, state_machine)
        .await
        .expect("raft construction should not fail");
    shared.attach_local_raft(raft.clone());
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(run_pump(shared, shutdown_rx));

    let mut members = BTreeMap::new();
    members.insert(1u64, BasicNode::default());
    raft.initialize(members)
        .await
        .expect("single-node initialize should succeed");

    match command.as_str() {
        "status" => {
            let state = storage.management_state();
            println!("{:#?}", genesis_cli::status_command(&state));
        }
        "pause" => {
            let state = storage.management_state();
            report_result("pause", genesis_cli::pause_command(&raft, &state).await);
        }
        "resume" => {
            let state = storage.management_state();
            report_result("resume", genesis_cli::resume_command(&raft, &state).await);
        }
        "checkpoint" => {
            let state = storage.management_state();
            report_result(
                "checkpoint",
                genesis_cli::checkpoint_command(&raft, &state).await,
            );
        }
        "step" => match genesis_cli::step_command() {
            Ok(()) => println!("step: ok"),
            Err(e) => println!("step: {e}"),
        },
        other => {
            eprintln!("unknown command {other:?}; expected one of: status, pause, resume, checkpoint, step");
            std::process::exit(2);
        }
    }

    let _ = shutdown_tx.send(());
}

/// Prints the shared `"{label}: ok"` / `"{label}: rejected: {e}"` pair that
/// `pause`/`resume`/`checkpoint` all report identically (they differ only
/// in which command produced the `Result`).
fn report_result(label: &str, result: Result<(), genesis_cli::CommandError>) {
    match result {
        Ok(()) => println!("{label}: ok"),
        Err(e) => println!("{label}: rejected: {e}"),
    }
}
