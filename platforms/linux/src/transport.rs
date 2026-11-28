use identifiers::NodeId;
use platform_api::{NetworkPacket, Transport, TransportError};
use std::collections::HashMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};

/// Practical IPv4 UDP payload ceiling. Real ESP-NOW framing is far
/// smaller (see `SPEC-infrastructure.md` §8.2); this is a Linux-specific
/// sanity bound, not a cross-platform MTU guarantee.
pub const MAX_UDP_PAYLOAD: usize = 65_507;

/// `Transport` over UDP sockets. Peers are identified by `NodeId`, which
/// this transport maps to/from `SocketAddr` via an explicit registration
/// step — UDP itself knows nothing about node identity.
pub struct UdpTransport {
    socket: UdpSocket,
    peer_addresses: HashMap<NodeId, SocketAddr>,
    known_senders: HashMap<SocketAddr, NodeId>,
}

impl UdpTransport {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            peer_addresses: HashMap::new(),
            known_senders: HashMap::new(),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.socket
            .local_addr()
            .expect("a bound socket always has a local address")
    }

    /// Registers a peer's address under both maps: outgoing `send()`
    /// looks up `destination` here, and incoming `receive()` uses the
    /// same address to attribute a datagram back to a `NodeId`.
    pub fn register_peer(&mut self, node_id: NodeId, addr: SocketAddr) {
        self.peer_addresses.insert(node_id, addr);
        self.known_senders.insert(addr, node_id);
    }
}

impl Transport for UdpTransport {
    fn send(&mut self, destination: NodeId, packet: &[u8]) -> Result<(), TransportError> {
        if packet.len() > MAX_UDP_PAYLOAD {
            return Err(TransportError::PacketTooLarge {
                size: packet.len(),
                max: MAX_UDP_PAYLOAD,
            });
        }
        let addr = self
            .peer_addresses
            .get(&destination)
            .copied()
            .ok_or(TransportError::Unreachable { destination })?;
        self.socket
            .send_to(packet, addr)
            .map_err(|_| TransportError::Unreachable { destination })?;
        Ok(())
    }

    fn receive(&mut self) -> Option<NetworkPacket> {
        let mut buf = [0u8; 65_536];
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((len, from)) => match self.known_senders.get(&from) {
                    Some(&source) => {
                        return Some(NetworkPacket {
                            source,
                            payload: buf[..len].to_vec(),
                        });
                    }
                    // Datagram from a peer we never registered: drop it
                    // and keep draining the socket rather than surfacing
                    // a packet with no trustworthy source identity.
                    None => continue,
                },
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return None,
                Err(_) => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::NodeId;
    use platform_api::{Transport, TransportError};
    use std::net::{SocketAddr, UdpSocket};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    fn local_addr(transport: &UdpTransport) -> SocketAddr {
        transport.local_addr()
    }

    /// Non-blocking UDP delivery on loopback is effectively immediate, but
    /// still async relative to send() returning — poll briefly rather than
    /// assuming the first receive() call sees it.
    fn receive_with_retry(transport: &mut UdpTransport) -> Option<platform_api::NetworkPacket> {
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if let Some(packet) = transport.receive() {
                return Some(packet);
            }
            if Instant::now() >= deadline {
                return None;
            }
            sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn two_transports_exchange_a_round_trip_on_loopback() {
        let node_a = NodeId::new(1);
        let node_b = NodeId::new(2);
        let mut a = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut b = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr_a = local_addr(&a);
        let addr_b = local_addr(&b);
        a.register_peer(node_b, addr_b);
        b.register_peer(node_a, addr_a);

        a.send(node_b, b"hello from a").unwrap();

        let received = receive_with_retry(&mut b).expect("b should receive a's packet");
        assert_eq!(received.source, node_a);
        assert_eq!(received.payload, b"hello from a");
    }

    #[test]
    fn two_transports_exchange_a_real_envelope_round_trip() {
        use identifiers::{IncarnationId, WorldId};
        use protocol::{Envelope, MessageType};

        let node_a = NodeId::new(10);
        let node_b = NodeId::new(20);
        let mut a = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut b = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        a.register_peer(node_b, local_addr(&b));
        b.register_peer(node_a, local_addr(&a));

        let sent_envelope = Envelope::new(
            WorldId::new(1),
            node_a,
            node_b,
            IncarnationId::new(1),
            42,
            MessageType::Application,
            0,
            0,
            0,
            1,
            vec![9, 8, 7],
        );
        let bytes = postcard::to_allocvec(&sent_envelope).unwrap();
        a.send(node_b, &bytes).unwrap();

        let received = receive_with_retry(&mut b).expect("envelope bytes should arrive");
        let decoded: Envelope = postcard::from_bytes(&received.payload).unwrap();
        assert_eq!(decoded, sent_envelope);
        assert!(decoded.verify().is_ok());
    }

    #[test]
    fn sending_to_an_unregistered_peer_is_rejected_not_silently_dropped() {
        let mut a = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let unknown = NodeId::new(999);
        let result = a.send(unknown, b"nobody home");
        assert!(matches!(
            result,
            Err(TransportError::Unreachable { destination }) if destination == unknown
        ));
    }

    #[test]
    fn oversized_packet_is_rejected_before_being_sent() {
        let node_b = NodeId::new(2);
        let mut a = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let b = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        a.register_peer(node_b, local_addr(&b));

        let oversized = vec![0u8; MAX_UDP_PAYLOAD + 1];
        let result = a.send(node_b, &oversized);
        assert!(matches!(
            result,
            Err(TransportError::PacketTooLarge { size, max })
                if size == MAX_UDP_PAYLOAD + 1 && max == MAX_UDP_PAYLOAD
        ));
    }

    #[test]
    fn a_datagram_from_an_unregistered_sender_is_dropped_not_misattributed() {
        let mut b = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr_b = local_addr(&b);

        // A raw, unregistered socket sends directly to b — b has no entry
        // for this sender's address in its peer table.
        let stray = UdpSocket::bind("127.0.0.1:0").unwrap();
        stray.send_to(b"from an unknown peer", addr_b).unwrap();
        // Give the stray datagram time to arrive, then confirm it was
        // dropped (not surfaced with a bogus source) rather than just
        // asserting None immediately, which could pass for the wrong reason.
        sleep(Duration::from_millis(50));
        assert!(b.receive().is_none());

        // A legitimate, registered peer's packet afterward still arrives —
        // proving the drop above didn't corrupt b's receive state.
        let node_a = NodeId::new(1);
        let mut a = UdpTransport::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        b.register_peer(node_a, local_addr(&a));
        a.register_peer(NodeId::new(2), addr_b);
        a.send(NodeId::new(2), b"still works").unwrap();

        let received = receive_with_retry(&mut b).expect("legitimate packet should still arrive");
        assert_eq!(received.source, node_a);
        assert_eq!(received.payload, b"still works");
    }
}
