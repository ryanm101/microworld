//! Terrain type and its derivation from the underlying noise fields.

/// Supported terrain types (SPEC-survival-learning.md §14.2's list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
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

/// Every threshold `classify_with` uses to turn the three normalized
/// physical fields into a terrain type. Change these to recalibrate how
/// much of the generated world is ocean/mountain/desert/etc. without
/// touching the classification logic itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainThresholds {
    pub deep_ocean_max_elevation: f32,
    pub shallow_water_max_elevation: f32,
    pub coast_max_elevation: f32,
    pub highland_min_elevation: f32,
    pub mountain_min_elevation: f32,
    pub ice_max_temperature: f32,
    pub wetland_min_moisture: f32,
    pub forest_min_moisture: f32,
    pub desert_min_temperature: f32,
    pub desert_max_moisture: f32,
}

impl Default for TerrainThresholds {
    /// The original hardcoded calibration, unchanged — a reasonable
    /// starting point, not a tuned-for-realism model.
    fn default() -> Self {
        Self {
            deep_ocean_max_elevation: 0.28,
            shallow_water_max_elevation: 0.34,
            coast_max_elevation: 0.38,
            highland_min_elevation: 0.68,
            mountain_min_elevation: 0.85,
            ice_max_temperature: 0.15,
            wetland_min_moisture: 0.7,
            forest_min_moisture: 0.5,
            desert_min_temperature: 0.75,
            desert_max_moisture: 0.3,
        }
    }
}

/// Classify a tile's terrain from its three normalized (0.0..=1.0)
/// physical fields, using the default calibration. Equivalent to
/// `classify_with(elevation, temperature, moisture, &TerrainThresholds::default())`.
pub fn classify(elevation: f32, temperature: f32, moisture: f32) -> TerrainType {
    classify_with(
        elevation,
        temperature,
        moisture,
        &TerrainThresholds::default(),
    )
}

/// Classify a tile's terrain using an explicit, possibly-recalibrated
/// set of thresholds.
pub fn classify_with(
    elevation: f32,
    temperature: f32,
    moisture: f32,
    thresholds: &TerrainThresholds,
) -> TerrainType {
    if elevation < thresholds.deep_ocean_max_elevation {
        return TerrainType::DeepOcean;
    }
    if elevation < thresholds.shallow_water_max_elevation {
        return TerrainType::ShallowWater;
    }
    if elevation < thresholds.coast_max_elevation {
        return TerrainType::Coast;
    }
    if elevation > thresholds.mountain_min_elevation {
        return TerrainType::Mountain;
    }
    if elevation > thresholds.highland_min_elevation {
        return TerrainType::Highland;
    }
    if temperature < thresholds.ice_max_temperature {
        return TerrainType::Ice;
    }
    if moisture > thresholds.wetland_min_moisture {
        return TerrainType::Wetland;
    }
    if moisture > thresholds.forest_min_moisture {
        return TerrainType::Forest;
    }
    if temperature > thresholds.desert_min_temperature && moisture < thresholds.desert_max_moisture
    {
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

    #[test]
    fn classify_with_default_thresholds_matches_the_plain_classify_function() {
        // Proves the config-struct refactor didn't change default
        // behavior: same inputs, same outputs, both code paths.
        for e in [0.0, 0.1, 0.3, 0.36, 0.5, 0.7, 0.9, 1.0] {
            for t in [0.0, 0.1, 0.5, 0.8, 1.0] {
                for m in [0.0, 0.2, 0.4, 0.6, 0.8, 1.0] {
                    assert_eq!(
                        classify(e, t, m),
                        classify_with(e, t, m, &TerrainThresholds::default())
                    );
                }
            }
        }
    }

    #[test]
    fn recalibrated_thresholds_actually_change_classification() {
        // A tile that's Grassland under the default calibration becomes
        // Desert once the desert thresholds are loosened — proving this
        // is genuinely tunable, not a config struct that's ignored.
        let elevation = 0.5;
        let temperature = 0.6;
        let moisture = 0.4;
        assert_eq!(
            classify(elevation, temperature, moisture),
            TerrainType::Grassland
        );

        let loosened = TerrainThresholds {
            desert_min_temperature: 0.5,
            desert_max_moisture: 0.5,
            ..TerrainThresholds::default()
        };
        assert_eq!(
            classify_with(elevation, temperature, moisture, &loosened),
            TerrainType::Desert
        );
    }
}
