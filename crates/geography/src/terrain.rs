//! Terrain type and its derivation from the underlying noise fields.

/// Supported terrain types (SPEC-survival-learning.md §14.2's list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TerrainType {
    Grassland,
    Forest,
    Highland,
    Mountain,
    Desert,
    Wetland,
    Coast,
    ShallowWater,
    DeepOcean,
    Ice,
}

impl TerrainType {
    /// Whether ordinary ground movement onto this terrain is physically
    /// possible at all. Deep water and mountains are impassable for a
    /// primitive land-bound individual; everything else is walkable.
    /// This is deliberately simple for Phase B's first slice — it is not
    /// a claim about future swimming/climbing mechanics.
    pub fn is_passable(self) -> bool {
        !matches!(self, TerrainType::DeepOcean | TerrainType::Mountain)
    }
}

/// Classify a tile's terrain from its three normalized (0.0..=1.0)
/// physical fields. Thresholds are a reasonable starting calibration,
/// not a tuned-for-realism model.
pub fn classify(elevation: f32, temperature: f32, moisture: f32) -> TerrainType {
    if elevation < 0.28 {
        return TerrainType::DeepOcean;
    }
    if elevation < 0.34 {
        return TerrainType::ShallowWater;
    }
    if elevation < 0.38 {
        return TerrainType::Coast;
    }
    if elevation > 0.85 {
        return TerrainType::Mountain;
    }
    if elevation > 0.68 {
        return TerrainType::Highland;
    }
    if temperature < 0.15 {
        return TerrainType::Ice;
    }
    if moisture > 0.7 {
        return TerrainType::Wetland;
    }
    if moisture > 0.5 {
        return TerrainType::Forest;
    }
    if temperature > 0.75 && moisture < 0.3 {
        return TerrainType::Desert;
    }
    TerrainType::Grassland
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_elevation_is_always_deep_ocean_regardless_of_other_fields() {
        assert_eq!(classify(0.0, 0.9, 0.9), TerrainType::DeepOcean);
        assert_eq!(classify(0.1, 0.0, 0.0), TerrainType::DeepOcean);
    }

    #[test]
    fn deep_ocean_and_mountain_are_impassable_everything_else_is_passable() {
        assert!(!TerrainType::DeepOcean.is_passable());
        assert!(!TerrainType::Mountain.is_passable());
        assert!(TerrainType::Grassland.is_passable());
        assert!(TerrainType::ShallowWater.is_passable());
        assert!(TerrainType::Forest.is_passable());
    }

    #[test]
    fn very_high_elevation_is_always_mountain() {
        assert_eq!(classify(0.99, 0.5, 0.5), TerrainType::Mountain);
    }
}
