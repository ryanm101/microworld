use identifiers::NodeId;
use platform_api::{NetworkPacket, Transport, TransportError};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Deterministic xorshift64* PRNG. Hand-rolled (like `protocol`'s CRC-32)
/// rather than pulling in `rand`: fault injection only needs a stable,
/// seedable stream of numbers, not a cryptographic or statistically
/// rigorous generator.
struct DeterministicRng(u64);

impl DeterministicRng {
    fn new(seed: u64) -> Self {
        // xorshift64* degenerates at a zero state; any non-zero seed works.
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform float in `[0, 1)`.
    fn next_probability(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform integer in `[min, max]` inclusive.
    fn next_range(&mut self, min: u32, max: u32) -> u32 {
        if min >= max {
            return min;
        }
        let span = u64::from(max - min) + 1;
        min + (self.next_u64() % span) as u32
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SimulatedNetworkConfig {
    pub loss_probability: f64,
    pub duplication_probability: f64,
    pub latency_min_ticks: u32,
    pub latency_max_ticks: u32,
}

struct PendingPacket {
    source: NodeId,
    payload: Vec<u8>,
    release_tick: u64,
}

/// Unordered pair, so `partition(a, b)` blocks traffic in both directions
/// without the caller having to register `(a, b)` and `(b, a)` separately.
fn unordered_pair(a: NodeId, b: NodeId) -> (NodeId, NodeId) {
    if a.value() <= b.value() {
        (a, b)
    } else {
        (b, a)
    }
}

/// Shared in-memory network connecting any number of `SimulatedTransport`
/// handles. Owns a virtual clock (`advance`) so tests control delivery
/// timing explicitly instead of depending on wall-clock sleeps.
pub struct SimulatedNetwork {
    config: SimulatedNetworkConfig,
    rng: DeterministicRng,
    current_tick: u64,
    inboxes: HashMap<NodeId, Vec<PendingPacket>>,
    partitions: HashSet<(NodeId, NodeId)>,
}

impl SimulatedNetwork {
    pub fn new(config: SimulatedNetworkConfig, seed: u64) -> Self {
        Self {
            config,
            rng: DeterministicRng::new(seed),
            current_tick: 0,
            inboxes: HashMap::new(),
            partitions: HashSet::new(),
        }
    }

    pub fn partition(&mut self, a: NodeId, b: NodeId) {
        self.partitions.insert(unordered_pair(a, b));
    }

    pub fn heal(&mut self, a: NodeId, b: NodeId) {
        self.partitions.remove(&unordered_pair(a, b));
    }

    /// Advances the virtual clock, making packets whose latency has
    /// elapsed visible to `receive`.
    pub fn advance(&mut self, ticks: u64) {
        self.current_tick += ticks;
    }

    fn is_partitioned(&self, a: NodeId, b: NodeId) -> bool {
        self.partitions.contains(&unordered_pair(a, b))
    }

    fn enqueue(&mut self, source: NodeId, destination: NodeId, payload: &[u8]) {
        if self.is_partitioned(source, destination) {
            return;
        }
        if self.rng.next_probability() < self.config.loss_probability {
            return;
        }

        let mut copies = 1;
        if self.rng.next_probability() < self.config.duplication_probability {
            copies += 1;
        }
        for _ in 0..copies {
            let delay = u64::from(
                self.rng
                    .next_range(self.config.latency_min_ticks, self.config.latency_max_ticks),
            );
            self.inboxes
                .entry(destination)
                .or_default()
                .push(PendingPacket {
                    source,
                    payload: payload.to_vec(),
                    release_tick: self.current_tick + delay,
                });
        }
    }

    fn dequeue_ready(&mut self, node: NodeId) -> Option<NetworkPacket> {
        let inbox = self.inboxes.get_mut(&node)?;
        let now = self.current_tick;
        let ready_index = inbox.iter().position(|p| p.release_tick <= now)?;
        let packet = inbox.remove(ready_index);
        Some(NetworkPacket {
            source: packet.source,
            payload: packet.payload,
        })
    }
}

/// `Transport` handle bound to one `NodeId`, backed by a shared
/// `SimulatedNetwork`. Cloning the `Arc` (not the transport) is how
/// multiple nodes connect to the same simulated medium.
pub struct SimulatedTransport {
    node_id: NodeId,
    network: Arc<Mutex<SimulatedNetwork>>,
}

impl SimulatedTransport {
    pub fn new(node_id: NodeId, network: Arc<Mutex<SimulatedNetwork>>) -> Self {
        Self { node_id, network }
    }
}

impl Transport for SimulatedTransport {
    fn send(&mut self, destination: NodeId, packet: &[u8]) -> Result<(), TransportError> {
        self.network
            .lock()
            .expect("simulated network mutex should never be poisoned in tests")
            .enqueue(self.node_id, destination, packet);
        Ok(())
    }

    fn receive(&mut self) -> Option<NetworkPacket> {
        self.network
            .lock()
            .expect("simulated network mutex should never be poisoned in tests")
            .dequeue_ready(self.node_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::NodeId;
    use platform_api::Transport;
    use std::sync::{Arc, Mutex};

    fn network(config: SimulatedNetworkConfig, seed: u64) -> Arc<Mutex<SimulatedNetwork>> {
        Arc::new(Mutex::new(SimulatedNetwork::new(config, seed)))
    }

    fn no_fault_config() -> SimulatedNetworkConfig {
        SimulatedNetworkConfig {
            loss_probability: 0.0,
            duplication_probability: 0.0,
            latency_min_ticks: 0,
            latency_max_ticks: 0,
        }
    }

    #[test]
    fn zero_percent_loss_delivers_every_packet() {
        let net = network(no_fault_config(), 1);
        let mut a = SimulatedTransport::new(NodeId::new(1), net.clone());
        let mut b = SimulatedTransport::new(NodeId::new(2), net.clone());

        for i in 0..1000u32 {
            a.send(NodeId::new(2), &i.to_le_bytes()).unwrap();
        }
        net.lock().unwrap().advance(1);

        let mut received = 0;
        while b.receive().is_some() {
            received += 1;
        }
        assert_eq!(received, 1000);
    }

    #[test]
    fn hundred_percent_loss_delivers_nothing() {
        let config = SimulatedNetworkConfig {
            loss_probability: 1.0,
            ..no_fault_config()
        };
        let net = network(config, 1);
        let mut a = SimulatedTransport::new(NodeId::new(1), net.clone());
        let mut b = SimulatedTransport::new(NodeId::new(2), net.clone());

        for i in 0..1000u32 {
            a.send(NodeId::new(2), &i.to_le_bytes()).unwrap();
        }
        net.lock().unwrap().advance(1);

        assert!(b.receive().is_none());
    }

    #[test]
    fn mid_range_loss_rate_is_within_statistical_tolerance_for_a_fixed_seed() {
        let config = SimulatedNetworkConfig {
            loss_probability: 0.5,
            ..no_fault_config()
        };
        let net = network(config, 42);
        let mut a = SimulatedTransport::new(NodeId::new(1), net.clone());
        let mut b = SimulatedTransport::new(NodeId::new(2), net.clone());

        for i in 0..1000u32 {
            a.send(NodeId::new(2), &i.to_le_bytes()).unwrap();
        }
        net.lock().unwrap().advance(1);

        let mut received = 0;
        while b.receive().is_some() {
            received += 1;
        }
        // Deterministic given the seed, so this is reproducible, not flaky.
        // Wide band because we're sanity-checking "loss roughly applies",
        // not pinning an exact RNG output sequence.
        assert!(
            (350..=650).contains(&received),
            "expected roughly half of 1000 packets to survive 50% loss, got {received}"
        );
    }

    #[test]
    fn partitioned_peers_never_exchange_packets_regardless_of_loss_probability() {
        let config = SimulatedNetworkConfig {
            loss_probability: 0.0, // isolate: only the partition should cause drops
            ..no_fault_config()
        };
        let net = network(config, 7);
        net.lock()
            .unwrap()
            .partition(NodeId::new(1), NodeId::new(2));
        let mut a = SimulatedTransport::new(NodeId::new(1), net.clone());
        let mut b = SimulatedTransport::new(NodeId::new(2), net.clone());

        for _ in 0..100 {
            a.send(NodeId::new(2), b"blocked").unwrap();
        }
        net.lock().unwrap().advance(1);

        assert!(b.receive().is_none());
    }

    #[test]
    fn healing_a_partition_allows_subsequent_packets_through() {
        let net = network(no_fault_config(), 3);
        net.lock()
            .unwrap()
            .partition(NodeId::new(1), NodeId::new(2));
        let mut a = SimulatedTransport::new(NodeId::new(1), net.clone());
        let mut b = SimulatedTransport::new(NodeId::new(2), net.clone());

        a.send(NodeId::new(2), b"dropped").unwrap();
        net.lock().unwrap().advance(1);
        assert!(b.receive().is_none());

        net.lock().unwrap().heal(NodeId::new(1), NodeId::new(2));
        a.send(NodeId::new(2), b"delivered").unwrap();
        net.lock().unwrap().advance(1);
        let packet = b.receive().expect("healed partition should allow delivery");
        assert_eq!(packet.payload, b"delivered");
    }

    #[test]
    fn full_duplication_probability_delivers_a_packet_twice() {
        let config = SimulatedNetworkConfig {
            duplication_probability: 1.0,
            ..no_fault_config()
        };
        let net = network(config, 5);
        let mut a = SimulatedTransport::new(NodeId::new(1), net.clone());
        let mut b = SimulatedTransport::new(NodeId::new(2), net.clone());

        a.send(NodeId::new(2), b"dup-me").unwrap();
        net.lock().unwrap().advance(1);

        let first = b.receive().expect("first delivery");
        let second = b.receive().expect("duplicated delivery");
        assert_eq!(first.payload, b"dup-me");
        assert_eq!(second.payload, b"dup-me");
        assert!(b.receive().is_none(), "should not triplicate");
    }

    #[test]
    fn a_packet_is_not_visible_before_its_latency_has_elapsed() {
        let config = SimulatedNetworkConfig {
            latency_min_ticks: 5,
            latency_max_ticks: 5,
            ..no_fault_config()
        };
        let net = network(config, 9);
        let mut a = SimulatedTransport::new(NodeId::new(1), net.clone());
        let mut b = SimulatedTransport::new(NodeId::new(2), net.clone());

        a.send(NodeId::new(2), b"delayed").unwrap();
        net.lock().unwrap().advance(4);
        assert!(
            b.receive().is_none(),
            "packet should not arrive before its latency elapses"
        );

        net.lock().unwrap().advance(1); // total elapsed ticks: 5
        let packet = b
            .receive()
            .expect("packet should arrive once latency elapses");
        assert_eq!(packet.payload, b"delayed");
    }
}
