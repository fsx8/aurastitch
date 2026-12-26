use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::photometric::exposure::ImageGain;

/// White balance parameters for global adjustment and per-image offsets.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WhiteBalanceParams {
    /// Color temperature in Kelvin. Zero preserves the source white balance.
    #[serde(default = "WhiteBalanceParams::default_kelvin")]
    pub kelvin: u32,
    /// Tint adjustment (e.g., green-magenta).
    #[serde(default = "WhiteBalanceParams::default_tint")]
    pub tint: f32,
}

impl Default for WhiteBalanceParams {
    fn default() -> Self {
        Self {
            kelvin: Self::default_kelvin(),
            tint: Self::default_tint(),
        }
    }
}

impl WhiteBalanceParams {
    pub const AS_SHOT_KELVIN: u32 = 0;
    pub const KELVIN_MIN: u32 = 1000;
    pub const KELVIN_MAX: u32 = 40000;
    pub const TINT_MIN: f32 = -1.0;
    pub const TINT_MAX: f32 = 1.0;

    pub fn default_kelvin() -> u32 {
        5500 // Neutral daylight
    }

    pub fn default_tint() -> f32 {
        0.0 // No tint
    }

    pub fn sanitized(&self) -> Self {
        let kelvin = if self.kelvin == Self::AS_SHOT_KELVIN {
            self.kelvin
        } else {
            self.kelvin.clamp(Self::KELVIN_MIN, Self::KELVIN_MAX)
        };
        let tint = if self.tint.is_finite() {
            self.tint.clamp(Self::TINT_MIN, Self::TINT_MAX)
        } else {
            Self::default_tint()
        };
        Self { kelvin, tint }
    }
}

/// Per-image white balance override.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PerImageWhiteBalance {
    /// Offset to the global Kelvin value.
    #[serde(default)]
    pub kelvin_offset: i32,
    /// Offset to the global Tint value.
    #[serde(default)]
    pub tint_offset: f32,
}

impl Default for PerImageWhiteBalance {
    fn default() -> Self {
        Self {
            kelvin_offset: 0,
            tint_offset: 0.0,
        }
    }
}

/// Converts Kelvin and Tint to RGB gains.
/// Approximation based on standard color science principles.
pub fn kelvin_to_rgb_gains(kelvin: u32, tint: f32) -> [f32; 3] {
    if kelvin == WhiteBalanceParams::AS_SHOT_KELVIN {
        return relative_white_balance(
            kelvin_to_rgb_gains(WhiteBalanceParams::default_kelvin(), tint),
            kelvin_to_rgb_gains(WhiteBalanceParams::default_kelvin(), 0.0),
        );
    }
    let k = kelvin as f32 / 100.0;
    let mut r: f32;
    let mut g: f32;
    let mut b: f32;

    // Red
    if k <= 66.0 {
        r = 255.0;
    } else {
        r = k - 60.0;
        r = 329.698_73 * (r.powf(-0.133_204_76));
        r = r.clamp(0.0, 255.0);
    }

    // Green
    if k <= 66.0 {
        g = k;
        g = 99.470_8 * g.ln() - 161.119_57;
        g = g.clamp(0.0, 255.0);
    } else {
        g = k - 60.0;
        g = 288.122_16 * (g.powf(-0.075_514_846));
        g = g.clamp(0.0, 255.0);
    }

    // Blue
    if k >= 66.0 {
        b = 255.0;
    } else {
        b = k - 10.0;
        b = 138.517_73 * b.ln() - 305.044_8;
        b = b.clamp(0.0, 255.0);
    }

    // Normalize to 1.0 and apply tint
    let max_val = r.max(g).max(b);
    let mut r_gain = (r / max_val).powf(2.2);
    let mut g_gain = (g / max_val).powf(2.2);
    let mut b_gain = (b / max_val).powf(2.2);

    // Apply tint (simple green-magenta shift)
    // Positive tint -> more green, negative tint -> more magenta
    g_gain *= 1.0 + tint;
    r_gain *= 1.0 - tint / 2.0; // Counteract red/blue for magenta
    b_gain *= 1.0 - tint / 2.0;

    // Normalize gains so the brightest channel is 1.0
    let max_gain = r_gain.max(g_gain).max(b_gain);
    if max_gain > 0.0 {
        r_gain /= max_gain;
        g_gain /= max_gain;
        b_gain /= max_gain;
    }

    [r_gain, g_gain, b_gain]
}

fn relative_white_balance(gains: [f32; 3], base: [f32; 3]) -> [f32; 3] {
    let delta = std::array::from_fn::<_, 3, _>(|i| gains[i] / base[i]);
    let peak = delta[0].max(delta[1]).max(delta[2]);
    delta.map(|gain| gain / peak)
}

pub fn estimate_white_balance_from_neutral_sample(
    current: WhiteBalanceParams,
    sample_rgb_linear: [f32; 3],
) -> Option<WhiteBalanceParams> {
    let current = current.sanitized();
    let eps = 1e-6f32;
    if sample_rgb_linear.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let sample = [
        sample_rgb_linear[0].max(eps),
        sample_rgb_linear[1].max(eps),
        sample_rgb_linear[2].max(eps),
    ];

    let current_gains = kelvin_to_rgb_gains(current.kelvin, current.tint);
    let mut target = [
        current_gains[0] / sample[0],
        current_gains[1] / sample[1],
        current_gains[2] / sample[2],
    ];
    let norm = target[0].max(target[1]).max(target[2]).max(eps);
    for v in &mut target {
        *v /= norm;
    }

    fn gain_error(a: [f32; 3], b: [f32; 3]) -> f32 {
        let dr = a[0] - b[0];
        let dg = a[1] - b[1];
        let db = a[2] - b[2];
        dr * dr + dg * dg + db * db
    }

    let mut best = current;
    let mut best_err = gain_error(kelvin_to_rgb_gains(best.kelvin, best.tint), target);

    for kelvin in (WhiteBalanceParams::KELVIN_MIN..=WhiteBalanceParams::KELVIN_MAX).step_by(250) {
        for tint_step in -50..=50 {
            let tint = (tint_step as f32) * 0.02;
            let candidate = WhiteBalanceParams { kelvin, tint };
            let err = gain_error(
                kelvin_to_rgb_gains(candidate.kelvin, candidate.tint),
                target,
            );
            if err < best_err {
                best = candidate;
                best_err = err;
            }
        }
    }

    let fine_k_min = best
        .kelvin
        .saturating_sub(500)
        .max(WhiteBalanceParams::KELVIN_MIN);
    let fine_k_max = best
        .kelvin
        .saturating_add(500)
        .min(WhiteBalanceParams::KELVIN_MAX);
    let mut kelvin = fine_k_min;
    while kelvin <= fine_k_max {
        for tint_step in -20..=20 {
            let tint = (best.tint + (tint_step as f32) * 0.005)
                .clamp(WhiteBalanceParams::TINT_MIN, WhiteBalanceParams::TINT_MAX);
            let candidate = WhiteBalanceParams { kelvin, tint };
            let err = gain_error(
                kelvin_to_rgb_gains(candidate.kelvin, candidate.tint),
                target,
            );
            if err < best_err {
                best = candidate;
                best_err = err;
            }
        }
        kelvin = kelvin.saturating_add(25);
        if kelvin == 0 {
            break;
        }
    }

    Some(best.sanitized())
}

/// Per-image white-balance gain multipliers — exactly the factors
/// [`apply_white_balance_to_gains`] multiplies into image gains (global
/// Kelvin/tint, per-image offsets, group-averaged Kelvin/tint). Shared with
/// the EMoR response-fit stage, which must divide the same factors back out
/// of the pipeline exposure result to recover exposure-only seed gains
/// (the fit's exposure prior must not chase the white-balance tint).
pub fn white_balance_gain_factors(
    global_wb_params: &WhiteBalanceParams,
    per_image_wbs: &BTreeMap<u32, PerImageWhiteBalance>,
    wb_group_ids: Option<&BTreeMap<u32, String>>,
    image_count: usize,
) -> Vec<[f32; 3]> {
    let as_shot = global_wb_params.kelvin == WhiteBalanceParams::AS_SHOT_KELVIN;
    // The source may already be white-balanced by its camera or RAW decoder.
    // Apply offsets relative to the manual control's reference temperature.
    let start_kelvin = if as_shot {
        WhiteBalanceParams::default_kelvin()
    } else {
        global_wb_params.kelvin
    };
    let reference = as_shot.then(|| kelvin_to_rgb_gains(start_kelvin, 0.0));
    let mut image_wb_params = Vec::with_capacity(image_count);
    for idx in 0..image_count {
        let mut current_kelvin = start_kelvin;
        let mut current_tint = global_wb_params.tint;

        // Apply per-image overrides
        if let Some(per_image_wb) = per_image_wbs.get(&(idx as u32)) {
            // saturating: `kelvin_offset` is an unvalidated i32 from the
            // project file — a debug-build overflow panic / release wrap to
            // the 1000 K clamp is worse than saturating at the bound.
            current_kelvin = current_kelvin
                .saturating_add_signed(per_image_wb.kelvin_offset)
                .clamp(1000, 40000); // Clamp Kelvin to a reasonable range
            current_tint += per_image_wb.tint_offset;
            current_tint = current_tint.clamp(-1.0, 1.0); // Clamp tint
        }
        image_wb_params.push((current_kelvin, current_tint));
    }

    // Apply grouping logic.
    // If images are grouped, they should share identical gains.
    // We average the individual parameters for the group.
    let mut group_avg_params = BTreeMap::new(); // group_id -> (sum_kelvin, sum_tint, count)
    if let Some(groups) = wb_group_ids {
        for (idx, gid) in groups {
            if (*idx as usize) < image_wb_params.len() {
                let (k, t) = image_wb_params[*idx as usize];
                let entry = group_avg_params
                    .entry(gid.clone())
                    .or_insert((0.0f64, 0.0f64, 0usize));
                entry.0 += k as f64;
                entry.1 += t as f64;
                entry.2 += 1;
            }
        }
    }

    (0..image_count)
        .map(|idx| {
            let (current_kelvin, current_tint) =
                if let Some(gid) = wb_group_ids.and_then(|m| m.get(&(idx as u32))) {
                    let (sum_k, sum_t, count) = group_avg_params[gid];
                    if count > 0 {
                        (
                            (sum_k / count as f64).round() as u32,
                            (sum_t / count as f64) as f32,
                        )
                    } else {
                        image_wb_params[idx]
                    }
                } else {
                    image_wb_params[idx]
                };
            let gains = kelvin_to_rgb_gains(current_kelvin, current_tint);
            reference.map_or(gains, |base| relative_white_balance(gains, base))
        })
        .collect()
}

/// Applies white balance adjustments to the image gains.
pub fn apply_white_balance_to_gains(
    global_wb_params: &WhiteBalanceParams,
    per_image_wbs: &BTreeMap<u32, PerImageWhiteBalance>,
    wb_group_ids: Option<&BTreeMap<u32, String>>,
    gains: &mut [ImageGain],
) {
    let factors =
        white_balance_gain_factors(global_wb_params, per_image_wbs, wb_group_ids, gains.len());
    for (idx, gain) in gains.iter_mut().enumerate() {
        gain.gain_rgb[0] *= factors[idx][0];
        gain.gain_rgb[1] *= factors[idx][1];
        gain.gain_rgb[2] *= factors[idx][2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    #[test]
    fn white_balance_params_default_values() {
        let wb = WhiteBalanceParams::default();
        assert_eq!(wb.kelvin, 5500);
        assert_eq!(wb.tint, 0.0);
    }

    #[test]
    fn white_balance_params_sanitize_clamps_invalid_values() {
        let wb = WhiteBalanceParams {
            kelvin: 999_999,
            tint: f32::NAN,
        }
        .sanitized();
        assert_eq!(wb.kelvin, WhiteBalanceParams::KELVIN_MAX);
        assert_eq!(wb.tint, WhiteBalanceParams::default_tint());
    }

    #[test]
    fn per_image_white_balance_default_values() {
        let per_image_wb = PerImageWhiteBalance::default();
        assert_eq!(per_image_wb.kelvin_offset, 0);
        assert_eq!(per_image_wb.tint_offset, 0.0);
    }

    #[test]
    fn kelvin_to_rgb_gains_neutral_white() {
        let [r, g, b] = kelvin_to_rgb_gains(6500, 0.0); // 6500K is often considered more neutral in these algorithms
                                                        // Expect near 1.0 for all channels at neutral white
        assert_relative_eq!(r, 1.0, epsilon = 0.05);
        assert_relative_eq!(g, 1.0, epsilon = 0.05);
        assert_relative_eq!(b, 1.0, epsilon = 0.05);
    }

    #[test]
    fn kelvin_to_rgb_gains_warm_temperature() {
        // Lower Kelvin should result in less blue gain relative to red
        let [r, _g, b] = kelvin_to_rgb_gains(3000, 0.0);
        assert_relative_eq!(r, 1.0, epsilon = 0.001);
        assert!(b < 1.0);
        assert!(r > b);
    }

    #[test]
    fn as_shot_preserves_developed_sources_and_applies_relative_offsets() {
        let as_shot = WhiteBalanceParams {
            kelvin: 0,
            tint: 0.0,
        };
        assert_eq!(as_shot.sanitized(), as_shot);
        assert_eq!(kelvin_to_rgb_gains(0, 0.0), [1.0; 3]);
        let [r, g, b] = kelvin_to_rgb_gains(0, 0.2);
        assert_eq!(g, 1.0);
        assert_relative_eq!(r, b, epsilon = 1e-6);
        let offsets = BTreeMap::from([
            (0, PerImageWhiteBalance::default()),
            (
                1,
                PerImageWhiteBalance {
                    kelvin_offset: 1000,
                    tint_offset: 0.0,
                },
            ),
        ]);
        let factors = white_balance_gain_factors(&as_shot, &offsets, None, 2);
        assert_eq!(factors[0], [1.0; 3]);
        assert_eq!(factors[1][2], 1.0);
        assert!(factors[1][0] < factors[1][1]);
        assert!(factors[1][1] < factors[1][2]);
        let sample = [0.18; 3];
        assert_eq!(
            estimate_white_balance_from_neutral_sample(as_shot, sample),
            Some(as_shot)
        );
    }

    #[test]
    fn kelvin_to_rgb_gains_cool_temperature() {
        // Higher Kelvin should result in less red gain relative to blue
        let [r, _g, b] = kelvin_to_rgb_gains(10000, 0.0);
        assert_relative_eq!(b, 1.0, epsilon = 0.001);
        assert!(r < 1.0);
        assert!(b > r);
    }

    #[test]
    fn kelvin_to_rgb_gains_tint_effect() {
        // Positive tint -> more green relative to others
        let [r_pos, g_pos, b_pos] = kelvin_to_rgb_gains(6500, 0.1);
        assert_relative_eq!(g_pos, 1.0, epsilon = 0.001);
        assert!(r_pos < 1.0);
        assert!(b_pos < 1.0);

        // Negative tint -> more magenta (less green relative to others)
        let [r_neg, g_neg, b_neg] = kelvin_to_rgb_gains(6500, -0.1);
        assert!(g_neg < 1.0);
        assert!(r_neg > g_neg);
        assert!(b_neg > g_neg);
    }

    #[test]
    fn apply_white_balance_to_gains_no_override() {
        let wb_params = WhiteBalanceParams {
            kelvin: 4000,
            tint: 0.2,
        };
        let per_image_wbs = BTreeMap::new();
        let mut gains = vec![ImageGain::default(); 2];

        apply_white_balance_to_gains(&wb_params, &per_image_wbs, None, &mut gains);

        let [r_wb, g_wb, b_wb] = kelvin_to_rgb_gains(4000, 0.2);
        assert_relative_eq!(gains[0].gain_rgb[0], r_wb, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[1], g_wb, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[2], b_wb, epsilon = 0.001);
    }

    #[test]
    fn apply_white_balance_to_gains_with_override() {
        let wb_params = WhiteBalanceParams {
            kelvin: 5500,
            tint: 0.0,
        };
        let mut per_image_wbs = BTreeMap::new();
        per_image_wbs.insert(
            1,
            PerImageWhiteBalance {
                kelvin_offset: 1000,
                tint_offset: -0.1,
            },
        );
        let mut gains = vec![ImageGain::default(); 2];

        apply_white_balance_to_gains(&wb_params, &per_image_wbs, None, &mut gains);

        // Image 0 should use global params
        let [r0, g0, b0] = kelvin_to_rgb_gains(5500, 0.0);
        assert_relative_eq!(gains[0].gain_rgb[0], r0, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[1], g0, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[2], b0, epsilon = 0.001);

        // Image 1 should use overridden params (6500K, -0.1 tint)
        let [r1, g1, b1] = kelvin_to_rgb_gains(6500, -0.1);
        assert_relative_eq!(gains[1].gain_rgb[0], r1, epsilon = 0.001);
        assert_relative_eq!(gains[1].gain_rgb[1], g1, epsilon = 0.001);
        assert_relative_eq!(gains[1].gain_rgb[2], b1, epsilon = 0.001);
    }

    #[test]
    fn apply_white_balance_to_gains_clamps_values() {
        let wb_params = WhiteBalanceParams {
            kelvin: 5500,
            tint: 0.0,
        };
        let mut per_image_wbs = BTreeMap::new();
        per_image_wbs.insert(
            0,
            PerImageWhiteBalance {
                kelvin_offset: 50000, // Too high
                tint_offset: 5.0,     // Too high
            },
        );
        let mut gains = vec![ImageGain::default()];

        apply_white_balance_to_gains(&wb_params, &per_image_wbs, None, &mut gains);

        // clamped to 40000K and 1.0 tint
        let [r0, g0, b0] = kelvin_to_rgb_gains(40000, 1.0);
        assert_relative_eq!(gains[0].gain_rgb[0], r0, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[1], g0, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[2], b0, epsilon = 0.001);

        per_image_wbs.clear();
        per_image_wbs.insert(
            0,
            PerImageWhiteBalance {
                kelvin_offset: -50000, // Too low
                tint_offset: -5.0,     // Too low
            },
        );
        let mut gains_low = vec![ImageGain::default()];
        apply_white_balance_to_gains(&wb_params, &per_image_wbs, None, &mut gains_low);

        let [r1, g1, b1] = kelvin_to_rgb_gains(1000, -1.0);
        assert_relative_eq!(gains_low[0].gain_rgb[0], r1, epsilon = 0.001);
        assert_relative_eq!(gains_low[0].gain_rgb[1], g1, epsilon = 0.001);
        assert_relative_eq!(gains_low[0].gain_rgb[2], b1, epsilon = 0.001);
    }

    #[test]
    fn apply_white_balance_to_gains_honors_groups() {
        let wb_params = WhiteBalanceParams {
            kelvin: 5000,
            tint: 0.0,
        };
        let mut per_image_wbs = BTreeMap::new();
        // Image 0: 5000K + 0K = 5000K
        // Image 1: 5000K + 2000K = 7000K
        per_image_wbs.insert(
            1,
            PerImageWhiteBalance {
                kelvin_offset: 2000,
                tint_offset: 0.0,
            },
        );

        let mut groups = BTreeMap::new();
        groups.insert(0, "group1".to_string());
        groups.insert(1, "group1".to_string());

        let mut gains = vec![ImageGain::default(); 2];
        apply_white_balance_to_gains(&wb_params, &per_image_wbs, Some(&groups), &mut gains);

        // Group average: (5000 + 7000) / 2 = 6000K.
        let [r_avg, g_avg, b_avg] = kelvin_to_rgb_gains(6000, 0.0);

        assert_relative_eq!(gains[0].gain_rgb[0], r_avg, epsilon = 0.001);
        assert_relative_eq!(gains[1].gain_rgb[0], r_avg, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[1], g_avg, epsilon = 0.001);
        assert_relative_eq!(gains[1].gain_rgb[1], g_avg, epsilon = 0.001);
        assert_relative_eq!(gains[0].gain_rgb[2], b_avg, epsilon = 0.001);
        assert_relative_eq!(gains[1].gain_rgb[2], b_avg, epsilon = 0.001);
    }

    /// The factor helper must produce exactly what
    /// [`apply_white_balance_to_gains`] multiplies in (single source of
    /// truth), so the EMoR seed derivation can invert it.
    #[test]
    fn white_balance_gain_factors_match_apply() {
        let global = WhiteBalanceParams {
            kelvin: 4000,
            tint: 0.1,
        };
        let mut per_image = BTreeMap::new();
        per_image.insert(
            1,
            PerImageWhiteBalance {
                kelvin_offset: 1500,
                tint_offset: -0.2,
            },
        );
        let mut groups = BTreeMap::new();
        groups.insert(0, "g".to_string());
        groups.insert(1, "g".to_string());

        let factors = white_balance_gain_factors(&global, &per_image, Some(&groups), 2);
        let mut gains = vec![ImageGain::default(); 2];
        apply_white_balance_to_gains(&global, &per_image, Some(&groups), &mut gains);
        for (idx, gain) in gains.iter().enumerate() {
            for (&got, &want) in gain.gain_rgb.iter().zip(factors[idx].iter()) {
                assert_relative_eq!(got, want, epsilon = 1e-6);
            }
        }
        // Group averaging: both images share the group-average Kelvin/tint.
        assert_relative_eq!(factors[0][0], factors[1][0], epsilon = 1e-6);
        assert_relative_eq!(factors[0][2], factors[1][2], epsilon = 1e-6);
    }

    #[test]
    fn estimate_white_balance_from_neutral_sample_recovers_target_gains() {
        let current = WhiteBalanceParams {
            kelvin: 5500,
            tint: 0.0,
        };
        let expected = WhiteBalanceParams {
            kelvin: 4250,
            tint: 0.16,
        };

        let current_gains = kelvin_to_rgb_gains(current.kelvin, current.tint);
        let expected_gains = kelvin_to_rgb_gains(expected.kelvin, expected.tint);
        let sample = [
            current_gains[0] / expected_gains[0],
            current_gains[1] / expected_gains[1],
            current_gains[2] / expected_gains[2],
        ];

        let estimated = estimate_white_balance_from_neutral_sample(current, sample).unwrap();
        assert!((estimated.kelvin as i32 - expected.kelvin as i32).abs() <= 300);
        assert!((estimated.tint - expected.tint).abs() <= 0.06);
    }

    #[test]
    fn estimate_white_balance_from_neutral_sample_rejects_invalid_samples() {
        assert!(estimate_white_balance_from_neutral_sample(
            WhiteBalanceParams::default(),
            [f32::NAN, 0.5, 0.5],
        )
        .is_none());
    }
}
