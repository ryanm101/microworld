use identifiers::NodeId;

/// A packet as delivered to the receiving side: who it came from and the
/// raw application bytes. Framing (envelope, checksum, fragmentation) is
/// the caller's responsibility, not the transport's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkPacket {
    pub source: NodeId,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    #[error("destination {destination:?} is unreachable")]
    Unreachable { destination: NodeId },
    #[error("packet of {size} bytes exceeds the maximum of {max} bytes")]
    PacketTooLarge { size: usize, max: usize },
}

/// Platform-independent send/receive boundary. Linux (UDP), ESP32
/// (ESP-NOW), and the in-memory simulated transport all implement this
/// the same way, so everything above it is platform-agnostic.
pub trait Transport {
    fn send(&mut self, destination: NodeId, packet: &[u8]) -> Result<(), TransportError>;
    fn receive(&mut self) -> Option<NetworkPacket>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::NodeId;

    /// A minimal mock proving the trait is actually implementable and
    /// usable, not just definable.
    struct LoopbackTransport {
        inbox: Vec<NetworkPacket>,
        fail_next_send: bool,
    }

    impl Transport for LoopbackTransport {
        fn send(&mut self, destination: NodeId, packet: &[u8]) -> Result<(), TransportError> {
            if self.fail_next_send {
                self.fail_next_send = false;
                return Err(TransportError::Unreachable { destination });
            }
            self.inbox.push(NetworkPacket {
                source: destination,
                payload: packet.to_vec(),
            });
            Ok(())
        }

        fn receive(&mut self) -> Option<NetworkPacket> {
            self.inbox.pop()
        }
    }

    #[test]
    fn a_mock_transport_satisfies_the_trait_and_round_trips_a_packet() {
        let mut transport = LoopbackTransport {
            inbox: Vec::new(),
            fail_next_send: false,
        };
        transport.send(NodeId::new(1), b"hello").unwrap();
        let received = transport.receive().expect("packet should be queued");
        assert_eq!(received.payload, b"hello");
    }

    #[test]
    fn receive_on_an_empty_transport_returns_none() {
        let mut transport = LoopbackTransport {
            inbox: Vec::new(),
            fail_next_send: false,
        };
        assert!(transport.receive().is_none());
    }

    #[test]
    fn a_send_error_is_propagated_to_the_caller_not_swallowed() {
        let mut transport = LoopbackTransport {
            inbox: Vec::new(),
            fail_next_send: true,
        };
        let result = transport.send(NodeId::new(2), b"will fail");
        assert!(matches!(
            result,
            Err(TransportError::Unreachable { destination }) if destination == NodeId::new(2)
        ));
    }
}
