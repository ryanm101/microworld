use identifiers::{IncarnationId, NodeId, WorldId};
use serde::{Deserialize, Serialize};

use crate::checksum::crc32;

/// Current wire protocol version. Bump explicitly when the envelope
/// shape or its semantics change in an incompatible way.
pub const PROTOCOL_VERSION: u16 = 1;

/// Placeholder message type set. Concrete variants land as each
/// subsystem (consensus, tick authorization, migration, ...) is built;
/// this is intentionally minimal for task A1.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageType {
    Management,
    Application,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub protocol_version: u16,
    pub world_id: WorldId,
    pub source_node_id: NodeId,
    pub destination_node_id: NodeId,
    pub source_incarnation: IncarnationId,
    pub message_id: u64,
    pub message_type: MessageType,
    pub sequence_number: u64,
    pub simulation_tick: u64,
    pub fragment_index: u16,
    pub fragment_count: u16,
    pub payload: Vec<u8>,
    pub checksum: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    #[error("checksum mismatch: expected {expected:#010x}, computed {computed:#010x}")]
    ChecksumMismatch { expected: u32, computed: u32 },
    #[error("unsupported protocol version {found}, expected {expected}")]
    UnsupportedProtocolVersion { found: u16, expected: u16 },
}

impl Envelope {
    /// Builds an envelope at the current `PROTOCOL_VERSION` and computes
    /// its checksum over every field except the checksum itself.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        world_id: WorldId,
        source_node_id: NodeId,
        destination_node_id: NodeId,
        source_incarnation: IncarnationId,
        message_id: u64,
        message_type: MessageType,
        sequence_number: u64,
        simulation_tick: u64,
        fragment_index: u16,
        fragment_count: u16,
        payload: Vec<u8>,
    ) -> Self {
        let mut envelope = Self {
            protocol_version: PROTOCOL_VERSION,
            world_id,
            source_node_id,
            destination_node_id,
            source_incarnation,
            message_id,
            message_type,
            sequence_number,
            simulation_tick,
            fragment_index,
            fragment_count,
            payload,
            checksum: 0,
        };
        envelope.checksum = envelope.compute_checksum();
        envelope
    }

    fn compute_checksum(&self) -> u32 {
        // Serialize everything except `checksum` (fixed at 0 here) so the
        // checksum never depends on its own prior value.
        let unchecksummed = Self {
            checksum: 0,
            ..self.clone()
        };
        let bytes = postcard::to_allocvec(&unchecksummed).expect("envelope always serializes");
        crc32(&bytes)
    }

    /// Validates protocol compatibility first, then integrity. A stale
    /// protocol version is reported as such even if the checksum happens
    /// to still match, since version mismatch is the more actionable error.
    pub fn verify(&self) -> Result<(), EnvelopeError> {
        if self.protocol_version != PROTOCOL_VERSION {
            return Err(EnvelopeError::UnsupportedProtocolVersion {
                found: self.protocol_version,
                expected: PROTOCOL_VERSION,
            });
        }
        let computed = self.compute_checksum();
        if computed != self.checksum {
            return Err(EnvelopeError::ChecksumMismatch {
                expected: self.checksum,
                computed,
            });
        }
        Ok(())
    }
}
