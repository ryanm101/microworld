use crate::{Checkpoint, CheckpointError, GlobalManifest, RegionCheckpointRef};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RestoreError {
    #[error("manifest is incomplete: missing checkpoints for regions {missing:?}")]
    IncompleteManifest { missing: Vec<u64> },
    #[error("no checkpoint bytes supplied for region {region_id}, but the manifest requires one")]
    MissingCheckpointBytes { region_id: u64 },
    #[error("region {region_id}'s checkpoint failed to decode: {source}")]
    InvalidCheckpoint {
        region_id: u64,
        source: CheckpointError,
    },
    #[error(
        "region {region_id}'s checkpoint is for tick {found}, but the manifest says tick {expected}"
    )]
    TickMismatch {
        region_id: u64,
        found: u64,
        expected: u64,
    },
    #[error(
        "region {region_id} supplied checkpoint {found:?}, but the manifest recorded {expected:?} as what that region reported completing"
    )]
    CheckpointIdMismatch {
        region_id: u64,
        found: identifiers::CheckpointId,
        expected: identifiers::CheckpointId,
    },
    #[error(
        "region {region_id}'s checkpoint is for world {found:?}, but this manifest is for world {expected:?} — refusing to restore a checkpoint from an unrelated world"
    )]
    WorldIdMismatch {
        region_id: u64,
        found: identifiers::WorldId,
        expected: identifiers::WorldId,
    },
    #[error(
        "region {region_id}'s checkpoint bytes checksum {found:#010x} does not match the manifest's recorded {expected:#010x} — this is not the exact file the manifest approved, even though it decodes and is internally self-consistent"
    )]
    ContentChecksumMismatch {
        region_id: u64,
        found: u32,
        expected: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredRegion {
    pub region_id: u64,
    pub checkpoint: Checkpoint,
}

/// Verifies a global manifest against a candidate set of regional
/// checkpoint bytes and only returns success if *every* required
/// region's checkpoint is present, decodes, passes its own internal
/// checksum (via `Checkpoint::from_bytes`), and matches the manifest's
/// recorded tick. Restore is all-or-nothing: a single bad or missing
/// region must fail the whole call, never return a partial result.
pub fn restore(
    manifest: &GlobalManifest,
    region_checkpoint_bytes: &BTreeMap<u64, Vec<u8>>,
) -> Result<Vec<RestoredRegion>, RestoreError> {
    if !manifest.is_complete() {
        return Err(RestoreError::IncompleteManifest {
            missing: manifest.missing_regions().into_iter().collect(),
        });
    }

    let mut restored = Vec::with_capacity(manifest.region_checkpoints.len());
    for (&region_id, checkpoint_ref) in &manifest.region_checkpoints {
        let bytes = region_checkpoint_bytes
            .get(&region_id)
            .ok_or(RestoreError::MissingCheckpointBytes { region_id })?;
        let checkpoint = verify_region_checkpoint(region_id, bytes, checkpoint_ref, manifest)?;
        restored.push(RestoredRegion {
            region_id,
            checkpoint,
        });
    }
    Ok(restored)
}

/// Verifies a single region's checkpoint bytes against what the global
/// manifest recorded for that region: decodes (checking the checkpoint's
/// own internal checksum), confirms it's the exact checkpoint the region
/// reported completing (not a different, independently-valid one — e.g.
/// the wrong backup file), and confirms its tick matches the manifest.
///
/// This is the building block `restore` uses for each region in a full
/// multi-region restore. It's also exposed on its own because a single
/// node verifying *its own* checkpoint on startup (before it necessarily
/// has every other region's bytes in hand) is a real, valuable operation
/// in isolation, not just a step inside the all-or-nothing batch case.
pub fn verify_region_checkpoint(
    region_id: u64,
    checkpoint_bytes: &[u8],
    checkpoint_ref: &RegionCheckpointRef,
    manifest: &GlobalManifest,
) -> Result<Checkpoint, RestoreError> {
    let checkpoint = Checkpoint::from_bytes(checkpoint_bytes)
        .map_err(|source| RestoreError::InvalidCheckpoint { region_id, source })?;
    if checkpoint.world_id != manifest.world_id {
        return Err(RestoreError::WorldIdMismatch {
            region_id,
            found: checkpoint.world_id,
            expected: manifest.world_id,
        });
    }
    if checkpoint.checkpoint_id != checkpoint_ref.checkpoint_id {
        return Err(RestoreError::CheckpointIdMismatch {
            region_id,
            found: checkpoint.checkpoint_id,
            expected: checkpoint_ref.checkpoint_id,
        });
    }
    let found_checksum = crate::content_checksum(checkpoint_bytes);
    if found_checksum != checkpoint_ref.checksum {
        return Err(RestoreError::ContentChecksumMismatch {
            region_id,
            found: found_checksum,
            expected: checkpoint_ref.checksum,
        });
    }
    if checkpoint.captured_tick != manifest.captured_tick {
        return Err(RestoreError::TickMismatch {
            region_id,
            found: checkpoint.captured_tick,
            expected: manifest.captured_tick,
        });
    }
    Ok(checkpoint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::RegionCheckpointRef;
    use identifiers::{CheckpointId, WorldId};

    fn checkpoint_for(region_id: u64, tick: u64) -> Checkpoint {
        Checkpoint::new(
            CheckpointId::new(region_id),
            WorldId::new(1),
            tick,
            vec![9, 9, 9],
        )
    }

    fn manifest_with(regions: &[u64], tick: u64) -> (GlobalManifest, BTreeMap<u64, Vec<u8>>) {
        let mut manifest =
            GlobalManifest::new(WorldId::new(1), tick, regions.iter().copied().collect());
        let mut bytes_by_region = BTreeMap::new();
        for &region_id in regions {
            let checkpoint = checkpoint_for(region_id, tick);
            let bytes = checkpoint.to_bytes();
            manifest.record(
                region_id,
                RegionCheckpointRef {
                    checkpoint_id: checkpoint.checkpoint_id,
                    checksum: crate::content_checksum(&bytes),
                },
            );
            bytes_by_region.insert(region_id, bytes);
        }
        (manifest, bytes_by_region)
    }

    #[test]
    fn restoring_a_fully_matching_manifest_succeeds_for_every_region() {
        let (manifest, bytes) = manifest_with(&[1, 2, 3], 42);
        let restored = restore(&manifest, &bytes).unwrap();
        assert_eq!(restored.len(), 3);
        for region in &restored {
            assert_eq!(region.checkpoint.captured_tick, 42);
        }
    }

    #[test]
    fn restoring_an_incomplete_manifest_fails_loudly_rather_than_partially_succeeding() {
        let mut manifest = GlobalManifest::new(WorldId::new(1), 10, [1, 2].into_iter().collect());
        let checkpoint = checkpoint_for(1, 10);
        manifest.record(
            1,
            RegionCheckpointRef {
                checkpoint_id: checkpoint.checkpoint_id,
                checksum: 0,
            },
        );
        let mut bytes = BTreeMap::new();
        bytes.insert(1, checkpoint.to_bytes());
        // region 2 never reported into the manifest at all.

        let result = restore(&manifest, &bytes);
        assert!(matches!(
            result,
            Err(RestoreError::IncompleteManifest { .. })
        ));
    }

    #[test]
    fn a_missing_checkpoint_byte_blob_for_a_required_region_fails_the_whole_restore() {
        let (manifest, mut bytes) = manifest_with(&[1, 2], 10);
        bytes.remove(&2); // manifest says region 2 completed, but we don't have its bytes

        let result = restore(&manifest, &bytes);
        assert!(matches!(
            result,
            Err(RestoreError::MissingCheckpointBytes { region_id: 2 })
        ));
    }

    #[test]
    fn a_corrupted_regional_checkpoint_fails_the_whole_restore_even_if_other_regions_are_fine() {
        let (manifest, mut bytes) = manifest_with(&[1, 2, 3], 10);
        let corrupted = bytes.get_mut(&2).unwrap();
        corrupted[0] ^= 0xFF; // flip a byte inside region 2's checkpoint

        let result = restore(&manifest, &bytes);
        assert!(
            matches!(
                result,
                Err(RestoreError::InvalidCheckpoint { region_id: 2, .. })
            ),
            "restore must fail entirely, not return the 2 valid regions and silently drop the corrupt one"
        );
    }

    #[test]
    fn a_checkpoint_with_the_wrong_checkpoint_id_for_its_region_fails_the_restore() {
        let (manifest, mut bytes) = manifest_with(&[1, 2], 10);
        // Swap in a *different*, independently-valid checkpoint (right
        // tick, right internal checksum) that was never the one the
        // manifest recorded for region 2 — e.g. an operator grabbed the
        // wrong backup file.
        let wrong_checkpoint =
            Checkpoint::new(CheckpointId::new(999), WorldId::new(1), 10, vec![9, 9, 9]);
        bytes.insert(2, wrong_checkpoint.to_bytes());

        let result = restore(&manifest, &bytes);
        assert!(
            matches!(
                result,
                Err(RestoreError::CheckpointIdMismatch { region_id: 2, .. })
            ),
            "a checkpoint that is internally valid but was never the one this region actually \
             reported completing must still be rejected, not silently substituted"
        );
    }

    #[test]
    fn a_checkpoint_captured_at_the_wrong_tick_fails_the_restore() {
        let (mut manifest, mut bytes) = manifest_with(&[1, 2], 10);
        // Swap in a checkpoint that is internally valid, has the *same*
        // checkpoint_id, and whose own checksum is honestly re-recorded
        // (isolating this from a checksum mismatch) — but which was
        // captured at a different tick than the manifest's overall
        // `captured_tick` claims. This models the manifest's top-level
        // tick drifting from what a region actually reported, not a
        // substituted/corrupted file.
        let retick = checkpoint_for(2, 11);
        let retick_bytes = retick.to_bytes();
        manifest.record(
            2,
            RegionCheckpointRef {
                checkpoint_id: retick.checkpoint_id,
                checksum: crate::content_checksum(&retick_bytes),
            },
        );
        bytes.insert(2, retick_bytes);

        let result = restore(&manifest, &bytes);
        assert!(matches!(
            result,
            Err(RestoreError::TickMismatch {
                region_id: 2,
                found: 11,
                expected: 10
            })
        ));
    }

    #[test]
    fn a_checkpoint_from_a_different_world_is_rejected_even_when_id_and_tick_match() {
        // codex_review1.md R2, repro 1: a checkpoint whose checkpoint_id
        // and tick both match what the manifest expects, but which
        // belongs to an entirely different world, must not be accepted
        // just because the narrower identity fields line up.
        let (mut manifest, mut bytes) = manifest_with(&[1, 2], 10);
        let wrong_world =
            Checkpoint::new(CheckpointId::new(2), WorldId::new(999), 10, vec![9, 9, 9]);
        let wrong_world_bytes = wrong_world.to_bytes();
        // Register its own honest checksum/id — the exploit is about
        // world identity, not a checksum/id substitution trick.
        manifest.record(
            2,
            RegionCheckpointRef {
                checkpoint_id: wrong_world.checkpoint_id,
                checksum: crate::content_checksum(&wrong_world_bytes),
            },
        );
        bytes.insert(2, wrong_world_bytes);

        let result = restore(&manifest, &bytes);
        assert!(
            matches!(
                result,
                Err(RestoreError::WorldIdMismatch {
                    region_id: 2,
                    found,
                    expected,
                }) if found == WorldId::new(999) && expected == WorldId::new(1)
            ),
            "a checkpoint for an unrelated world must never be accepted, even if its id and tick happen to match: {result:?}"
        );
    }

    #[test]
    fn a_checkpoint_with_tampered_content_is_rejected_even_with_a_fresh_valid_internal_crc() {
        // codex_review1.md R2, repro 2: swapping in a different payload
        // that shares the same checkpoint_id/world_id/tick as what the
        // manifest expects, re-serialized with its own fresh, internally
        // valid CRC, must still be rejected — it is not the exact file
        // the manifest's recorded content checksum approved.
        let (manifest, mut bytes) = manifest_with(&[1, 2], 10);
        let tampered = Checkpoint::new(CheckpointId::new(2), WorldId::new(1), 10, vec![1, 2, 3]);
        bytes.insert(2, tampered.to_bytes());

        let result = restore(&manifest, &bytes);
        assert!(
            matches!(
                result,
                Err(RestoreError::ContentChecksumMismatch { region_id: 2, .. })
            ),
            "a checkpoint with different content but the same id/world/tick must still be \
             rejected — passing Checkpoint::from_bytes's own internal CRC check is not proof \
             this is the file the manifest approved: {result:?}"
        );
    }

    // verify_region_checkpoint is used standalone by a single node
    // verifying its own checkpoint on startup, not just as restore's
    // internal batch-loop helper — exercise it directly.

    #[test]
    fn verify_region_checkpoint_accepts_a_matching_checkpoint_on_its_own() {
        let checkpoint = checkpoint_for(7, 42);
        let bytes = checkpoint.to_bytes();
        let mut manifest = GlobalManifest::new(WorldId::new(1), 42, [7].into_iter().collect());
        let checkpoint_ref = RegionCheckpointRef {
            checkpoint_id: checkpoint.checkpoint_id,
            checksum: crate::content_checksum(&bytes),
        };
        manifest.record(7, checkpoint_ref);

        let verified = verify_region_checkpoint(7, &bytes, &checkpoint_ref, &manifest).unwrap();
        assert_eq!(verified.captured_tick, 42);
    }

    #[test]
    fn verify_region_checkpoint_rejects_a_tick_that_disagrees_with_the_manifest_even_in_isolation()
    {
        // A node checking *only its own* checkpoint, with no other
        // region's bytes in hand, must still catch a tick mismatch —
        // this is the exact case a node restarting alone (no healthy
        // peers to cross-check against) relies on.
        let checkpoint = checkpoint_for(7, 41); // one tick behind
        let bytes = checkpoint.to_bytes();
        let checkpoint_ref = RegionCheckpointRef {
            checkpoint_id: checkpoint.checkpoint_id,
            checksum: crate::content_checksum(&bytes),
        };
        let manifest = GlobalManifest::new(WorldId::new(1), 42, [7].into_iter().collect());

        let result = verify_region_checkpoint(7, &bytes, &checkpoint_ref, &manifest);
        assert!(matches!(
            result,
            Err(RestoreError::TickMismatch {
                region_id: 7,
                found: 41,
                expected: 42
            })
        ));
    }
}
