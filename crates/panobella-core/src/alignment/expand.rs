//! Overlap-guided pair expansion after the first solve.
//!
//! Stage-1 matching only tries the pairs the selection heuristic proposes
//! (a sequence window above eight images), and blind descriptor matching
//! loses many genuinely overlapping pairs on multi-row and spiral captures:
//! on handheld grids only 16 of 91 overlapping pairs were
//! verified, so loops stayed unconstrained and non-adjacent images
//! disagreed by tens of pixels where they meet.
//!
//! Once a global solution exists, every pair it predicts to overlap is
//! matched again with the descriptor search restricted to a radius around
//! each keypoint's predicted position (`recovery::guided_rematch`, the same
//! restricted race that recovers cross-row bridges). The proposals then pass
//! the STANDARD RANSAC verification and acceptance gates, so an expansion can
//! add constraints but never relaxes what a pair must show to be accepted.

use super::features::DetectionResult;
use super::matching::{MatchResult, RobustMatcher};
use super::pairs::ImagePair;
use super::recovery::{guided_rematch, RecoveryConfig};
use super::watch::Watch;
use crate::types::CameraPose;
use nalgebra::{Matrix3, Vector3};

/// Tunables of the expansion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExpansionConfig {
    /// Minimum predicted overlap (fraction of a sample grid over the
    /// smaller-overlap side) for a pair to be tried.
    pub min_overlap: f64,
    /// Search radius around the predicted position, as a fraction of the
    /// image diagonal (the first solution is only roughly right on the pairs
    /// it never saw).
    pub radius_fraction: f64,
    /// Ratio threshold inside the restricted candidate set.
    pub ratio_threshold: f32,
}

impl Default for ExpansionConfig {
    fn default() -> Self {
        Self {
            min_overlap: 0.15,
            radius_fraction: 0.025,
            ratio_threshold: 0.8,
        }
    }
}

/// Pinhole bearing in the solver's y-up camera frame (overlap is a coarse
/// decision; lens distortion does not change it).
fn bearing(size: (u32, u32), f: f64, px: f64, py: f64) -> Vector3<f64> {
    let cx = (size.0 as f64 - 1.0) * 0.5;
    let cy = (size.1 as f64 - 1.0) * 0.5;
    Vector3::new((px - cx) / f, (cy - py) / f, 1.0)
}

fn rotation(cam: &CameraPose) -> Matrix3<f64> {
    crate::ba::rotation_array_to_matrix(&cam.rotation)
}

/// Fraction of a 9×7 grid over image `a` that the solution places inside
/// image `b`'s frame. `CameraPose.rotation` maps camera bearings (y-up) to
/// the solver world, so `R_bᵀ R_a` carries camera `a` into camera `b`.
fn overlap(sizes: &[(u32, u32)], cams: &[CameraPose], a: usize, b: usize) -> f64 {
    let (wa, ha) = sizes[a];
    let (wb, hb) = sizes[b];
    let rel = rotation(&cams[b]).transpose() * rotation(&cams[a]);
    let f_b = cams[b].focal_length_px;
    let (cx, cy) = ((wb as f64 - 1.0) * 0.5, (hb as f64 - 1.0) * 0.5);
    let (mut inside, mut total) = (0usize, 0usize);
    for gy in 0..7 {
        for gx in 0..9 {
            let px = (gx as f64 + 0.5) / 9.0 * wa as f64;
            let py = (gy as f64 + 0.5) / 7.0 * ha as f64;
            total += 1;
            let u = bearing(sizes[a], cams[a].focal_length_px, px, py);
            let w = rel * u;
            if w.z <= 1e-6 {
                continue;
            }
            // Pinhole is enough to decide overlap.
            let (x, y) = (cx + f_b * w.x / w.z, cy - f_b * w.y / w.z);
            if x >= 0.0 && y >= 0.0 && x < wb as f64 && y < hb as f64 {
                inside += 1;
            }
        }
    }
    inside as f64 / total.max(1) as f64
}

/// Guided matches for every pair not in `verified` that the solved cameras
/// predict to overlap. Returns only pairs that pass the standard gates, in
/// pair order.
pub(crate) fn expand_pairs(
    matcher: &RobustMatcher,
    detections: &[DetectionResult],
    cameras: &[CameraPose],
    verified: &std::collections::BTreeSet<ImagePair>,
    cfg: ExpansionConfig,
    watch: &Watch,
) -> Vec<MatchResult> {
    let n = detections.len().min(cameras.len());
    let sizes: Vec<(u32, u32)> = detections.iter().map(|d| d.dimensions).collect();
    let mut candidates = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            let pair = ImagePair::new(i as u32, j as u32);
            if verified.contains(&pair) {
                continue;
            }
            let o = overlap(&sizes, cameras, i, j).min(overlap(&sizes, cameras, j, i));
            if o >= cfg.min_overlap {
                candidates.push(pair);
            }
        }
    }
    use rayon::prelude::*;
    let counter = watch.start("match", candidates.len());
    candidates
        .par_iter()
        .filter_map(|&pair| {
            watch.check().ok()?;
            let (i, j) = (pair.i as usize, pair.j as usize);
            let rel = rotation(&cameras[j]).transpose() * rotation(&cameras[i]);
            let r = [
                [rel[(0, 0)], rel[(0, 1)], rel[(0, 2)]],
                [rel[(1, 0)], rel[(1, 1)], rel[(1, 2)]],
                [rel[(2, 0)], rel[(2, 1)], rel[(2, 2)]],
            ];
            let (w, h) = sizes[i];
            let radius = cfg.radius_fraction * (w as f64).hypot(h as f64);
            let recovery = RecoveryConfig {
                guided_radius_px: radius,
                guided_ratio_threshold: cfg.ratio_threshold,
                ..RecoveryConfig::default()
            };
            let matched = guided_rematch(
                matcher,
                &detections[i],
                &detections[j],
                &r,
                cameras[i].focal_length_px,
                cameras[j].focal_length_px,
                &recovery,
                pair,
            )
            .ok()
            .filter(MatchResult::is_valid);
            counter.one_done();
            matched
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yawed(deg: f64, f: f64) -> CameraPose {
        let (s, c) = deg.to_radians().sin_cos();
        CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: f,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    #[test]
    fn overlap_follows_the_solved_rotation() {
        let sizes = [(1000, 800); 2];
        // Horizontal field of view ≈ 53° at f = 1000 on a 1000 px frame.
        let fraction = |deg: f64| {
            let cams = [yawed(0.0, 1000.0), yawed(deg, 1000.0)];
            overlap(&sizes, &cams, 0, 1).min(overlap(&sizes, &cams, 1, 0))
        };
        assert!((fraction(0.0) - 1.0).abs() < 1e-12);
        let near = fraction(15.0);
        assert!(near > 0.5 && near < 1.0, "{near}");
        assert!(fraction(45.0) < ExpansionConfig::default().min_overlap);
        assert_eq!(fraction(90.0), 0.0);
        assert_eq!(fraction(180.0), 0.0);
    }
}
