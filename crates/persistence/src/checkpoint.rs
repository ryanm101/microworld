use identifiers::{CheckpointId, WorldId};
use identifiers::{IndividualId, RegionId};
use protocol::crc32;

/// `Checkpoint`'s own Rust-level field shape hasn't changed since Phase
/// A (it's still an opaque, checksummed `payload: Vec<u8>` envelope) —
/// but `schema_version` does double duty as the discriminator for what
/// convention `payload`'s *bytes* follow, so old infra-only checkpoints
/// stay distinguishable from population-inclusive ones without any
/// payload-sniffing (postcard isn't self-describing; sniffing would be
/// unsafe). A checkpoint stamped `INFRA_ONLY_SCHEMA_VERSION` has
/// `payload` = raw serialized `ManagementState` bytes, unchanged from
/// Phase A. A checkpoint stamped `POPULATION_SCHEMA_VERSION` has
/// `payload` = a serialized [`RegionalPayload`] (see below), which
/// itself still carries the management state bytes plus a population.
pub const INFRA_ONLY_SCHEMA_VERSION: u16 = 1;

/// Deprecated alias for [`INFRA_ONLY_SCHEMA_VERSION`] — kept so
/// `Checkpoint::new`'s existing Phase A call sites (and their stamped
/// bytes) are untouched by this change.
pub const CHECKPOINT_SCHEMA_VERSION: u16 = INFRA_ONLY_SCHEMA_VERSION;

/// `payload` is a serialized [`RegionalPayload`] — introduced in Phase
/// B (B4.4) to additively carry individual/brain/genome/memory state
/// alongside the management state, without changing
/// [`INFRA_ONLY_SCHEMA_VERSION`]'s meaning or breaking any checkpoint
/// already written under it.
pub const POPULATION_SCHEMA_VERSION: u16 = 2;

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
    #[error("schema version {found} is not supported here (supported: {supported:?})")]
    UnsupportedSchemaVersion { found: u16, supported: Vec<u16> },
    #[error("failed to decode checkpoint bytes: {message}")]
    Decode { message: String },
    #[error(
        "checkpoint is schema version {found}, not {POPULATION_SCHEMA_VERSION} — it has no population payload to decode"
    )]
    NotAPopulationCheckpoint { found: u16 },
}

/// All schema versions this build knows how to decode. Order doesn't
/// matter; this is a membership check, not a range.
const SUPPORTED_SCHEMA_VERSIONS: [u16; 2] = [INFRA_ONLY_SCHEMA_VERSION, POPULATION_SCHEMA_VERSION];

impl Checkpoint {
    /// Builds an infra-only checkpoint, `payload` being exactly the raw
    /// bytes the caller passes (Phase A's original, unchanged
    /// behavior — e.g. serialized `ManagementState`).
    pub fn new(
        checkpoint_id: CheckpointId,
        world_id: WorldId,
        captured_tick: u64,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            schema_version: INFRA_ONLY_SCHEMA_VERSION,
            checkpoint_id,
            world_id,
            captured_tick,
            payload,
        }
    }

    /// Builds a population-inclusive checkpoint: `payload` is a
    /// serialized [`RegionalPayload`] wrapping both the management
    /// state bytes and the population, stamped
    /// [`POPULATION_SCHEMA_VERSION`] so a reader knows how to interpret
    /// `payload` without guessing.
    pub fn new_with_population(
        checkpoint_id: CheckpointId,
        world_id: WorldId,
        captured_tick: u64,
        management_state: Vec<u8>,
        population: Vec<IndividualRecord>,
    ) -> Self {
        let regional_payload = RegionalPayload {
            management_state,
            population,
        };
        let payload =
            postcard::to_allocvec(&regional_payload).expect("RegionalPayload always serializes");
        Self {
            schema_version: POPULATION_SCHEMA_VERSION,
            checkpoint_id,
            world_id,
            captured_tick,
            payload,
        }
    }

    /// Decodes `payload` as a [`RegionalPayload`] — only valid when
    /// `schema_version == POPULATION_SCHEMA_VERSION`; an infra-only
    /// checkpoint has nothing to decode here and returns
    /// [`CheckpointError::NotAPopulationCheckpoint`] rather than
    /// attempting to sniff `payload`'s bytes (unsafe: postcard isn't
    /// self-describing).
    pub fn decode_population(&self) -> Result<RegionalPayload, CheckpointError> {
        if self.schema_version != POPULATION_SCHEMA_VERSION {
            return Err(CheckpointError::NotAPopulationCheckpoint {
                found: self.schema_version,
            });
        }
        postcard::from_bytes(&self.payload).map_err(|err| CheckpointError::Decode {
            message: err.to_string(),
        })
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

        if !SUPPORTED_SCHEMA_VERSIONS.contains(&checkpoint.schema_version) {
            return Err(CheckpointError::UnsupportedSchemaVersion {
                found: checkpoint.schema_version,
                supported: SUPPORTED_SCHEMA_VERSIONS.to_vec(),
            });
        }

        Ok(checkpoint)
    }
}

/// The checksum a [`crate::RegionCheckpointRef`] should record for a
/// region's checkpoint bytes, and what [`crate::verify_region_checkpoint`]
/// recomputes to check against it — the manifest's external record of
/// "these are the exact bytes I approved for this region", which
/// `from_bytes`'s internal self-check alone cannot provide: a
/// different-but-internally-valid checkpoint (e.g. the wrong backup
/// file, or a tampered one with its own freshly-computed internal CRC)
/// passes `from_bytes` while still not being what the manifest recorded.
///
/// Deliberately computed over `checkpoint_bytes` *excluding* the
/// trailing 4-byte embedded CRC that `to_bytes` appends — **not** over
/// the full buffer. CRC-32 has a well-known property that computing a
/// CRC over `(data || CRC(data))` always yields the same fixed constant
/// regardless of `data`'s content (appending a message's own CRC to
/// itself makes the combined polynomial exactly divisible). Checksumming
/// the full `to_bytes()` output — body plus its own embedded CRC —
/// would silently produce that same constant for every valid checkpoint
/// no matter what it contains, making this check a no-op that always
/// "passes" against itself. Checksumming the body alone avoids that
/// trap and genuinely varies with content, exactly like the internal
/// check `from_bytes` already performs.
pub fn content_checksum(checkpoint_bytes: &[u8]) -> u32 {
    let body_len = checkpoint_bytes.len().saturating_sub(4);
    crc32(&checkpoint_bytes[..body_len])
}

/// One individual's full checkpointable acquired+inherited state
/// (SPEC-survival-learning.md §13.2/B4.4): identity, phenotype,
/// biological state, genealogy, brain, and the two memory systems with
/// real long-term value.
///
/// Deliberately **not included**:
/// - A separate `genome` field — `genome::Genome` is isomorphic to
///   `biology::Traits` (`Genome::from_traits`/`to_traits` are a lossless
///   bijection), so storing `traits` already lets a restored individual
///   reproduce correctly; a redundant second copy would only be able to
///   drift from `traits`, never usefully differ from it.
/// - `memory::WorkingMemory` — purely short-term, per-tick scratch
///   context (recent observations/actions), not the kind of
///   accumulated-over-a-lifetime state the source spec's "memories"
///   checkpoint requirement is about. Losing it across a
///   pause/checkpoint/restore cycle is an accepted, documented scope
///   limit, not an oversight.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct IndividualRecord {
    pub id: IndividualId,
    pub region: RegionId,
    /// The individual's tile position in the shared global coordinate
    /// space (`geography::region_origin` maps a region to its origin in
    /// this same space). Added for the observatory's spatial rendering
    /// — previously no checkpoint captured where an individual actually
    /// was, only its biological/cognitive state.
    pub position: geography::GlobalPosition,
    pub traits: biology::Traits,
    pub biology: biology::BiologicalState,
    /// `None` for a founder (no parents); `Some` for anyone born during
    /// the simulation.
    pub genealogy: Option<reproduction::Genealogy>,
    pub brain: brain_api::BrainSnapshot,
    pub associative_memory: memory::AssociativeMemory,
    pub spatial_memory: memory::SpatialMemory,
}

/// What a [`POPULATION_SCHEMA_VERSION`] checkpoint's `payload` actually
/// contains: the same management-state bytes an infra-only checkpoint
/// would have carried, plus the population. `population` is simply
/// empty for a world that has no individuals yet (e.g. right after
/// Phase B's crates land but before any are spawned) — an empty
/// population is still meaningfully different from an infra-only
/// checkpoint, because `schema_version` already told the reader to
/// expect this shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RegionalPayload {
    pub management_state: Vec<u8>,
    pub population: Vec<IndividualRecord>,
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
    fn content_checksum_differs_for_checkpoints_with_different_payloads() {
        // Regression test for a real bug: checksumming the *entire*
        // to_bytes() output (body + its own embedded trailing CRC)
        // always produces the same fixed constant regardless of body
        // content — a CRC-32 property (CRC(data || CRC(data)) is
        // content-independent), which silently made this check a no-op.
        let a = Checkpoint::new(CheckpointId::new(1), WorldId::new(1), 10, vec![9, 9, 9]);
        let b = Checkpoint::new(CheckpointId::new(1), WorldId::new(1), 10, vec![1, 2, 3]);
        assert_ne!(
            content_checksum(&a.to_bytes()),
            content_checksum(&b.to_bytes()),
            "two checkpoints differing only in payload must have different content checksums"
        );
    }

    #[test]
    fn content_checksum_is_stable_for_identical_bytes() {
        let bytes = sample().to_bytes();
        assert_eq!(content_checksum(&bytes), content_checksum(&bytes));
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
        // One past the highest version this build knows about — not
        // merely CHECKPOINT_SCHEMA_VERSION + 1, since POPULATION_SCHEMA_VERSION
        // now legitimately occupies that slot.
        let unsupported = POPULATION_SCHEMA_VERSION + 1;
        checkpoint.schema_version = unsupported;
        let bytes = checkpoint.to_bytes(); // checksum computed over the *bumped* version, so it's "valid" on the wire
        let result = Checkpoint::from_bytes(&bytes);
        assert!(matches!(
            result,
            Err(CheckpointError::UnsupportedSchemaVersion { found, .. }) if found == unsupported
        ));
    }

    fn sample_individual(id: u64) -> IndividualRecord {
        IndividualRecord {
            id: IndividualId::new(id),
            region: RegionId::new(1),
            position: geography::GlobalPosition { x: 3, y: 4 },
            traits: biology::Traits::new(
                0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 50_000.0, 0.5,
            ),
            biology: biology::BiologicalState::founder(biology::Sex::Female),
            genealogy: None,
            brain: brain_api::BrainSnapshot {
                architecture: brain_api::BrainArchitecture::Random,
                payload: Vec::new(),
            },
            associative_memory: memory::AssociativeMemory::new(
                memory::AssociativeMemoryConfig::default(),
            ),
            spatial_memory: memory::SpatialMemory::new(memory::SpatialMemoryConfig::default()),
        }
    }

    #[test]
    fn a_population_checkpoint_round_trips_through_bytes_identically() {
        let population = vec![sample_individual(1), sample_individual(2)];
        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            10,
            vec![9, 9, 9],
            population,
        );
        let bytes = checkpoint.to_bytes();
        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);

        let original_payload = checkpoint.decode_population().unwrap();
        let decoded_payload = decoded.decode_population().unwrap();
        assert_eq!(decoded_payload.management_state, vec![9, 9, 9]);
        assert_eq!(
            decoded_payload.population.len(),
            original_payload.population.len()
        );
        assert_eq!(decoded_payload.population[0].id, IndividualId::new(1));
        assert_eq!(decoded_payload.population[1].id, IndividualId::new(2));
    }

    #[test]
    fn an_infra_only_checkpoint_created_before_this_change_still_decodes_correctly() {
        // Simulates a checkpoint written by Phase A code (schema
        // version 1, payload = raw bytes) that predates this crate
        // knowing about populations at all. `Checkpoint::new` is
        // untouched by B4.4, so this is exactly what it always produced.
        let old_checkpoint = Checkpoint::new(
            CheckpointId::new(5),
            WorldId::new(1),
            7,
            vec![1, 2, 3], // stand-in for serialized ManagementState bytes
        );
        let bytes = old_checkpoint.to_bytes();

        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, INFRA_ONLY_SCHEMA_VERSION);
        assert_eq!(decoded.payload, vec![1, 2, 3]);

        // And it is correctly distinguishable from a population
        // checkpoint — decode_population must refuse it, not guess.
        assert!(matches!(
            decoded.decode_population(),
            Err(CheckpointError::NotAPopulationCheckpoint {
                found: INFRA_ONLY_SCHEMA_VERSION
            })
        ));
    }

    #[test]
    fn decode_population_on_an_infra_only_checkpoint_is_rejected_not_guessed() {
        let checkpoint = sample(); // INFRA_ONLY_SCHEMA_VERSION, arbitrary raw payload
        let result = checkpoint.decode_population();
        assert!(matches!(
            result,
            Err(CheckpointError::NotAPopulationCheckpoint { found }) if found == INFRA_ONLY_SCHEMA_VERSION
        ));
    }

    #[test]
    fn a_corrupted_population_payload_is_still_caught_by_the_outer_checksum() {
        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            10,
            vec![9, 9, 9],
            vec![sample_individual(1)],
        );
        let mut bytes = checkpoint.to_bytes();
        let flip_index = bytes.len() / 2; // somewhere inside the body, not the checksum tail
        bytes[flip_index] ^= 0xFF;
        let result = Checkpoint::from_bytes(&bytes);
        assert!(matches!(
            result,
            Err(CheckpointError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn an_empty_population_is_still_a_valid_distinct_population_checkpoint() {
        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            10,
            vec![9, 9, 9],
            Vec::new(),
        );
        let bytes = checkpoint.to_bytes();
        let decoded = Checkpoint::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.schema_version, POPULATION_SCHEMA_VERSION);
        let payload = decoded.decode_population().unwrap();
        assert!(payload.population.is_empty());
        assert_eq!(payload.management_state, vec![9, 9, 9]);
    }

    /// The literal B4.4 acceptance criterion: "a full population
    /// (biology+brain+genome+memory) round-trips through checkpoint/
    /// restore identically." Unlike the other tests above, this one
    /// uses a genuinely *trained* `TabularBrain` (not an empty/default
    /// one) and populated memory, and checks restored *behavior*
    /// (`q_value` for a trained state), not just that bytes exist.
    #[test]
    fn checkpoint_population_round_trip_preserves_a_full_individual_with_a_trained_brain_and_memory(
    ) {
        use brain_api::Brain;

        // Train a real brain on a few experiences — not the empty
        // default every other test in this file uses.
        let mut brain = brain_tabular::TabularBrain::with_defaults(42);
        let action = brain_api::ALL_ACTIONS[0];
        for i in 0..5 {
            let mut internal = [0.0; senses::INTERNAL_LEN];
            internal[0] = i as f32 * 0.1;
            let obs = senses::Observation::new(
                internal,
                [0.0; senses::VISUAL_LEN],
                [0.0; senses::AUDITORY_LEN],
                [0.0; senses::TACTILE_LEN],
                [0.0; senses::SMELL_LEN],
            );
            brain.learn(&brain_api::Experience {
                observation: obs,
                action: motor::ActionIntent { kind: action },
                reward: i as f32,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        }
        let brain_snapshot = brain.snapshot();

        let mut associative =
            memory::AssociativeMemory::new(memory::AssociativeMemoryConfig::default());
        associative.observe([1.0; 8], 0.5, 10);
        let mut spatial = memory::SpatialMemory::new(memory::SpatialMemoryConfig::default());
        spatial.remember((3, 4), 0.7, 11);

        let individual = IndividualRecord {
            id: IndividualId::new(7),
            region: RegionId::new(2),
            position: geography::GlobalPosition { x: 17, y: 9 },
            traits: biology::Traits::new(
                0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 60_000.0, 0.6,
            ),
            biology: biology::BiologicalState::founder(biology::Sex::Male),
            genealogy: Some(reproduction::Genealogy {
                individual: IndividualId::new(7),
                parent_a: IndividualId::new(1),
                parent_b: IndividualId::new(2),
                generation: 1,
            }),
            brain: brain_snapshot,
            associative_memory: associative,
            spatial_memory: spatial,
        };

        let checkpoint = Checkpoint::new_with_population(
            CheckpointId::new(1),
            WorldId::new(1),
            100,
            vec![42, 42],
            vec![individual],
        );

        // The full round trip: to_bytes (checksum included) -> from_bytes
        // -> decode_population, exactly the path a real restart/restore
        // would take.
        let bytes = checkpoint.to_bytes();
        let decoded_checkpoint = Checkpoint::from_bytes(&bytes).unwrap();
        let restored = decoded_checkpoint.decode_population().unwrap();

        assert_eq!(restored.population.len(), 1);
        let restored_individual = &restored.population[0];
        assert_eq!(restored_individual.id, IndividualId::new(7));
        assert_eq!(restored_individual.region, RegionId::new(2));
        assert_eq!(
            restored_individual.position,
            geography::GlobalPosition { x: 17, y: 9 }
        );
        assert_eq!(
            restored_individual.genealogy,
            Some(reproduction::Genealogy {
                individual: IndividualId::new(7),
                parent_a: IndividualId::new(1),
                parent_b: IndividualId::new(2),
                generation: 1,
            })
        );
        assert_eq!(restored_individual.biology.health(), 1.0);

        // Behavioral proof, not just byte presence: reconstruct a real
        // brain from the restored snapshot and confirm it learned the
        // same thing the original did.
        let restored_brain = brain_tabular::TabularBrain::from_snapshot(
            &restored_individual.brain,
            999,
            brain_tabular::TabularConfig::default(),
        )
        .unwrap();
        for i in 0..5 {
            let mut internal = [0.0; senses::INTERNAL_LEN];
            internal[0] = i as f32 * 0.1;
            let obs = senses::Observation::new(
                internal,
                [0.0; senses::VISUAL_LEN],
                [0.0; senses::AUDITORY_LEN],
                [0.0; senses::TACTILE_LEN],
                [0.0; senses::SMELL_LEN],
            );
            assert_eq!(
                restored_brain.q_value(&obs, action),
                brain.q_value(&obs, action),
                "restored brain's learned Q-value for entry {i} must match the original exactly"
            );
        }

        // Memory, too: restored predictions/recall must match.
        assert_eq!(
            restored_individual.associative_memory.predict(&[1.0; 8]),
            Some(0.5)
        );
        assert_eq!(restored_individual.spatial_memory.recall((3, 4)), Some(0.7));

        // And the genome is recoverable from the restored phenotype —
        // the documented reason a separate genome field isn't stored.
        let recovered_genome = genome::Genome::from_traits(&restored_individual.traits);
        assert_eq!(
            recovered_genome,
            genome::Genome::from_traits(&individual_traits_for_comparison())
        );
    }

    fn individual_traits_for_comparison() -> biology::Traits {
        biology::Traits::new(0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 60_000.0, 0.6)
    }
}
