use crate::fragment::{fragment_message, FragmentReassembler};
use identifiers::{IncarnationId, NodeId, WorldId};
use platform_api::Transport;
use protocol::{Envelope, MessageType};
use std::collections::{HashSet, VecDeque};

#[derive(Debug, Clone, Copy)]
pub struct ReliableChannelConfig {
    pub max_fragment_size: usize,
    pub retry_interval_ticks: u64,
    pub inbound_queue_capacity: usize,
    pub dedup_cache_capacity: usize,
    /// After this many retransmission attempts without an ack, give up
    /// on the send and remove it rather than retrying forever. Without
    /// a bound here, every unique `(destination, message_id)` ever sent
    /// to a peer that never acks (crashed, partitioned, replaced)
    /// accumulates permanently in `pending_outbound` and gets rescanned
    /// and retransmitted on every `advance()` — an unbounded resource
    /// leak whose cost grows with how long the peer stays unreachable,
    /// not a one-time cost. Message expiry was always a named
    /// requirement (SPEC-infrastructure.md §8.4) that this closes.
    pub max_retries: u32,
}

/// A fully reassembled, not-yet-consumed application message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredMessage {
    pub source: NodeId,
    pub message_id: u64,
    pub payload: Vec<u8>,
}

struct PendingSend {
    fragments: Vec<Envelope>,
    next_retry_tick: u64,
    retries_so_far: u32,
}

/// Fixed-capacity FIFO membership set: bounds dedup-tracking memory by
/// evicting the oldest entry once full, rather than growing without limit.
struct BoundedSet<K: Eq + std::hash::Hash + Clone> {
    order: VecDeque<K>,
    members: HashSet<K>,
    capacity: usize,
}

impl<K: Eq + std::hash::Hash + Clone> BoundedSet<K> {
    fn new(capacity: usize) -> Self {
        Self {
            order: VecDeque::new(),
            members: HashSet::new(),
            capacity: capacity.max(1),
        }
    }

    fn contains(&self, key: &K) -> bool {
        self.members.contains(key)
    }

    fn insert(&mut self, key: K) {
        if self.members.contains(&key) {
            return;
        }
        if self.order.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.members.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.members.insert(key);
    }
}

/// Application-level reliable delivery over any `Transport`: fragments
/// outbound messages (`fragment.rs`), reassembles inbound ones, acks
/// completed deliveries, retransmits un-acked sends on a virtual-tick
/// timer, deduplicates redeliveries, and bounds its receive queue with
/// ack-withholding backpressure rather than unbounded growth or silent
/// data loss.
pub struct ReliableChannel<T: Transport> {
    local_node_id: NodeId,
    world_id: WorldId,
    incarnation: IncarnationId,
    transport: T,
    config: ReliableChannelConfig,
    current_tick: u64,
    reassembler: FragmentReassembler,
    pending_outbound: std::collections::HashMap<(NodeId, u64), PendingSend>,
    delivered_dedup: BoundedSet<(NodeId, IncarnationId, u64)>,
    inbound_queue: VecDeque<DeliveredMessage>,
}

impl<T: Transport> ReliableChannel<T> {
    pub fn new(
        local_node_id: NodeId,
        transport: T,
        world_id: WorldId,
        incarnation: IncarnationId,
        config: ReliableChannelConfig,
    ) -> Self {
        Self {
            local_node_id,
            world_id,
            incarnation,
            transport,
            config,
            current_tick: 0,
            reassembler: FragmentReassembler::new(),
            pending_outbound: std::collections::HashMap::new(),
            delivered_dedup: BoundedSet::new(config.dedup_cache_capacity),
            inbound_queue: VecDeque::new(),
        }
    }

    /// Builds the envelope fragments for `payload` addressed to
    /// `destination` under `message_id`, using this channel's identity,
    /// world, and fragment-size settings. Shared by `send` and the
    /// test-only `force_retransmit` so both build fragments identically.
    fn build_fragments(
        &self,
        destination: NodeId,
        message_id: u64,
        payload: &[u8],
    ) -> Vec<Envelope> {
        fragment_message(
            self.world_id,
            self.local_node_id,
            destination,
            self.incarnation,
            message_id,
            MessageType::Application,
            0,
            self.current_tick,
            payload,
            self.config.max_fragment_size,
        )
    }

    /// Fragments and sends `payload` to `destination` under `message_id`,
    /// retrying automatically (via `advance`) until acked.
    pub fn send(&mut self, destination: NodeId, message_id: u64, payload: &[u8]) {
        let fragments = self.build_fragments(destination, message_id, payload);
        self.transmit(destination, &fragments);
        self.pending_outbound.insert(
            (destination, message_id),
            PendingSend {
                fragments,
                next_retry_tick: self.current_tick + self.config.retry_interval_ticks,
                retries_so_far: 0,
            },
        );
    }

    fn transmit(&mut self, destination: NodeId, fragments: &[Envelope]) {
        for fragment in fragments {
            let bytes = postcard::to_allocvec(fragment).expect("envelope always serializes");
            // Best-effort: a send error here (e.g. an unreachable peer)
            // is not fatal — the retry timer will try again later.
            let _ = self.transport.send(destination, &bytes);
        }
    }

    fn send_ack(&mut self, destination: NodeId, message_id: u64) {
        let ack = Envelope::new(
            self.world_id,
            self.local_node_id,
            destination,
            self.incarnation,
            message_id,
            MessageType::Ack,
            0,
            self.current_tick,
            0,
            1,
            Vec::new(),
        );
        let bytes = postcard::to_allocvec(&ack).expect("envelope always serializes");
        let _ = self.transport.send(destination, &bytes);
    }

    /// Drains every packet currently available on the underlying
    /// transport, dispatching acks and fragments.
    pub fn poll_transport(&mut self) {
        while let Some(packet) = self.transport.receive() {
            let envelope: Envelope = match postcard::from_bytes(&packet.payload) {
                Ok(envelope) => envelope,
                Err(_) => continue, // corrupt/foreign bytes: drop
            };
            if envelope.verify().is_err() {
                continue;
            }
            match envelope.message_type {
                MessageType::Ack => {
                    self.pending_outbound
                        .remove(&(envelope.source_node_id, envelope.message_id));
                }
                MessageType::Application => self.handle_application_fragment(envelope),
                MessageType::Management => {
                    // Not this layer's concern yet — later phases (A3+)
                    // will dispatch these to the consensus layer.
                }
            }
        }
    }

    fn handle_application_fragment(&mut self, envelope: Envelope) {
        let source = envelope.source_node_id;
        let message_id = envelope.message_id;
        // Keyed by the sender's incarnation, not just its `NodeId`: a
        // restarted peer's `message_id` counter resets to low numbers,
        // which would otherwise collide with this same peer's stale
        // dedup entries from before the restart and cause its genuinely
        // new messages to be silently treated as already-delivered
        // duplicates (re-acked, never handed to the application).
        let key = (source, envelope.source_incarnation, message_id);

        if self.delivered_dedup.contains(&key) {
            // Already delivered to the application; the sender likely
            // never saw our ack. Re-ack idempotently and do no more work.
            self.send_ack(source, message_id);
            return;
        }

        let Some(payload) = self.reassembler.accept(&envelope) else {
            return; // not yet complete
        };

        if self.inbound_queue.len() >= self.config.inbound_queue_capacity {
            // Backpressure: withhold the ack rather than deliver past
            // capacity or drop the data permanently. The sender's retry
            // timer will resend every fragment; this exact reassembly
            // completes again once queue space is available.
            return;
        }

        self.inbound_queue.push_back(DeliveredMessage {
            source,
            message_id,
            payload,
        });
        self.delivered_dedup.insert(key);
        self.send_ack(source, message_id);
    }

    /// Advances the virtual retry clock, resending any un-acked message
    /// whose retry interval has elapsed — unless it has already been
    /// retried `max_retries` times, in which case it is given up on and
    /// removed instead. Without this bound, a permanently unreachable
    /// peer (crashed, partitioned, replaced) would accumulate one
    /// never-cleaned entry per send attempt forever.
    pub fn advance(&mut self, ticks: u64) {
        self.current_tick += ticks;
        let due: Vec<(NodeId, u64)> = self
            .pending_outbound
            .iter()
            .filter(|(_, pending)| pending.next_retry_tick <= self.current_tick)
            .map(|(key, _)| *key)
            .collect();
        for key @ (destination, _) in due {
            let retries_so_far = self.pending_outbound[&key].retries_so_far;
            if retries_so_far >= self.config.max_retries {
                self.pending_outbound.remove(&key);
                continue;
            }
            let fragments = self.pending_outbound[&key].fragments.clone();
            self.transmit(destination, &fragments);
            if let Some(pending) = self.pending_outbound.get_mut(&key) {
                pending.next_retry_tick = self.current_tick + self.config.retry_interval_ticks;
                pending.retries_so_far += 1;
            }
        }
    }

    pub fn try_receive(&mut self) -> Option<DeliveredMessage> {
        self.inbound_queue.pop_front()
    }

    /// Non-destructive check for [`try_receive_matching`](Self::try_receive_matching):
    /// true if a message matching `source`/`message_id` is queued right
    /// now. Lets a caller confirm a message has arrived before doing
    /// work that must not run twice, then only actually consume it once
    /// that work has durably succeeded.
    pub fn has_matching_inbound(&self, source: NodeId, message_id: u64) -> bool {
        self.inbound_queue
            .iter()
            .any(|message| message.source == source && message.message_id == message_id)
    }

    /// Finds and removes the first queued message matching `source` and
    /// `message_id`, leaving every other queued message untouched (and
    /// in its original relative order) for whichever caller actually
    /// owns it. Unlike [`try_receive`](Self::try_receive), this never
    /// hands a caller a message that wasn't addressed to it — essential
    /// when multiple independent transactions share one channel.
    pub fn try_receive_matching(
        &mut self,
        source: NodeId,
        message_id: u64,
    ) -> Option<DeliveredMessage> {
        let position = self
            .inbound_queue
            .iter()
            .position(|message| message.source == source && message.message_id == message_id)?;
        self.inbound_queue.remove(position)
    }

    pub fn inbound_queue_len(&self) -> usize {
        self.inbound_queue.len()
    }

    pub fn has_pending_outbound(&self, destination: NodeId, message_id: u64) -> bool {
        self.pending_outbound
            .contains_key(&(destination, message_id))
    }

    /// Test-only hook: forces an immediate resend of a message that may
    /// already be acked, to exercise the duplicate-delivery path without
    /// waiting for the retry timer (which only fires for still-pending
    /// sends).
    #[cfg(test)]
    pub fn force_retransmit(&mut self, destination: NodeId, message_id: u64, payload: &[u8]) {
        let fragments = self.build_fragments(destination, message_id, payload);
        self.transmit(destination, &fragments);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulated::{SimulatedNetwork, SimulatedNetworkConfig, SimulatedTransport};
    use identifiers::{IncarnationId, WorldId};
    use std::sync::{Arc, Mutex};

    fn config() -> ReliableChannelConfig {
        ReliableChannelConfig {
            max_fragment_size: 8,
            retry_interval_ticks: 3,
            inbound_queue_capacity: 4,
            dedup_cache_capacity: 16,
            max_retries: 50,
        }
    }

    fn channel(
        node_id: NodeId,
        network: Arc<Mutex<SimulatedNetwork>>,
    ) -> ReliableChannel<SimulatedTransport> {
        channel_with_incarnation(node_id, network, IncarnationId::new(1))
    }

    fn channel_with_incarnation(
        node_id: NodeId,
        network: Arc<Mutex<SimulatedNetwork>>,
        incarnation: IncarnationId,
    ) -> ReliableChannel<SimulatedTransport> {
        ReliableChannel::new(
            node_id,
            SimulatedTransport::new(node_id, network),
            WorldId::new(1),
            incarnation,
            config(),
        )
    }

    /// Drives both channels for up to `max_ticks`, advancing the shared
    /// virtual clock and draining each channel's transport, until no
    /// further progress is possible or `max_ticks` is exhausted.
    fn run_until_idle(
        network: &Arc<Mutex<SimulatedNetwork>>,
        channels: &mut [&mut ReliableChannel<SimulatedTransport>],
        max_ticks: u64,
    ) {
        for _ in 0..max_ticks {
            for channel in channels.iter_mut() {
                channel.poll_transport();
            }
            network.lock().unwrap().advance(1);
            for channel in channels.iter_mut() {
                channel.advance(1);
            }
        }
        for channel in channels.iter_mut() {
            channel.poll_transport();
        }
    }

    #[test]
    fn a_message_is_delivered_exactly_once_with_no_packet_loss() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 1,
            },
            1,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut a = channel(node_a, net.clone());
        let mut b = channel(node_b, net.clone());

        a.send(node_b, 1000, b"hello reliable world");
        run_until_idle(&net, &mut [&mut a, &mut b], 20);

        let delivered = b.try_receive().expect("message should be delivered");
        assert_eq!(delivered.source, node_a);
        assert_eq!(delivered.payload, b"hello reliable world");
        assert!(
            b.try_receive().is_none(),
            "message must not be delivered twice"
        );
        assert!(
            !a.has_pending_outbound(node_b, 1000),
            "sender should have cleared the message once acked"
        );
    }

    #[test]
    fn a_restarted_peers_reused_message_id_is_not_mistaken_for_a_stale_duplicate() {
        // Regression test for a real production incident: `region-node`
        // process restarts reset their local message-id counter to low
        // numbers again. A long-lived receiver's dedup cache must not
        // treat the new incarnation's reused low message-ids as
        // duplicates of the old incarnation's identically-numbered ones
        // — doing so silently re-acks without ever delivering to the
        // application, which stalled Raft catch-up permanently after a
        // container restart in the real cluster.
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 1,
            },
            1,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut b = channel(node_b, net.clone());

        {
            let mut a = channel_with_incarnation(node_a, net.clone(), IncarnationId::new(1));
            a.send(node_b, 1, b"first incarnation's message");
            run_until_idle(&net, &mut [&mut a, &mut b], 20);
        }
        let first = b.try_receive().expect("first message should be delivered");
        assert_eq!(first.payload, b"first incarnation's message");

        // `node_a` "restarts": a brand new channel, same node id, a
        // strictly greater incarnation, and its message-id counter back
        // at 1 — the exact collision a bare `(NodeId, u64)` dedup key
        // would wrongly treat as the message just received above.
        let mut a_restarted = channel_with_incarnation(node_a, net.clone(), IncarnationId::new(2));
        a_restarted.send(node_b, 1, b"second incarnation's message");
        run_until_idle(&net, &mut [&mut a_restarted, &mut b], 20);

        let second = b
            .try_receive()
            .expect("the restarted peer's message must still be delivered, not silently dropped as a stale duplicate");
        assert_eq!(second.payload, b"second incarnation's message");
    }

    #[test]
    fn a_message_eventually_arrives_exactly_once_despite_packet_loss() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.4,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 1,
            },
            99,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut a = channel(node_a, net.clone());
        let mut b = channel(node_b, net.clone());

        a.send(node_b, 2000, b"survives packet loss");
        // Generous tick budget: retry_interval=3, 40% loss, single
        // fragment — should converge well within this many retries.
        run_until_idle(&net, &mut [&mut a, &mut b], 500);

        let delivered = b.try_receive().expect("message should eventually arrive");
        assert_eq!(delivered.payload, b"survives packet loss");
        assert!(
            b.try_receive().is_none(),
            "retransmissions under loss must not cause duplicate delivery"
        );
    }

    #[test]
    fn a_retransmitted_duplicate_is_not_delivered_twice_to_the_application() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 0,
            },
            1,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut a = channel(node_a, net.clone());
        let mut b = channel(node_b, net.clone());

        a.send(node_b, 3000, b"dup check");
        // Let it fully deliver and ack once.
        run_until_idle(&net, &mut [&mut a, &mut b], 10);
        assert!(b.try_receive().is_some());

        // Force a duplicate at the wire level: resend the exact same
        // fragments again, simulating a retransmission that raced with
        // (or followed) a delivered ack — e.g. the ack itself was lost
        // after the sender had already scheduled one more retry.
        a.force_retransmit(node_b, 3000, b"dup check");
        run_until_idle(&net, &mut [&mut a, &mut b], 10);

        assert!(
            b.try_receive().is_none(),
            "a duplicate redelivery of an already-delivered message must not reach the app layer again"
        );
    }

    #[test]
    fn try_receive_matching_only_takes_the_message_it_was_asked_for() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 0,
            },
            7,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let node_c = NodeId::new(3);
        let mut a = channel(node_a, net.clone());
        let mut b = channel(node_b, net.clone());
        let mut c = channel(node_c, net.clone());

        a.send(node_c, 1, b"from a");
        b.send(node_c, 1, b"from b"); // deliberately colliding message_id
        run_until_idle(&net, &mut [&mut a, &mut b, &mut c], 10);

        // Asking for node_a's message must not disturb node_b's, even
        // though it shares the same message_id and is already queued.
        assert!(
            !c.has_matching_inbound(node_b, 2),
            "no message with this id exists yet from b"
        );
        assert!(c.has_matching_inbound(node_a, 1));
        assert!(c.has_matching_inbound(node_b, 1));

        let from_a = c
            .try_receive_matching(node_a, 1)
            .expect("a's message should be present");
        assert_eq!(from_a.payload, b"from a");

        // b's message must still be there, untouched by a's removal.
        assert!(c.has_matching_inbound(node_b, 1));
        let from_b = c
            .try_receive_matching(node_b, 1)
            .expect("b's message should still be present");
        assert_eq!(from_b.payload, b"from b");

        assert!(c.try_receive().is_none(), "queue should now be empty");
    }

    #[test]
    fn the_inbound_queue_never_exceeds_its_configured_capacity() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 0,
            },
            1,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut a = channel(node_a, net.clone()); // inbound_queue_capacity == 4
        let mut b = channel(node_b, net.clone());

        // Send far more distinct messages than the queue can hold,
        // without draining `b` in between.
        for message_id in 0..20u64 {
            a.send(node_b, message_id, format!("msg-{message_id}").as_bytes());
        }
        run_until_idle(&net, &mut [&mut a, &mut b], 10);

        assert!(
            b.inbound_queue_len() <= 4,
            "inbound queue must never exceed its configured capacity, got {}",
            b.inbound_queue_len()
        );

        // Backpressure must not be permanent data loss: draining and
        // continuing to run lets the remaining messages arrive over time.
        let mut delivered_count = 0;
        for _ in 0..50 {
            while let Some(_msg) = b.try_receive() {
                delivered_count += 1;
            }
            run_until_idle(&net, &mut [&mut a, &mut b], 10);
        }
        while let Some(_msg) = b.try_receive() {
            delivered_count += 1;
        }
        assert_eq!(
            delivered_count, 20,
            "every message should eventually be delivered once queue space frees up"
        );
    }

    /// Root-cause regression test for a real production hazard found
    /// while investigating a reported slow/hanging convergence after a
    /// node rejoins a cluster: `pending_outbound` was keyed by
    /// `(destination, message_id)` with a *fresh, unique* `message_id`
    /// per call (correlation ids from `consensus::NetworkShared`), and
    /// nothing ever removed an entry except receiving its ack. Against
    /// a destination that never acks (crashed, partitioned, or simply
    /// gone), every single send — e.g. one Raft heartbeat per
    /// `heartbeat_interval`, sent for as long as that peer remains a
    /// known cluster member — added a permanent entry that was retried
    /// forever. Over a long-running cluster with an unreachable peer,
    /// this grows `pending_outbound` and the per-`advance()` retry scan
    /// without bound, which is exactly the kind of accumulating cost
    /// that would make "a node that sat out longer takes longer to
    /// reconcile" true for the wrong reason — not slow consensus
    /// convergence, but a transport-layer resource leak silently
    /// degrading the whole node over time.
    #[test]
    fn unacked_sends_to_a_permanently_unreachable_peer_are_eventually_given_up_on() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.0,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 1,
            },
            1,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut a = channel(node_a, net.clone());
        // `b` is never constructed/polled at all — modeling a peer
        // that's crashed, not just slow, so no ack will ever arrive no
        // matter how long we wait.

        a.send(node_b, 9000, b"nobody is listening");
        assert!(a.has_pending_outbound(node_b, 9000));

        // Advance far past any reasonable number of retries.
        for _ in 0..1000 {
            a.poll_transport();
            a.advance(1);
        }

        assert!(
            !a.has_pending_outbound(node_b, 9000),
            "a send to a peer that never acks must eventually be given up on and removed, \
             not retried forever"
        );
    }

    /// Companion to the above: a destination that *does* ack well within
    /// the retry budget must not be prematurely given up on — expiry is
    /// about bounding the cost of a truly dead peer, not shortening the
    /// patience extended to a merely slow/lossy one.
    #[test]
    fn a_destination_that_eventually_acks_within_budget_still_receives_its_message() {
        let net = Arc::new(Mutex::new(SimulatedNetwork::new(
            SimulatedNetworkConfig {
                loss_probability: 0.5,
                duplication_probability: 0.0,
                latency_min_ticks: 0,
                latency_max_ticks: 1,
            },
            7,
        )));
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut a = channel(node_a, net.clone());
        let mut b = channel(node_b, net.clone());

        a.send(node_b, 9500, b"slow but alive");
        run_until_idle(&net, &mut [&mut a, &mut b], 500);

        let delivered = b
            .try_receive()
            .expect("a merely lossy peer must still get it");
        assert_eq!(delivered.payload, b"slow but alive");
        assert!(
            !a.has_pending_outbound(node_b, 9500),
            "once acked, the entry must be cleared just like before this change"
        );
    }
}
