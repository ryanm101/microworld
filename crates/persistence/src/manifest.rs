use identifiers::{CheckpointId, WorldId};
use std::collections::{BTreeMap, BTreeSet};

/// A regional checkpoint's identity and checksum, as reported by that
/// region during a pause cycle — not the checkpoint bytes themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RegionCheckpointRef {
    pub checkpoint_id: CheckpointId,
    pub checksum: u32,
}

/// A global checkpoint manifest is only meaningful alongside the set of
/// regions that were required to report. Building one from fewer region
/// reports than required is always legal (it's the in-progress state
/// while `Checkpointing`); the critical property is that nothing may
/// ever treat an incomplete manifest as a complete one. See
/// `is_complete`/`missing_regions`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GlobalManifest {
    pub world_id: WorldId,
    pub captured_tick: u64,
    pub required_regions: BTreeSet<u64>,
    pub region_checkpoints: BTreeMap<u64, RegionCheckpointRef>,
}

impl GlobalManifest {
    pub fn new(world_id: WorldId, captured_tick: u64, required_regions: BTreeSet<u64>) -> Self {
        Self {
            world_id,
            captured_tick,
            required_regions,
            region_checkpoints: BTreeMap::new(),
        }
    }

    pub fn record(&mut self, region_id: u64, checkpoint_ref: RegionCheckpointRef) {
        self.region_checkpoints.insert(region_id, checkpoint_ref);
    }

    /// The only question that matters before declaring "safe to power
    /// off": does every required region have a recorded checkpoint?
    pub fn is_complete(&self) -> bool {
        self.required_regions
            .iter()
            .all(|region| self.region_checkpoints.contains_key(region))
    }

    pub fn missing_regions(&self) -> BTreeSet<u64> {
        self.required_regions
            .iter()
            .copied()
            .filter(|region| !self.region_checkpoints.contains_key(region))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint_ref(id: u64) -> RegionCheckpointRef {
        RegionCheckpointRef {
            checkpoint_id: CheckpointId::new(id),
            checksum: id as u32,
        }
    }

    #[test]
    fn a_manifest_with_zero_region_reports_is_never_complete() {
        let manifest = GlobalManifest::new(WorldId::new(1), 10, [1, 2].into_iter().collect());
        assert!(
            !manifest.is_complete(),
            "no region has reported yet — this must never be reported as complete"
        );
        assert_eq!(manifest.missing_regions(), [1, 2].into_iter().collect());
    }

    #[test]
    fn a_manifest_missing_one_of_several_required_regions_is_incomplete() {
        let mut manifest =
            GlobalManifest::new(WorldId::new(1), 10, [1, 2, 3].into_iter().collect());
        manifest.record(1, checkpoint_ref(1));
        manifest.record(2, checkpoint_ref(2));
        assert!(
            !manifest.is_complete(),
            "region 3 hasn't reported — this must never be reported as safe to power off"
        );
        assert_eq!(manifest.missing_regions(), [3].into_iter().collect());
    }

    #[test]
    fn a_manifest_with_every_required_region_reported_is_complete() {
        let mut manifest = GlobalManifest::new(WorldId::new(1), 10, [1, 2].into_iter().collect());
        manifest.record(1, checkpoint_ref(1));
        manifest.record(2, checkpoint_ref(2));
        assert!(manifest.is_complete());
        assert!(manifest.missing_regions().is_empty());
    }

    #[test]
    fn an_extra_unrequired_region_report_does_not_fake_completeness() {
        // Guards against a bug where completeness is computed from the
        // *reported* set's size instead of checking every *required* id.
        let mut manifest = GlobalManifest::new(WorldId::new(1), 10, [1, 2].into_iter().collect());
        manifest.record(1, checkpoint_ref(1));
        manifest.record(99, checkpoint_ref(99)); // not in required_regions
        assert!(
            !manifest.is_complete(),
            "reporting enough *total* regions, but not the right ones, must still be incomplete"
        );
    }
}
