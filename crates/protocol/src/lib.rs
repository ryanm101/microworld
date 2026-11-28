//! Wire protocol: the message envelope every node-to-node message is
//! wrapped in, plus its versioning and integrity checks.

mod checksum;
mod envelope;

pub use checksum::crc32;
pub use envelope::{Envelope, EnvelopeError, MessageType, PROTOCOL_VERSION};

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::{IncarnationId, NodeId, WorldId};

    fn sample_envelope() -> Envelope {
        Envelope::new(
            WorldId::new(1),
            NodeId::new(1),
            NodeId::new(2),
            IncarnationId::new(1),
            100,
            MessageType::Application,
            0,
            0,
            0,
            1,
            vec![1, 2, 3, 4],
        )
    }

    #[test]
    fn envelope_round_trips_through_postcard_byte_for_byte() {
        let envelope = sample_envelope();
        let bytes = postcard::to_allocvec(&envelope).unwrap();
        let decoded: Envelope = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(envelope, decoded);
    }

    #[test]
    fn freshly_constructed_envelope_passes_verification() {
        let envelope = sample_envelope();
        assert!(envelope.verify().is_ok());
    }

    #[test]
    fn tampered_payload_is_rejected_by_checksum_verification() {
        let mut envelope = sample_envelope();
        envelope.payload.push(0xFF); // mutate after checksum was computed
        let result = envelope.verify();
        assert!(matches!(
            result,
            Err(EnvelopeError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn mismatched_protocol_version_is_rejected() {
        let mut envelope = sample_envelope();
        envelope.protocol_version = PROTOCOL_VERSION + 1;
        let result = envelope.verify();
        assert!(matches!(
            result,
            Err(EnvelopeError::UnsupportedProtocolVersion { .. })
        ));
    }

    #[test]
    fn protocol_version_is_checked_before_checksum() {
        // A stale-version envelope should be rejected for its version,
        // not misreported as a checksum failure, even if the checksum
        // happens to still be valid for the tampered version field.
        let mut envelope = sample_envelope();
        envelope.protocol_version = PROTOCOL_VERSION + 1;
        match envelope.verify() {
            Err(EnvelopeError::UnsupportedProtocolVersion { found, expected }) => {
                assert_eq!(found, PROTOCOL_VERSION + 1);
                assert_eq!(expected, PROTOCOL_VERSION);
            }
            other => panic!("expected UnsupportedProtocolVersion, got {other:?}"),
        }
    }

    #[test]
    fn an_ack_envelope_round_trips_and_verifies_like_any_other() {
        let mut envelope = sample_envelope();
        envelope.message_type = MessageType::Ack;
        envelope.checksum = 0;
        // Recompute via the public API: construct fresh through `new` so
        // the checksum reflects the changed message_type, rather than
        // reaching into a private field.
        let envelope = Envelope::new(
            envelope.world_id,
            envelope.source_node_id,
            envelope.destination_node_id,
            envelope.source_incarnation,
            envelope.message_id,
            MessageType::Ack,
            envelope.sequence_number,
            envelope.simulation_tick,
            envelope.fragment_index,
            envelope.fragment_count,
            envelope.payload,
        );
        let bytes = postcard::to_allocvec(&envelope).unwrap();
        let decoded: Envelope = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, envelope);
        assert!(decoded.verify().is_ok());
    }

    #[test]
    fn deserializing_truncated_envelope_bytes_fails_with_an_error() {
        let envelope = sample_envelope();
        let mut bytes = postcard::to_allocvec(&envelope).unwrap();
        bytes.truncate(bytes.len() / 2);
        let result: Result<Envelope, _> = postcard::from_bytes(&bytes);
        assert!(result.is_err());
    }
}
