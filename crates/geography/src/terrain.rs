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

    /// A per-terrain multiplier on the rate at which an individual's body
    /// temperature drifts toward their current tile's ambient value (see
    /// `SPEC-thermal-and-shelter.md` Task T1.2) — **lower means more
    /// buffered/sheltering** (slower drift toward a harsh ambient),
    /// higher means more exposed. A pure function of the existing enum:
    /// no new `Tile` field, no new variant, same shape as
    /// [`TerrainType::is_passable`].
    ///
    /// **Placeholder values, not calibrated** against any measured
    /// model — same status as every other uncalibrated constant this
    /// project has introduced so far (see `chronicle::era`'s
    /// `ERA_WINDOW_CAPACITY` for the same discipline). Exhaustive match,
    /// no wildcard arm, matching `chronicle::Era`'s classifier pattern —
    /// a future new variant fails to compile here until given a real
    /// value.
    ///
    /// Reasoning per terrain, lowest (most buffered) to highest (most
    /// exposed):
    /// - [`TerrainType::Forest`] (`0.15`): dense canopy cover is this
    ///   project's canonical example of natural shelter (see the spec's
    ///   Objective §2) — lowest value, by design.
    /// - [`TerrainType::Wetland`] (`0.4`): dense ground vegetation and
    ///   standing moisture give some buffering, short of a forest
    ///   canopy's overhead cover.
    /// - [`TerrainType::Highland`] (`0.5`): scrubbier cover than
    ///   lowland terrain, offset by greater wind exposure at elevation —
    ///   a middling value.
    /// - [`TerrainType::Coast`] (`0.55`): open, but adjacent large water
    ///   bodies moderate temperature swings somewhat versus fully open
    ///   inland terrain.
    /// - [`TerrainType::ShallowWater`] (`0.65`): open and directly
    ///   exposed, no ground cover at all.
    /// - [`TerrainType::Grassland`] (`0.7`): the spec's own "open
    ///   terrain" baseline — little to no cover.
    /// - [`TerrainType::Desert`] (`0.85`): open plus the most extreme
    ///   real ambient swings this project generates — maximally exposed
    ///   terrain that is still passable.
    /// - [`TerrainType::Mountain`], [`TerrainType::Ice`],
    ///   [`TerrainType::DeepOcean`] (`0.9`): all three are impassable
    ///   per [`TerrainType::is_passable`], so no individual is ever
    ///   actually standing "on" them in the habitable sense — grouped
    ///   with the single highest (most exposed) value, per the task's
    ///   own suggested treatment, rather than invented separately for
    ///   terrain nothing can occupy.
    pub fn thermal_buffer_coefficient(self) -> f32 {
        match self {
            TerrainType::Forest => 0.15,
            TerrainType::Wetland => 0.4,
            TerrainType::Highland => 0.5,
            TerrainType::Coast => 0.55,
            TerrainType::ShallowWater => 0.65,
            TerrainType::Grassland => 0.7,
            TerrainType::Desert => 0.85,
            TerrainType::Mountain | TerrainType::Ice | TerrainType::DeepOcean => 0.9,
        }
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

    // --- Task T1.2: thermal_buffer_coefficient ---

    #[test]
    fn forest_is_more_thermally_buffered_than_open_grassland() {
        // Dense canopy cover dampens drift toward ambient far better
        // than open grassland — the spec's own headline example.
        assert!(
            TerrainType::Forest.thermal_buffer_coefficient()
                < TerrainType::Grassland.thermal_buffer_coefficient()
        );
    }

    #[test]
    fn forest_is_more_thermally_buffered_than_desert_and_ice() {
        assert!(
            TerrainType::Forest.thermal_buffer_coefficient()
                < TerrainType::Desert.thermal_buffer_coefficient()
        );
        assert!(
            TerrainType::Forest.thermal_buffer_coefficient()
                < TerrainType::Ice.thermal_buffer_coefficient()
        );
    }

    #[test]
    fn every_terrain_type_has_a_coefficient_within_the_unit_interval() {
        // Exhaustiveness is enforced by the compiler (no wildcard arm in
        // thermal_buffer_coefficient's match); this test additionally
        // confirms every produced value is a sane multiplier.
        for terrain in [
            TerrainType::Grassland,
            TerrainType::Forest,
            TerrainType::Highland,
            TerrainType::Mountain,
            TerrainType::Desert,
            TerrainType::Wetland,
            TerrainType::Coast,
            TerrainType::ShallowWater,
            TerrainType::DeepOcean,
            TerrainType::Ice,
        ] {
            let coefficient = terrain.thermal_buffer_coefficient();
            assert!(
                (0.0..=1.0).contains(&coefficient),
                "{terrain:?} produced an out-of-range thermal buffer coefficient: {coefficient}"
            );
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
