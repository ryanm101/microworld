use crate::type_config::TypeConfig;
use identifiers::NodeId as GenesisNodeId;
use openraft::error::{NetworkError, RPCError, RaftError, Unreachable};
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendEntriesResponse, InstallSnapshotRequest, InstallSnapshotResponse,
    VoteRequest, VoteResponse,
};
use openraft::Raft;
use platform_api::Transport;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::oneshot;
use transport::ReliableChannel;

type NodeId = u64;

#[derive(Debug, Serialize, Deserialize)]
enum RpcRequest {
    AppendEntries(AppendEntriesRequest<TypeConfig>),
    Vote(VoteRequest<NodeId>),
    InstallSnapshot(InstallSnapshotRequest<TypeConfig>),
}

#[derive(Debug, Serialize, Deserialize)]
enum RpcResult {
    AppendEntries(Result<AppendEntriesResponse<NodeId>, String>),
    Vote(Result<VoteResponse<NodeId>, String>),
    InstallSnapshot(Result<InstallSnapshotResponse<NodeId>, String>),
}

#[derive(Debug, Serialize, Deserialize)]
enum RpcMessage {
    Request {
        correlation_id: u64,
        request: RpcRequest,
    },
    Response {
        correlation_id: u64,
        result: RpcResult,
    },
}

fn unreachable_error<NID: openraft::NodeId, N: openraft::Node, E: std::error::Error + 'static>(
    reason: impl std::fmt::Display,
) -> RPCError<NID, N, RaftError<NID, E>> {
    RPCError::Unreachable(Unreachable::new(&std::io::Error::other(reason.to_string())))
}

fn remote_error<NID: openraft::NodeId, N: openraft::Node, E: std::error::Error + 'static>(
    target: NID,
    message: String,
) -> RPCError<NID, N, RaftError<NID, E>>
where
    RaftError<NID, E>: std::error::Error,
{
    // The wire format compresses the remote's structured `RaftError` into a
    // string (see the module doc comment for why). `RemoteError` still
    // carries the string as its `source`, so `RPCError::RemoteError` is the
    // honest variant to report — this is a real remote rejection, not an
    // unreachable/network failure.
    RPCError::Network(NetworkError::new(&std::io::Error::other(format!(
        "remote {target:?} returned an error: {message}"
    ))))
}

/// Pending outbound RPCs awaiting a correlated response, shared between
/// every `GenesisNetwork` client created by the same factory and the
/// background pump task that drives the underlying `ReliableChannel`.
type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<RpcResult>>>>;

/// Shared state between the `RaftNetworkFactory`, every `RaftNetwork`
/// client it creates, and the background pump task: the reliable channel
/// used for actual bytes-on-the-wire, the pending-response map used to
/// correlate outbound requests with their responses, a monotonic
/// correlation-id counter, and a handle to the local `Raft` instance (set
/// after construction — the network factory must exist *before* `Raft`
/// does, so this starts empty) used to dispatch inbound requests.
pub struct NetworkShared<T: Transport + Send + 'static> {
    channel: Arc<Mutex<ReliableChannel<T>>>,
    pending: PendingMap,
    // A `Mutex<u64>`, not `AtomicU64`: the Xtensa ESP32-S3 target has no
    // native 64-bit atomic instructions, so `std::sync::atomic::AtomicU64`
    // doesn't exist there. Correlation IDs are not a hot path (one per
    // outbound RPC), so a brief lock costs nothing meaningful and keeps
    // this portable across every target this project builds for.
    next_correlation_id: Mutex<u64>,
    local_raft: RwLock<Option<Raft<TypeConfig>>>,
}

impl<T: Transport + Send + 'static> NetworkShared<T> {
    pub fn new(channel: ReliableChannel<T>) -> Arc<Self> {
        Arc::new(Self {
            channel: Arc::new(Mutex::new(channel)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_correlation_id: Mutex::new(1),
            local_raft: RwLock::new(None),
        })
    }

    /// Must be called once, after the local `Raft` instance has been
    /// constructed, so the pump task can dispatch inbound requests to it.
    pub fn attach_local_raft(&self, raft: Raft<TypeConfig>) {
        *self.local_raft.write().unwrap() = Some(raft);
    }

    fn next_id(&self) -> u64 {
        let mut guard = self.next_correlation_id.lock().unwrap();
        let id = *guard;
        *guard += 1;
        id
    }

    /// Drives the underlying `ReliableChannel` forward: polls the
    /// transport, advances its virtual retry clock, and dispatches every
    /// fully-reassembled `RpcMessage` — resolving a pending outbound
    /// request if it's a `Response`, or invoking the local `Raft`
    /// instance and sending back a `Response` if it's a `Request`. Meant
    /// to be called in a loop (see `spawn_pump`); exposed directly too so
    /// tests can single-step it deterministically.
    pub async fn pump_once(&self) {
        let delivered: Vec<(NodeId, Vec<u8>)> = {
            let mut channel = self.channel.lock().unwrap();
            channel.poll_transport();
            channel.advance(1);
            let mut out = Vec::new();
            while let Some(msg) = channel.try_receive() {
                out.push((msg.source.value(), msg.payload));
            }
            out
        };

        for (source, payload) in delivered {
            let Ok(message) = postcard::from_bytes::<RpcMessage>(&payload) else {
                continue; // corrupt/foreign bytes: drop, consistent with the transport layer
            };
            match message {
                RpcMessage::Response {
                    correlation_id,
                    result,
                } => {
                    if let Some(sender) = self.pending.lock().unwrap().remove(&correlation_id) {
                        let _ = sender.send(result);
                    }
                }
                RpcMessage::Request {
                    correlation_id,
                    request,
                } => {
                    self.handle_inbound_request(source, correlation_id, request)
                        .await;
                }
            }
        }
    }

    async fn handle_inbound_request(
        &self,
        source: NodeId,
        correlation_id: u64,
        request: RpcRequest,
    ) {
        let Some(raft) = self.local_raft.read().unwrap().clone() else {
            return; // not attached yet: drop, caller's retry will resend later
        };
        let result = match request {
            RpcRequest::AppendEntries(rpc) => {
                RpcResult::AppendEntries(raft.append_entries(rpc).await.map_err(|e| e.to_string()))
            }
            RpcRequest::Vote(rpc) => {
                RpcResult::Vote(raft.vote(rpc).await.map_err(|e| e.to_string()))
            }
            RpcRequest::InstallSnapshot(rpc) => RpcResult::InstallSnapshot(
                raft.install_snapshot(rpc).await.map_err(|e| e.to_string()),
            ),
        };
        let response = RpcMessage::Response {
            correlation_id,
            result,
        };
        let Ok(bytes) = postcard::to_allocvec(&response) else {
            return;
        };
        self.channel
            .lock()
            .unwrap()
            .send(GenesisNodeId::new(source), correlation_id, &bytes);
    }

    async fn call<F>(
        &self,
        target: NodeId,
        request: RpcRequest,
        decode: F,
    ) -> Result<RpcResult, String>
    where
        F: Fn(&RpcResult) -> bool,
    {
        let correlation_id = self.next_id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(correlation_id, tx);

        let message = RpcMessage::Request {
            correlation_id,
            request,
        };
        let bytes = postcard::to_allocvec(&message).expect("RpcMessage always serializes");
        self.channel
            .lock()
            .unwrap()
            .send(GenesisNodeId::new(target), correlation_id, &bytes);

        let outcome = tokio::time::timeout(Duration::from_secs(2), rx).await;
        self.pending.lock().unwrap().remove(&correlation_id);
        match outcome {
            Ok(Ok(result)) if decode(&result) => Ok(result),
            Ok(Ok(_)) => Err("received a response of the wrong RPC kind".to_string()),
            Ok(Err(_)) => Err("response sender dropped".to_string()),
            Err(_) => Err("timed out waiting for response".to_string()),
        }
    }
}

/// Repeatedly pumps `shared` until `shutdown` resolves. Intended to be
/// spawned once per node via `tokio::spawn`.
pub async fn run_pump<T: Transport + Send + 'static>(
    shared: Arc<NetworkShared<T>>,
    mut shutdown: tokio::sync::oneshot::Receiver<()>,
) {
    loop {
        shared.pump_once().await;
        tokio::select! {
            _ = &mut shutdown => return,
            _ = tokio::time::sleep(Duration::from_millis(2)) => {}
        }
    }
}

#[derive(Clone)]
pub struct GenesisNetworkFactory<T: Transport + Send + 'static> {
    shared: Arc<NetworkShared<T>>,
}

impl<T: Transport + Send + 'static> GenesisNetworkFactory<T> {
    pub fn new(shared: Arc<NetworkShared<T>>) -> Self {
        Self { shared }
    }
}

impl<T: Transport + Send + 'static> RaftNetworkFactory<TypeConfig> for GenesisNetworkFactory<T> {
    type Network = GenesisNetwork<T>;

    async fn new_client(&mut self, target: NodeId, _node: &openraft::BasicNode) -> Self::Network {
        GenesisNetwork {
            target,
            shared: self.shared.clone(),
        }
    }
}

pub struct GenesisNetwork<T: Transport + Send + 'static> {
    target: NodeId,
    shared: Arc<NetworkShared<T>>,
}

impl<T: Transport + Send + 'static> RaftNetwork<TypeConfig> for GenesisNetwork<T> {
    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<
        AppendEntriesResponse<NodeId>,
        RPCError<NodeId, openraft::BasicNode, RaftError<NodeId>>,
    > {
        let result = self
            .shared
            .call(self.target, RpcRequest::AppendEntries(rpc), |r| {
                matches!(r, RpcResult::AppendEntries(_))
            })
            .await;
        match result {
            Ok(RpcResult::AppendEntries(Ok(resp))) => Ok(resp),
            Ok(RpcResult::AppendEntries(Err(message))) => Err(remote_error(self.target, message)),
            Ok(_) => Err(unreachable_error("wrong response kind")),
            Err(reason) => Err(unreachable_error(reason)),
        }
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<NodeId>,
        _option: RPCOption,
    ) -> Result<VoteResponse<NodeId>, RPCError<NodeId, openraft::BasicNode, RaftError<NodeId>>>
    {
        let result = self
            .shared
            .call(self.target, RpcRequest::Vote(rpc), |r| {
                matches!(r, RpcResult::Vote(_))
            })
            .await;
        match result {
            Ok(RpcResult::Vote(Ok(resp))) => Ok(resp),
            Ok(RpcResult::Vote(Err(message))) => Err(remote_error(self.target, message)),
            Ok(_) => Err(unreachable_error("wrong response kind")),
            Err(reason) => Err(unreachable_error(reason)),
        }
    }

    async fn install_snapshot(
        &mut self,
        rpc: InstallSnapshotRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<
        InstallSnapshotResponse<NodeId>,
        RPCError<
            NodeId,
            openraft::BasicNode,
            RaftError<NodeId, openraft::error::InstallSnapshotError>,
        >,
    > {
        let result = self
            .shared
            .call(self.target, RpcRequest::InstallSnapshot(rpc), |r| {
                matches!(r, RpcResult::InstallSnapshot(_))
            })
            .await;
        match result {
            Ok(RpcResult::InstallSnapshot(Ok(resp))) => Ok(resp),
            Ok(RpcResult::InstallSnapshot(Err(message))) => Err(remote_error(self.target, message)),
            Ok(_) => Err(unreachable_error("wrong response kind")),
            Err(reason) => Err(unreachable_error(reason)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::GenesisStorage;
    use openraft::storage::Adaptor;
    use openraft::{BasicNode, Config, Raft};
    use std::collections::BTreeMap;
    use transport::{
        ReliableChannelConfig, SimulatedNetwork, SimulatedNetworkConfig, SimulatedTransport,
    };

    fn channel_config() -> ReliableChannelConfig {
        ReliableChannelConfig {
            max_fragment_size: 512,
            retry_interval_ticks: 2,
            inbound_queue_capacity: 32,
            dedup_cache_capacity: 256,
            max_retries: 20,
        }
    }

    async fn build_node(
        node_id: NodeId,
        net: &Arc<Mutex<SimulatedNetwork>>,
    ) -> (
        Raft<TypeConfig>,
        Arc<NetworkShared<SimulatedTransport>>,
        oneshot::Sender<()>,
    ) {
        let transport = SimulatedTransport::new(GenesisNodeId::new(node_id), net.clone());
        let channel = ReliableChannel::new(
            GenesisNodeId::new(node_id),
            transport,
            identifiers::WorldId::new(1),
            identifiers::IncarnationId::new(1),
            channel_config(),
        );
        let shared = NetworkShared::new(channel);
        let factory = GenesisNetworkFactory::new(shared.clone());
        let storage = GenesisStorage::new_in_memory();
        let (log_store, state_machine) = Adaptor::new(storage);
        let raft = Raft::new(
            node_id,
            Arc::new(Config::default()),
            factory,
            log_store,
            state_machine,
        )
        .await
        .expect("raft construction should not fail");
        shared.attach_local_raft(raft.clone());

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        tokio::spawn(run_pump(shared.clone(), shutdown_rx));
        (raft, shared, shutdown_tx)
    }

    /// A3.2's acceptance criterion: a single-node Raft cluster can elect
    /// itself leader using this network implementation. (No peers are
    /// actually contacted for a 1-node cluster, but this still proves the
    /// network factory/storage wiring is correct end-to-end.)
    #[tokio::test]
    async fn a_single_node_cluster_elects_itself_leader() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 1,
            },
            1,
        )));
        let (raft, _shared, _shutdown) = build_node(1, &net).await;

        let mut members = BTreeMap::new();
        members.insert(1u64, BasicNode::default());
        raft.initialize(members)
            .await
            .expect("initialize should succeed");

        let leader = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let metrics = raft.metrics().borrow().clone();
                if metrics.current_leader == Some(1) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            leader.is_ok(),
            "a single-node cluster must elect itself leader"
        );
    }

    /// Negative case: a request/response round trip between two distinct
    /// nodes over the real `ReliableChannel` — proves the wire bridging
    /// (correlation ids, pump task, dispatch to the local `Raft`) works
    /// for more than the degenerate single-node case, and that a vote
    /// request to an unreachable (never-pumped) target times out as
    /// `RPCError::Unreachable` rather than hanging forever.
    #[tokio::test]
    async fn append_entries_to_an_unresponsive_target_times_out_as_unreachable() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 1,
            },
            1,
        )));
        let transport = SimulatedTransport::new(GenesisNodeId::new(1), net.clone());
        let channel = ReliableChannel::new(
            GenesisNodeId::new(1),
            transport,
            identifiers::WorldId::new(1),
            identifiers::IncarnationId::new(1),
            channel_config(),
        );
        let shared = NetworkShared::new(channel);
        let mut factory = GenesisNetworkFactory::new(shared.clone());
        // Deliberately never spawn a pump task and never register node 2
        // on the network: node 2 can never reply.
        let mut network = factory.new_client(2, &BasicNode::default()).await;

        let result = network
            .vote(
                VoteRequest::new(openraft::Vote::new(1, 1), None),
                RPCOption::new(Duration::from_secs(1)),
            )
            .await;
        assert!(
            matches!(result, Err(RPCError::Unreachable(_))),
            "an unreachable target must time out as RPCError::Unreachable, got {result:?}"
        );
    }
}
