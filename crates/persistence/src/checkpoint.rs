use identifiers::{CheckpointId, WorldId};
use protocol::crc32;

/// Bumped whenever `Checkpoint`'s fields change shape. Phase B will add
/// population state additively; this stays stable so old infra-only
/// checkpoints remain distinguishable from population-inclusive ones.
pub const CHECKPOINT_SCHEMA_VERSION: u16 = 1;

/// A regional (or, for infra-only state, world-level) checkpoint: an
/// opaque, schema-versioned, checksummed snapshot. `payload` is whatever
/// the caller needs restorable — for Phase A that's the serialized
/// `ManagementState`; later phases append population state to it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub schema_version: u16,
    pub checkpoint_id: CheckpointId,
    pub world_id: WorldId,
    pub captured_tick: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckpointError {
    #[error("checksum mismatch: expected {expected:#010x}, computed {computed:#010x} — the checkpoint is corrupt")]
    ChecksumMismatch { expected: u32, computed: u32 },
    #[error("schema version {found} is not supported here (expected {expected})")]
    UnsupportedSchemaVersion { found: u16, expected: u16 },
    #[error("failed to decode checkpoint bytes: {message}")]
    Decode { message: String },
}

impl Checkpoint {
    pub fn new(
        checkpoint_id: CheckpointId,
        world_id: WorldId,
        captured_tick: u64,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            schema_version: CHECKPOINT_SCHEMA_VERSION,
            checkpoint_id,
            world_id,
            captured_tick,
            payload,
        }
    }

    /// Serializes to `postcard` bytes with a trailing little-endian
    /// CRC-32 covering everything before it.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut body = postcard::to_allocvec(self).expect("Checkpoint always serializes");
        let checksum = crc32(&body);
        body.extend_from_slice(&checksum.to_le_bytes());
        body
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CheckpointError> {
        if bytes.len() < 4 {
            return Err(CheckpointError::Decode {
                message: "too short to contain a trailing checksum".to_string(),
            });
        }
        let (body, checksum_bytes) = bytes.split_at(bytes.len() - 4);
        let expected = u32::from_le_bytes(
            checksum_bytes
                .try_into()
                .expect("split_at(len - 4) always yields a 4-byte tail"),
        );
        let computed = crc32(body);
        if expected != computed {
            return Err(CheckpointError::ChecksumMismatch { expected, computed });
        }

        let checkpoint: Checkpoint =
            postcard::from_bytes(body).map_err(|err| CheckpointError::Decode {
                message: err.to_string(),
            })?;

        if checkpoint.schema_version != CHECKPOINT_SCHEMA_VERSION {
            return Err(CheckpointError::UnsupportedSchemaVersion {
                found: checkpoint.schema_version,
                expected: CHECKPOINT_SCHEMA_VERSION,
            });
        }

        Ok(checkpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Checkpoint {
        Checkpoint::new(
            CheckpointId::new(1),
            WorldId::new(99),
            42,
            vec![1, 2, 3, 4, 5],
        )
    }

    #[test]
    fn a_checkpoint_round_trips_through_bytes_identically() {
        let checkpoint = sample();
        let bytes = checkpoint.to_bytes();
        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, checkpoint);
    }

    #[test]
    fn a_corrupted_byte_in_the_body_is_detected_via_checksum_mismatch() {
        let mut bytes = sample().to_bytes();
        let flip_index = 2; // somewhere in the postcard-encoded body, not the checksum tail
        bytes[flip_index] ^= 0xFF;
        let result = Checkpoint::from_bytes(&bytes);
        assert!(matches!(
            result,
            Err(CheckpointError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn truncated_bytes_fail_to_decode_rather_than_panicking() {
        let bytes = sample().to_bytes();
        let truncated = &bytes[..bytes.len() - 2];
        let result = Checkpoint::from_bytes(truncated);
        assert!(result.is_err());
    }

    #[test]
    fn an_empty_byte_slice_is_rejected_cleanly() {
        let result = Checkpoint::from_bytes(&[]);
        assert!(matches!(result, Err(CheckpointError::Decode { .. })));
    }

    #[test]
    fn a_future_schema_version_is_rejected_even_with_a_correct_checksum() {
        let mut checkpoint = sample();
        checkpoint.schema_version = CHECKPOINT_SCHEMA_VERSION + 1;
        let bytes = checkpoint.to_bytes(); // checksum computed over the *bumped* version, so it's "valid" on the wire
        let result = Checkpoint::from_bytes(&bytes);
        assert!(matches!(
            result,
            Err(CheckpointError::UnsupportedSchemaVersion { found, .. }) if found == CHECKPOINT_SCHEMA_VERSION + 1
        ));
    }
}
