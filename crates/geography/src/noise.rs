//! Deterministic smooth value noise. Every tile samples this as a pure
//! function of `(seed, global coordinates)`, which is what makes adjacent
//! regions' boundaries continuous "for free": there is no per-region
//! seam, just one field sampled at different points.

fn hash_to_unit(seed: u64, channel: u64, lattice_x: i64, lattice_y: i64) -> f32 {
    let mut h = seed ^ 0x9E37_79B9_7F4A_7C15;
    h ^= channel.wrapping_mul(0xA24B_AED4_963E_E407);
    h ^= (lattice_x as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = h.rotate_left(31).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= (lattice_y as u64).wrapping_mul(0x2545_F491_4F6C_DD1D);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    // Top 24 bits give ample precision for a [0, 1) float without bias
    // from the low bits of a multiplicative hash.
    ((h >> 40) as f32) / ((1u64 << 24) as f32)
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Bilinearly-interpolated value noise, sampled at a global tile
/// coordinate. `channel` lets elevation/temperature/moisture each use an
/// independent field from the same seed. `cell_size` controls how many
/// tiles separate lattice points (larger = smoother, lower-frequency).
pub fn value_noise(seed: u64, channel: u64, global_x: i64, global_y: i64, cell_size: i64) -> f32 {
    let x0 = global_x.div_euclid(cell_size);
    let y0 = global_y.div_euclid(cell_size);
    let x1 = x0 + 1;
    let y1 = y0 + 1;

    let fx = (global_x - x0 * cell_size) as f32 / cell_size as f32;
    let fy = (global_y - y0 * cell_size) as f32 / cell_size as f32;

    let v00 = hash_to_unit(seed, channel, x0, y0);
    let v10 = hash_to_unit(seed, channel, x1, y0);
    let v01 = hash_to_unit(seed, channel, x0, y1);
    let v11 = hash_to_unit(seed, channel, x1, y1);

    let sx = smoothstep(fx);
    let sy = smoothstep(fy);
    let top = lerp(v00, v10, sx);
    let bottom = lerp(v01, v11, sx);
    lerp(top, bottom, sy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_inputs_always_produce_the_same_value() {
        assert_eq!(
            value_noise(1, 0, 100, 200, 16),
            value_noise(1, 0, 100, 200, 16)
        );
    }

    #[test]
    fn output_stays_within_the_normalized_unit_range() {
        for x in -50..50 {
            for y in -50..50 {
                let v = value_noise(9, 0, x * 3, y * 3, 16);
                assert!(
                    (0.0..1.0).contains(&v),
                    "value {v} out of range at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn adjacent_coordinates_differ_by_only_a_small_step() {
        // Negative-style check: a non-interpolated hash (just noise, no
        // smoothing) would make this fail constantly, since neighboring
        // lattice-independent hashes are uncorrelated.
        let mut max_step: f32 = 0.0;
        for x in 0..500 {
            let a = value_noise(5, 0, x, 0, 16);
            let b = value_noise(5, 0, x + 1, 0, 16);
            max_step = max_step.max((a - b).abs());
        }
        assert!(max_step < 0.25, "max single-tile step was {max_step}");
    }

    #[test]
    fn different_channels_from_the_same_seed_produce_different_fields() {
        let elevation_like = value_noise(5, 0, 10, 10, 16);
        let temperature_like = value_noise(5, 1, 10, 10, 16);
        assert_ne!(elevation_like, temperature_like);
    }
}
