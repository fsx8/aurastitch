//! Geometry-guided bridge recovery for disconnected verified match graphs.
//!
//! Multi-row captures (a yaw/pitch grid) routinely produce a verified match
//! graph that connects each row internally but has NO accepted edge between
//! rows, even though the rows genuinely overlap. The `synthetic-photo-multirow`
//! dataset shows why: for a cross-row pair the real ORB detector's
//! steered-BRIEF descriptors of the SAME world feature differ by ~41/256 bits
//! (median), while chance impostors from the 2000-keypoint pool reach ~24 bits
//! — the true partners lose the nearest-neighbor race before geometric
//! verification ever runs. The dominant descriptor error sources (measured on
//! that dataset) are
//!
//! 1. the intensity-centroid orientation estimate, which is not stable under
//!    the anisotropic local scaling a pitch rotation induces (median
//!    orientation disagreement ~17°, tail > 90°, and descriptor distance
//!    grows monotonically with that disagreement), and
//! 2. cross-pyramid-level descriptor comparisons, which are effectively
//!    random (~120/256 bits) because a level's patch footprint differs.
//!
//! Neither a wider ratio test nor a k-NN putative pool fixes the race: with
//! only ~1-2% true matches in a mutual-top-k pool, RANSAC cannot find the
//! consensus either. What DOES work is restricting the descriptor search
//! geometrically first: once a plausible relative rotation for the pair is
//! known, each keypoint has only a handful of candidates inside the
//! predicted-position radius, the true partner wins that tiny race, and the
//! STANDARD RANSAC verification + acceptance gates (unchanged thresholds)
//! apply to the recovered matches.
//!
//! The rotation prior comes from a 2-point-Kabsch RANSAC over the relative
//! rotation of the pair, using a mutual-top-k putative pool and the focal
//! length estimated by the per-component initial placement (the components
//! that the verified graph does connect). It runs only when the verified
//! graph is disconnected, so every capture that already aligns behaves
//! bit-for-bit as before, and unrelated captures still fail honestly (a
//! garbage pool yields no rotation consensus, and even a lucky consensus
//! must then pass the standard geometric gates).
//!
//! Known limitation (documented, intentional — do not "fix" by widening
//! gates): the rotation prior and the focal-from-component-placement path
//! feed PINHOLE bearings regardless of the images' lens groups
//! (`pinhole_bearing`/`pinhole_pixel` below); lens distortion and fisheye
//! mapping are not modeled. For fisheye lens groups the predicted positions
//! are therefore wrong, and bridge recovery essentially always fails
//! honestly for cross-row fisheye captures. That is the safe direction: a
//! wrong prior can only produce NO recovery (the standard RANSAC
//! verification + acceptance gates still run on anything the guided rematch
//! proposes), never a bad acceptance. Fisheye-aware priors are future work,
//! not a gate change.

use super::features::{DeterministicRng, KeypointDescriptor};
use super::matching::{KeypointMatch, MatchResult, RobustMatcher};
use super::pairs::ImagePair;
use crate::ba::kabsch_rotation;
use nalgebra::{Matrix3, Vector3};
use serde::{Deserialize, Serialize};

/// Tunables of the guided bridge recovery. All bounds are documented in the
/// module header; defaults were measured on the `synthetic-photo-multirow`
/// fixture (cross-row pairs: mutual-top-2 pools of ~1.7k with ~30 true
/// matches; consensus ~30 at 10 px; guided rematch then verifies 40+ inliers
/// through the standard gates).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RecoveryConfig {
    /// k for the mutual-top-k putative pool fed to the rotation search.
    pub pool_top_k: usize,
    /// Hard cap on rotation-search iterations (2-point Kabsch samples).
    pub rotation_iterations: u32,
    /// Consensus tolerance (px) when scoring a rotation hypothesis.
    pub rotation_inlier_px: f64,
    /// Minimum rotation consensus (pool matches consistent within
    /// `rotation_inlier_px`) required before a guided rematch is attempted.
    pub min_rotation_consensus: usize,
    /// Early-exit consensus for the rotation search (never exceeds what a
    /// true rotation produces on the fixture; far above chance clustering).
    pub early_exit_consensus: usize,
    /// Search radius (px) around the rotation-predicted position during the
    /// guided descriptor rematch.
    pub guided_radius_px: f64,
    /// Descriptor ratio threshold inside the geometry-restricted candidate
    /// set (binary descriptors). The restricted set is already geometry
    /// consistent, so this may sit slightly above the stage-1 threshold.
    pub guided_ratio_threshold: f32,
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        Self {
            pool_top_k: 2,
            rotation_iterations: 20_000,
            rotation_inlier_px: 10.0,
            min_rotation_consensus: 12,
            early_exit_consensus: 24,
            guided_radius_px: 15.0,
            guided_ratio_threshold: 0.85,
        }
    }
}

/// One putative correspondence from the mutual-top-k pool.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PutativeMatch {
    pub idx_i: u32,
    pub idx_j: u32,
    /// Descriptor distance (hamming for binary, euclidean for float).
    pub distance: f32,
}

/// Result of the rotation search: a relative rotation (camera-i frame ->
/// camera-j frame, solver y-up convention) plus the pool indices that
/// support it.
#[derive(Debug, Clone)]
pub(crate) struct RecoveredRotation {
    pub rotation: [[f64; 3]; 3],
    /// Indices into the putative pool consistent with the rotation.
    pub consensus: Vec<usize>,
}

/// Pinhole bearing for a pixel (solver y-up convention; mirrors
/// `ba::geometry::bearing_from_pixel_pinhole_yup`).
fn pinhole_bearing(size: (u32, u32), focal_px: f64, px: f64, py: f64) -> Vector3<f64> {
    let cx = (size.0 as f64 - 1.0) * 0.5;
    let cy = (size.1 as f64 - 1.0) * 0.5;
    let v = Vector3::new((px - cx) / focal_px, (cy - py) / focal_px, 1.0);
    let n = v.norm();
    if n.is_finite() && n > 0.0 {
        v / n
    } else {
        v
    }
}

/// Inverse of [`pinhole_bearing`].
fn pinhole_pixel(size: (u32, u32), focal_px: f64, b: Vector3<f64>) -> (f64, f64) {
    let cx = (size.0 as f64 - 1.0) * 0.5;
    let cy = (size.1 as f64 - 1.0) * 0.5;
    (cx + focal_px * (b.x / b.z), cy - focal_px * (b.y / b.z))
}

fn descriptor_distance(a: &KeypointDescriptor, b: &KeypointDescriptor) -> f32 {
    match (&a.descriptor, &b.descriptor) {
        (
            crate::alignment::features::Descriptor::Binary(_),
            crate::alignment::features::Descriptor::Binary(_),
        ) => a.descriptor.hamming_distance(&b.descriptor) as f32,
        (
            crate::alignment::features::Descriptor::Float(_),
            crate::alignment::features::Descriptor::Float(_),
        ) => a.descriptor.euclidean_distance(&b.descriptor),
        _ => f32::MAX,
    }
}

/// Deterministic top-k selection by (distance, index) with a bounded
/// insertion sort (k is tiny, so this beats a full O(n log n) sort of every
/// keypoint's candidate row).
fn top_k_indices(count: usize, k: usize, dist: &dyn Fn(usize) -> f32) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    let k = k.min(count).max(1);
    let mut best: Vec<(f32, usize)> = Vec::with_capacity(k + 1);
    for x in 0..count {
        let d = dist(x);
        if best.len() < k {
            best.push((d, x));
            best.sort_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
        } else {
            let worse = match best.last() {
                Some(w) => d > w.0 || (d == w.0 && x > w.1),
                None => false,
            };
            if !worse {
                best.pop();
                best.push((d, x));
                best.sort_by(|a, b| {
                    a.0.partial_cmp(&b.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.1.cmp(&b.1))
                });
            }
        }
    }
    best.into_iter().map(|(_, x)| x).collect()
}

/// Build the mutual top-`k` putative pool between two keypoint sets.
///
/// Each keypoint in i keeps its `k` nearest descriptors in j (ties broken by
/// lower index) and vice versa; a pair enters the pool only when both sides
/// agree. The result is deterministic and sorted by (distance, idx_i,
/// idx_j), truncated to `max_pool` entries.
pub(crate) fn mutual_topk_pool(
    kps_i: &[KeypointDescriptor],
    kps_j: &[KeypointDescriptor],
    k: usize,
    max_pool: usize,
) -> Vec<PutativeMatch> {
    let k = k.max(1);

    let mut forward: Vec<Vec<usize>> = Vec::with_capacity(kps_i.len());
    for a in kps_i {
        forward.push(top_k_indices(kps_j.len(), k, &|b| {
            descriptor_distance(a, &kps_j[b])
        }));
    }
    let mut backward: Vec<Vec<usize>> = Vec::with_capacity(kps_j.len());
    for b in kps_j {
        backward.push(top_k_indices(kps_i.len(), k, &|a| {
            descriptor_distance(&kps_i[a], b)
        }));
    }

    let mut pool: Vec<PutativeMatch> = Vec::new();
    for (a, tops) in forward.iter().enumerate() {
        for &b in tops {
            if backward[b].contains(&a) {
                pool.push(PutativeMatch {
                    idx_i: a as u32,
                    idx_j: b as u32,
                    distance: descriptor_distance(&kps_i[a], &kps_j[b]),
                });
            }
        }
    }
    // Deterministic order: best descriptors first (for the max_pool
    // truncation), then by index; duplicates (same pair seen from both
    // directions) collapse.
    pool.sort_unstable_by(|a, b| {
        a.distance
            .partial_cmp(&b.distance)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.idx_i.cmp(&b.idx_i))
            .then_with(|| a.idx_j.cmp(&b.idx_j))
    });
    pool.dedup_by(|a, b| a.idx_i == b.idx_i && a.idx_j == b.idx_j);
    if pool.len() > max_pool {
        pool.truncate(max_pool);
    }
    pool
}

/// Spatial bucket index over keypoint positions for radius queries.
struct SpatialIndex {
    cell: f64,
    origin_x: f64,
    origin_y: f64,
    cells_w: usize,
    cells_h: usize,
    buckets: Vec<Vec<u32>>,
}

impl SpatialIndex {
    fn new(points: &[(f64, f64)], radius: f64) -> Self {
        let cell = radius.max(1.0);
        let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        let cells_w = (((max_x - min_x) / cell).floor() as usize + 1).max(1);
        let cells_h = (((max_y - min_y) / cell).floor() as usize + 1).max(1);
        let mut buckets = vec![Vec::new(); cells_w * cells_h];
        for (idx, (x, y)) in points.iter().enumerate() {
            let cx = (((x - min_x) / cell).floor() as usize).min(cells_w - 1);
            let cy = (((y - min_y) / cell).floor() as usize).min(cells_h - 1);
            buckets[cy * cells_w + cx].push(idx as u32);
        }
        Self {
            cell,
            origin_x: min_x,
            origin_y: min_y,
            cells_w,
            cells_h,
            buckets,
        }
    }

    /// Indices of points within `radius` of (x, y), in deterministic order.
    fn query(&self, x: f64, y: f64, radius: f64) -> Vec<u32> {
        let mut out = Vec::new();
        let cx =
            (((x - self.origin_x) / self.cell).floor() as i64).clamp(0, self.cells_w as i64 - 1);
        let cy =
            (((y - self.origin_y) / self.cell).floor() as i64).clamp(0, self.cells_h as i64 - 1);
        let span = (radius / self.cell).ceil() as i64;
        for gy in (cy - span)..=(cy + span) {
            if gy < 0 || gy >= self.cells_h as i64 {
                continue;
            }
            for gx in (cx - span)..=(cx + span) {
                if gx < 0 || gx >= self.cells_w as i64 {
                    continue;
                }
                out.extend_from_slice(&self.buckets[(gy as usize) * self.cells_w + gx as usize]);
            }
        }
        out.sort_unstable();
        out
    }
}

/// Exact rotation mapping ray `u1` onto `v1` and `u2` into `v2`'s plane
/// (TRIAD / Gram-Schmidt frame alignment). Used for 2-point RANSAC
/// hypothesis generation: it is O(1) with no SVD, and hypothesis precision
/// is restored by the consensus-refit step afterwards.
fn triad_rotation(
    u1: Vector3<f64>,
    u2: Vector3<f64>,
    v1: Vector3<f64>,
    v2: Vector3<f64>,
) -> Option<Matrix3<f64>> {
    let n_u = u1.cross(&u2);
    let n_v = v1.cross(&v2);
    if n_u.norm() < 1e-9 || n_v.norm() < 1e-9 {
        return None;
    }
    let ux = u1.normalize();
    let uz = n_u.normalize();
    let uy = uz.cross(&ux);
    let vx = v1.normalize();
    let vz = n_v.normalize();
    let vy = vz.cross(&vx);
    Some(Matrix3::from_columns(&[vx, vy, vz]) * Matrix3::from_columns(&[ux, uy, uz]).transpose())
}

/// Deterministic 2-point TRIAD RANSAC over the relative rotation for one
/// image pair (rotation-only prior; the standard homography verification
/// runs afterwards on the guided rematch output).
///
/// `focal_i` / `focal_j` seed the bearing model for each side (the
/// per-component initial placement supplies them; a bridge may join
/// components with DIFFERENT estimated focals — one mean focal would put
/// every j-side prediction off by the focal ratio and lose the consensus).
/// Hypotheses come from sampled pool pairs, which avoids the sub-degree
/// scoring basins that make a fixed SO(3) grid useless at this tolerance.
/// Scoring is two-stage: a fixed-stride subset screens hypotheses, and only
/// promising ones score the full pool.
#[allow(clippy::too_many_arguments)]
pub(crate) fn search_relative_rotation(
    kps_i: &[KeypointDescriptor],
    kps_j: &[KeypointDescriptor],
    size_i: (u32, u32),
    size_j: (u32, u32),
    pool: &[PutativeMatch],
    focal_i: f64,
    focal_j: f64,
    cfg: &RecoveryConfig,
    rng_seed: u64,
) -> Option<RecoveredRotation> {
    if pool.len() < 2
        || !(focal_i.is_finite() && focal_i > 0.0)
        || !(focal_j.is_finite() && focal_j > 0.0)
    {
        return None;
    }
    // Bearings for the i-side pool points (the j side is scored in pixels).
    let bearings: Vec<Vector3<f64>> = pool
        .iter()
        .map(|m| {
            let kp = &kps_i[m.idx_i as usize].keypoint;
            pinhole_bearing(size_i, focal_i, kp.x as f64, kp.y as f64)
        })
        .collect();
    let j_bearings: Vec<Vector3<f64>> = pool
        .iter()
        .map(|m| {
            let kp = &kps_j[m.idx_j as usize].keypoint;
            pinhole_bearing(size_j, focal_j, kp.x as f64, kp.y as f64)
        })
        .collect();
    let j_pixels: Vec<(f64, f64)> = j_bearings
        .iter()
        .map(|b| pinhole_pixel(size_j, focal_j, *b))
        .collect();

    let tol2 = cfg.rotation_inlier_px * cfg.rotation_inlier_px;
    let score_from = |r: &Matrix3<f64>, start: usize, stride: usize| -> (usize, Vec<usize>) {
        let mut count = 0usize;
        let mut which = Vec::new();
        for idx in (start..bearings.len()).step_by(stride.max(1)) {
            let w = r * bearings[idx];
            if w.z <= 1e-9 {
                continue;
            }
            let (px, py) = pinhole_pixel(size_j, focal_j, w);
            let dx = px - j_pixels[idx].0;
            let dy = py - j_pixels[idx].1;
            if dx * dx + dy * dy < tol2 {
                count += 1;
                which.push(idx);
            }
        }
        (count, which)
    };
    // Screening subset: ~256 entries at a fixed stride (deterministic).
    let stride = (bearings.len() / 256).max(1);
    let partial_min = if stride == 1 { 0 } else { 3 };

    let mut rng = DeterministicRng::new(rng_seed);
    let mut best: Option<(usize, Matrix3<f64>, Vec<usize>)> = None;
    let n = pool.len();
    for _ in 0..cfg.rotation_iterations {
        let s1 = rng.next_usize(n);
        let s2 = loop {
            let s = rng.next_usize(n);
            if s != s1 {
                break s;
            }
        };
        // Degenerate sample guard: nearly parallel rays carry no rotation
        // information about the axis they share.
        if bearings[s1].cross(&bearings[s2]).norm() < 1e-6
            || j_bearings[s1].cross(&j_bearings[s2]).norm() < 1e-6
        {
            continue;
        }
        let Some(r) = triad_rotation(bearings[s1], bearings[s2], j_bearings[s1], j_bearings[s2])
        else {
            continue;
        };
        // Cheap screen first; only promising hypotheses score everything.
        if partial_min > 0 {
            let (partial, _) = score_from(&r, 0, stride);
            if partial < partial_min {
                continue;
            }
        }
        let (count, which) = score_from(&r, 0, 1);
        if best.as_ref().is_none_or(|(c, _, _)| count > *c) {
            best = Some((count, r, which));
        }
        if count >= cfg.early_exit_consensus {
            break;
        }
    }
    let (mut best_count, mut best_r, mut best_which) = best?;
    if best_count < cfg.min_rotation_consensus {
        return None;
    }

    // Refine: re-fit the rotation on its own consensus set (rotation-only
    // Kabsch over all supporting bearings), keeping improvements.
    for _ in 0..3 {
        if best_which.len() < 2 {
            break;
        }
        let from: Vec<Vector3<f64>> = best_which.iter().map(|&k| bearings[k]).collect();
        let to: Vec<Vector3<f64>> = best_which.iter().map(|&k| j_bearings[k]).collect();
        let Ok(refined) = kabsch_rotation(&from, &to) else {
            break;
        };
        let (count, which) = score_from(&refined, 0, 1);
        if count >= best_count {
            best_count = count;
            best_r = refined;
            best_which = which;
        } else {
            break;
        }
    }

    if best_count < cfg.min_rotation_consensus {
        return None;
    }
    Some(RecoveredRotation {
        rotation: [
            [best_r[(0, 0)], best_r[(0, 1)], best_r[(0, 2)]],
            [best_r[(1, 0)], best_r[(1, 1)], best_r[(1, 2)]],
            [best_r[(2, 0)], best_r[(2, 1)], best_r[(2, 2)]],
        ],
        consensus: best_which,
    })
}

/// Geometry-guided restricted rematch for one pair, given a rotation prior.
///
/// For each keypoint in i the predicted position in j is computed through
/// the rotation; descriptor matching is restricted to candidates inside
/// `cfg.guided_radius_px`, with the same ratio + mutual discipline as the
/// stage-1 matcher (mutual is evaluated symmetrically inside the restricted
/// sets). `focal_i` / `focal_j` seed each side's bearing model (see
/// [`search_relative_rotation`]). The surviving matches then go through the
/// STANDARD RANSAC verification and acceptance gates via
/// [`RobustMatcher::finalize_matches`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn guided_rematch(
    matcher: &RobustMatcher,
    img_i: &crate::alignment::features::DetectionResult,
    img_j: &crate::alignment::features::DetectionResult,
    rotation: &[[f64; 3]; 3],
    focal_i: f64,
    focal_j: f64,
    cfg: &RecoveryConfig,
    pair: ImagePair,
) -> crate::alignment::Result<MatchResult> {
    let kps_i = &img_i.keypoints;
    let kps_j = &img_j.keypoints;
    let size_i = img_i.dimensions;
    let size_j = img_j.dimensions;
    let start = std::time::Instant::now();
    let r = Matrix3::new(
        rotation[0][0],
        rotation[0][1],
        rotation[0][2],
        rotation[1][0],
        rotation[1][1],
        rotation[1][2],
        rotation[2][0],
        rotation[2][1],
        rotation[2][2],
    );
    let r_t = r.transpose();

    let reject = |reason: String, start: std::time::Instant| -> MatchResult {
        MatchResult {
            pair,
            num_raw_matches: 0,
            num_inliers: 0,
            inlier_ratio: 0.0,
            inlier_matches: Vec::new(),
            all_matches: Vec::new(),
            transform: None,
            residuals: Default::default(),
            match_ms: start.elapsed().as_secs_f64() * 1000.0,
            rejection_reason: Some(reason),
            recovered_by_bridge: false,
        }
    };

    if kps_i.is_empty() || kps_j.is_empty() {
        return Ok(reject("Guided rematch: no keypoints".to_string(), start));
    }

    let index_j = SpatialIndex::new(
        &kps_j
            .iter()
            .map(|k| (k.keypoint.x as f64, k.keypoint.y as f64))
            .collect::<Vec<_>>(),
        cfg.guided_radius_px,
    );
    let index_i = SpatialIndex::new(
        &kps_i
            .iter()
            .map(|k| (k.keypoint.x as f64, k.keypoint.y as f64))
            .collect::<Vec<_>>(),
        cfg.guided_radius_px,
    );

    let radius = cfg.guided_radius_px;
    // Forward pass: best (ratio-gated) restricted candidate for each a.
    let mut forward_best: Vec<Option<(f32, u32)>> = Vec::with_capacity(kps_i.len());
    for a in kps_i {
        let u = pinhole_bearing(size_i, focal_i, a.keypoint.x as f64, a.keypoint.y as f64);
        let w = r * u;
        if w.z <= 1e-9 {
            // Behind the camera: no plausible overlap for this keypoint.
            forward_best.push(None);
            continue;
        }
        let predicted = pinhole_pixel(size_j, focal_j, w);
        if predicted.0 < -radius
            || predicted.0 >= size_j.0 as f64 + radius
            || predicted.1 < -radius
            || predicted.1 >= size_j.1 as f64 + radius
        {
            forward_best.push(None);
            continue;
        }
        let cands = index_j.query(predicted.0, predicted.1, radius);
        let mut best: Option<(f32, u32)> = None; // (dist, idx_j)
        let mut second = f32::MAX;
        for &b in &cands {
            let d = descriptor_distance(a, &kps_j[b as usize]);
            if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                second = best.map(|(bd, _)| bd).unwrap_or(f32::MAX);
                best = Some((d, b));
            } else if d < second {
                second = d;
            }
        }
        let Some((bd, bj)) = best else {
            forward_best.push(None);
            continue;
        };
        // Ratio gate inside the restricted set; a unique candidate passes
        // (there is no competitor to be ambiguous against).
        if second != f32::MAX && bd >= cfg.guided_ratio_threshold * second {
            forward_best.push(None);
            continue;
        }
        forward_best.push(Some((bd, bj)));
    }

    // Mutual check: the candidate's best restricted match in i must be us.
    let mut raw: Vec<KeypointMatch> = Vec::new();
    for (ai, entry) in forward_best.iter().enumerate() {
        let Some((bd, bj)) = entry else { continue };
        let b = &kps_j[*bj as usize];
        let v = pinhole_bearing(size_j, focal_j, b.keypoint.x as f64, b.keypoint.y as f64);
        let w = r_t * v;
        let back = if w.z > 1e-9 {
            pinhole_pixel(size_i, focal_i, w)
        } else {
            continue;
        };
        let cands = index_i.query(back.0, back.1, radius);
        let mut best_dist = f32::MAX;
        let mut best_idx: Option<u32> = None;
        for &a2 in &cands {
            let d = descriptor_distance(&kps_i[a2 as usize], b);
            if d < best_dist {
                best_dist = d;
                best_idx = Some(a2);
            }
        }
        if best_idx == Some(ai as u32) {
            raw.push(KeypointMatch {
                idx_i: ai as u32,
                idx_j: *bj,
                distance: *bd,
                is_inlier: false,
                reprojection_error_px: 0.0,
            });
        }
    }

    // Deterministic ordering identical to the stage-1 matcher.
    raw.sort_by(|a, b| {
        a.distance
            .partial_cmp(&b.distance)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.idx_i.cmp(&b.idx_i))
    });
    if raw.len() > 500 {
        raw.truncate(500);
    }

    matcher.finalize_matches(raw, img_i, img_j, pair, false, start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::features::{
        Descriptor, FeatureConfig, FeatureDetector, FeatureExtractor,
    };
    use crate::alignment::matching::RansacConfig;
    use crate::alignment::pairs::ImagePair;
    use image::DynamicImage;

    const W: u32 = 640;
    const H: u32 = 480;
    const F: f64 = 780.0;

    fn rot_yx(yaw_deg: f64, pitch_deg: f64) -> Matrix3<f64> {
        // Same convention as the synthetic-photo generator: world = R * local.
        let (sy, cy) = yaw_deg.to_radians().sin_cos();
        let (sp, cp) = pitch_deg.to_radians().sin_cos();
        Matrix3::new(cy, 0.0, sy, sp * sy, cp, -sp * cy, -cp * sy, sp, cp * cy)
    }

    fn render_pair_fixture(yaw: f64, pitch: f64) -> DynamicImage {
        render_pair_fixture_salted(yaw, pitch, 0)
    }

    /// Salted variant: `salt = 0` is byte-identical to the historical
    /// fixture; a non-zero salt relabels the texture lattice (different
    /// content, same statistics) the same way the P5 harness composes
    /// scenes. Used to reproduce harness cases in tests.
    fn render_pair_fixture_salted(yaw: f64, pitch: f64, salt: u64) -> DynamicImage {
        // Render through the SAME math as aurastitch-tests' synthetic_photo
        // generator (hash texture + warp + per-pixel grain, wall at depth
        // 4000, rotated pinhole camera) so the test reproduces the audited
        // fixture's descriptor behavior exactly. Kept local so the test has
        // no dataset dependency.
        let mut img = image::RgbImage::new(W, H);
        let r = rot_yx(yaw, pitch);
        let hash2 = |ix: i64, iy: i64, salt: u64| -> f64 {
            let mut h = (ix as u64).wrapping_mul(0x9E3779B97F4A7C15)
                ^ (iy as u64).wrapping_mul(0xC2B2AE3D27D4EB4F)
                ^ salt.wrapping_mul(0x165667B19E3779F9);
            h ^= h >> 33;
            h = h.wrapping_mul(0xff51afd7ed558ccd);
            h ^= h >> 33;
            ((h >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let value_noise = |x: f64, y: f64, cell: f64, salt: u64| -> f64 {
            let fx = x / cell;
            let fy = y / cell;
            let ix = fx.floor();
            let iy = fy.floor();
            let tx = fx - ix;
            let ty = fy - iy;
            let sx = tx * tx * (3.0 - 2.0 * tx);
            let sy = ty * ty * (3.0 - 2.0 * ty);
            let a = hash2(ix as i64, iy as i64, salt);
            let b = hash2(ix as i64 + 1, iy as i64, salt);
            let c = hash2(ix as i64, iy as i64 + 1, salt);
            let d = hash2(ix as i64 + 1, iy as i64 + 1, salt);
            a + (b - a) * sx + (c - a) * sy + (a - b - c + d) * sx * sy
        };
        let texture = |x: f64, y: f64| -> f64 {
            let warp_a = value_noise(x, y, 420.0, salt ^ 5) - 0.5;
            let warp_b = value_noise(x, y, 520.0, salt ^ 6) - 0.5;
            let grid = ((x + 220.0 * warp_a) * 0.031).sin() * ((y + 220.0 * warp_b) * 0.027).sin();
            let coarse = hash2(
                (x / 240.0).floor() as i64,
                (y / 240.0).floor() as i64,
                salt ^ 1,
            );
            let medium = value_noise(x, y, 80.0, salt ^ 2);
            let v = 0.45 + 0.3 * grid + 0.12 * coarse + 0.13 * medium;
            v.clamp(0.0, 1.0)
        };
        let grain = |px: u32, py: u32| -> f64 { (hash2(px as i64, py as i64, 9) - 0.5) * 0.08 };
        for py in 0..H {
            for px in 0..W {
                let xc = (px as f64 + 0.5 - W as f64 / 2.0) / F;
                let yc = (H as f64 / 2.0 - (py as f64 + 0.5)) / F;
                let local = Vector3::new(xc, yc, 1.0);
                let world = r * local;
                let shade = if world.z > 1e-9 {
                    let x = world.x / world.z * 4000.0;
                    let y = world.y / world.z * 4000.0;
                    texture(x, y)
                } else {
                    0.05
                };
                let v = ((shade + grain(px, py)) * 255.0).round().clamp(0.0, 255.0) as u8;
                img.put_pixel(px, py, image::Rgb([v, v, v]));
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    fn orb_detect(images: &[DynamicImage]) -> Vec<Vec<KeypointDescriptor>> {
        let cfg = FeatureConfig {
            detector: FeatureDetector::OrbRust,
            ..Default::default()
        };
        let extractor = FeatureExtractor::new(cfg);
        images
            .iter()
            .enumerate()
            .map(|(idx, img)| {
                extractor
                    .detect(img, idx as u32, None)
                    .expect("detect")
                    .keypoints
            })
            .collect()
    }

    /// End-to-end recovery on a synthetic cross-row pair rendered through the
    /// fixture camera model: stage-1 matching rejects the pair, the rotation
    /// search finds the true relative rotation, and the guided rematch
    /// verifies it through the standard gates.
    #[test]
    fn recovery_verifies_true_cross_row_pair() {
        // Same row geometry as the audited fixture: 24 deg pitch difference.
        let a = render_pair_fixture(-15.0, -12.0);
        let b = render_pair_fixture(-15.0, 12.0);
        let kps = orb_detect(&[a, b]);
        let det =
            |idx: u32, kps: Vec<KeypointDescriptor>| crate::alignment::features::DetectionResult {
                image_idx: idx,
                dimensions: (W, H),
                keypoints: kps,
                quality: Default::default(),
                pyramid_scales: vec![1.0],
                detection_ms: 0.0,
            };

        // Stage 1 must reject (the failure this module exists for).
        let matcher = RobustMatcher::new(RansacConfig::default());
        let stage1 = matcher
            .match_pair(
                &det(0, kps[0].clone()),
                &det(1, kps[1].clone()),
                ImagePair::new(0, 1),
            )
            .expect("stage1 runs");
        assert!(
            !stage1.is_valid(),
            "stage 1 should reject the un-guided cross-row pair (inliers {})",
            stage1.num_inliers
        );

        let cfg = RecoveryConfig::default();
        let pool = mutual_topk_pool(&kps[0], &kps[1], cfg.pool_top_k, 4096);
        assert!(
            pool.len() >= 200,
            "mutual top-k pool should be substantial, got {}",
            pool.len()
        );
        let rec = search_relative_rotation(&kps[0], &kps[1], (W, H), (W, H), &pool, F, F, &cfg, 42)
            .expect("rotation search must find a consensus for a true cross-row pair");
        assert!(
            rec.consensus.len() >= cfg.min_rotation_consensus,
            "consensus {} below minimum",
            rec.consensus.len()
        );

        // The recovered rotation must be close to ground truth. The pair map
        // i->j is R_j^T R_i with R = R_x(pitch) R_y(yaw); for the (-15,-12)
        // -> (-15,+12) pair that is R_y(15) R_x(-24) R_y(-15) (a pitch
        // rotation conjugated by the shared yaw, NOT a pure X rotation).
        let r = Matrix3::new(
            rec.rotation[0][0],
            rec.rotation[0][1],
            rec.rotation[0][2],
            rec.rotation[1][0],
            rec.rotation[1][1],
            rec.rotation[1][2],
            rec.rotation[2][0],
            rec.rotation[2][1],
            rec.rotation[2][2],
        );
        let gt = rot_yx(-15.0, 12.0).transpose() * rot_yx(-15.0, -12.0);
        let mut max_angle = 0.0f64;
        for dz in [-0.3, 0.0, 0.3] {
            for dx in [-0.3, 0.0, 0.3] {
                let u = Vector3::new(dx, dz, 1.0).normalize();
                let a = (r * u).normalize().dot(&(gt * u).normalize());
                max_angle = max_angle.max(a.clamp(-1.0, 1.0).acos().to_degrees());
            }
        }
        assert!(
            max_angle < 2.0,
            "recovered rotation off by up to {max_angle:.2} deg"
        );

        // Guided rematch must verify through the standard gates.
        let cfg2 = RecoveryConfig::default();
        let result = guided_rematch(
            &matcher,
            &det(0, kps[0].clone()),
            &det(1, kps[1].clone()),
            &rec.rotation,
            F,
            F,
            &cfg2,
            ImagePair::new(0, 1),
        )
        .expect("guided rematch runs");
        assert!(
            result.is_valid(),
            "guided rematch must verify the true pair (raw {} inliers {:?})",
            result.num_raw_matches,
            result.rejection_reason
        );
        assert!(result.num_inliers >= RansacConfig::default().min_inliers);
    }

    /// Unrelated content: the rotation search finds no consensus (or a lucky
    /// one collapses at the gates) and the guided rematch must stay invalid.
    #[test]
    fn recovery_rejects_unrelated_pair() {
        // Two different hash textures (different salts) at identical cameras.
        let a = render_pair_fixture(0.0, 0.0);
        // Distinct scene: coarse ring pattern instead of the wall texture.
        let mut b_img = image::RgbImage::new(W, H);
        for py in 0..H {
            for px in 0..W {
                let dx = px as f64 - W as f64 / 2.0;
                let dy = py as f64 - H as f64 / 2.0;
                let ring = (((dx * dx + dy * dy) as i64) % 97) as f64 / 97.0;
                let g = (ring * 255.0) as u8;
                b_img.put_pixel(px, py, image::Rgb([g, g / 2, 255 - g]));
            }
        }
        let b = DynamicImage::ImageRgb8(b_img);
        let kps = orb_detect(&[a, b]);

        let cfg = RecoveryConfig::default();
        let pool = mutual_topk_pool(&kps[0], &kps[1], cfg.pool_top_k, 4096);
        let rec = search_relative_rotation(&kps[0], &kps[1], (W, H), (W, H), &pool, F, F, &cfg, 42);
        if let Some(rec) = rec {
            // A lucky consensus must not survive the guided rematch gates.
            let matcher = RobustMatcher::new(RansacConfig::default());
            let det = |idx: u32, kps: Vec<KeypointDescriptor>| {
                crate::alignment::features::DetectionResult {
                    image_idx: idx,
                    dimensions: (W, H),
                    keypoints: kps,
                    quality: Default::default(),
                    pyramid_scales: vec![1.0],
                    detection_ms: 0.0,
                }
            };
            let result = guided_rematch(
                &matcher,
                &det(0, kps[0].clone()),
                &det(1, kps[1].clone()),
                &rec.rotation,
                F,
                F,
                &cfg,
                ImagePair::new(0, 1),
            )
            .expect("guided rematch runs");
            assert!(
                !result.is_valid(),
                "unrelated pair must not verify via recovery (inliers {})",
                result.num_inliers
            );
        }
        // Either way the pair must not produce a valid bridge.
    }

    /// Synthetic rotation-consistency unit: two synthetic keypoint sets
    /// related by a known rotation, with descriptors that identify the true
    /// partner, are recovered exactly.
    #[test]
    fn rotation_search_recovers_synthetic_rotation() {
        // Grid of keypoints in i; j = same world points under a known
        // rotation; descriptors = identity-derived binary codes with noise.
        let rot = rot_yx(17.0, -9.0);
        let mut kps_i = Vec::new();
        let mut kps_j = Vec::new();
        for gy in 0..20 {
            for gx in 0..20 {
                let px = 40.0 + gx as f64 * 28.0;
                let py = 40.0 + gy as f64 * 21.0;
                let u = pinhole_bearing((W, H), F, px, py);
                let w = rot * u;
                if w.z <= 0.05 {
                    continue;
                }
                let (qx, qy) = pinhole_pixel((W, H), F, w);
                if qx < 0.0 || qx >= W as f64 || qy < 0.0 || qy >= H as f64 {
                    continue;
                }
                let mut desc = vec![0u8; 32];
                let id = (gy * 20 + gx) as u64;
                for (byte_idx, byte) in desc.iter_mut().enumerate() {
                    let mut h = (id ^ (byte_idx as u64).wrapping_mul(0x100000001B3))
                        .wrapping_mul(0xff51afd7ed558ccd);
                    h ^= h >> 33;
                    *byte = (h >> 24) as u8;
                }
                let mut desc_j = desc.clone();
                desc_j[0] ^= 0b11; // small descriptor noise on the partner
                kps_i.push(kp(px as f32, py as f32, desc));
                kps_j.push(kp(qx as f32, qy as f32, desc_j));
            }
        }
        // Impostors: random descriptors at random spots in j.
        let mut rng = DeterministicRng::new(7);
        for _ in 0..300 {
            let mut desc = vec![0u8; 32];
            for byte in desc.iter_mut() {
                *byte = rng.next_u64() as u8;
            }
            kps_j.push(kp(
                rng.next_f32() * W as f32,
                rng.next_f32() * H as f32,
                desc,
            ));
        }

        let cfg = RecoveryConfig::default();
        let pool = mutual_topk_pool(&kps_i, &kps_j, cfg.pool_top_k, 4096);
        assert!(!pool.is_empty());
        let rec = search_relative_rotation(&kps_i, &kps_j, (W, H), (W, H), &pool, F, F, &cfg, 42)
            .expect("synthetic rotation must be recovered");
        // All consensus entries must be true partners (the impostor
        // descriptors are random and cannot form a rotation consensus).
        let r = Matrix3::new(
            rec.rotation[0][0],
            rec.rotation[0][1],
            rec.rotation[0][2],
            rec.rotation[1][0],
            rec.rotation[1][1],
            rec.rotation[1][2],
            rec.rotation[2][0],
            rec.rotation[2][1],
            rec.rotation[2][2],
        );
        for &k in &rec.consensus {
            let m = pool[k];
            let u = pinhole_bearing(
                (W, H),
                F,
                kps_i[m.idx_i as usize].keypoint.x as f64,
                kps_i[m.idx_i as usize].keypoint.y as f64,
            );
            let w = r * u;
            let (px, py) = pinhole_pixel((W, H), F, w);
            let dx = px - kps_j[m.idx_j as usize].keypoint.x as f64;
            let dy = py - kps_j[m.idx_j as usize].keypoint.y as f64;
            assert!(
                dx * dx + dy * dy < cfg.rotation_inlier_px * cfg.rotation_inlier_px,
                "consensus member must be rotation-consistent"
            );
        }
    }

    fn kp(x: f32, y: f32, desc: Vec<u8>) -> KeypointDescriptor {
        KeypointDescriptor {
            keypoint: crate::alignment::features::Keypoint {
                id: 0,
                x,
                y,
                scale: 1.0,
                orientation: Some(0.0),
                pyramid_level: 0,
                response: 1.0,
            },
            descriptor: Descriptor::Binary(desc),
        }
    }
    /// Envelope regression: the shuffled 2x3 multi-row grid (the `shuffle-2x3`
    /// case of `bridge_envelope`) must bridge with ground-truth-true matches
    /// and land on the known arrangement. The full pipeline runs so
    /// per-component focals, the bridge marker and the BA solve are all
    /// exercised; the accepted bridge's inlier matches are re-predicted through
    /// the GENERATOR rotation (independent of the solver's own claims) and must
    /// sit within a few pixels of their true partners.
    #[test]
    fn pipeline_shuffled_grid_bridges_with_true_matches() {
        use crate::alignment::{AlignmentPipeline, AlignmentPipelineConfig, FeatureDetector};
        let grid: [(f64, f64); 6] = [
            (-15.0, -12.0),
            (0.0, -12.0),
            (15.0, -12.0),
            (-15.0, 12.0),
            (0.0, 12.0),
            (15.0, 12.0),
        ];
        let perm = [4usize, 1, 5, 0, 3, 2];
        let images: Vec<DynamicImage> = perm
            .iter()
            .map(|&k| render_pair_fixture_salted(grid[k].0, grid[k].1, 0x1234))
            .collect();
        let mut config = AlignmentPipelineConfig::default();
        config.feature_config.detector = FeatureDetector::OrbRust;
        config.generate_debug_artifacts = false;
        let result = AlignmentPipeline::new(config)
            .align_images(&images, None)
            .expect("pipeline runs");
        assert!(
            result.success && result.graph.stats.is_connected,
            "shuffled grid must align connected (reproj {:.3})",
            result.report.summary.mean_reprojection_error_px
        );
        let bridges: Vec<_> = result
            .match_results
            .iter()
            .filter(|r| r.is_valid() && r.recovered_by_bridge)
            .collect();
        assert!(
            !bridges.is_empty(),
            "shuffled grid must exercise the bridge path (stage 1 must not connect it)"
        );
        for r in &bridges {
            let (i, j) = (r.pair.i as usize, r.pair.j as usize);
            let ti = perm[i];
            let tj = perm[j];
            let gt = rot_yx(grid[tj].0, grid[tj].1).transpose() * rot_yx(grid[ti].0, grid[ti].1);
            let mut dists: Vec<f64> = r
                .inlier_matches
                .iter()
                .filter_map(|m| {
                    let a = &result.detections[i].keypoints[m.idx_i as usize].keypoint;
                    let b = &result.detections[j].keypoints[m.idx_j as usize].keypoint;
                    let u = pinhole_bearing((W, H), F, a.x as f64, a.y as f64);
                    let w = gt * u;
                    if w.z <= 1e-9 {
                        return None;
                    }
                    let (px, py) = pinhole_pixel((W, H), F, w);
                    Some((((px - b.x as f64).powi(2)) + ((py - b.y as f64).powi(2))).sqrt())
                })
                .collect();
            dists.sort_by(|x, y| x.total_cmp(y));
            let median = dists.get(dists.len() / 2).copied().unwrap_or(f64::INFINITY);
            assert!(
                median < 5.0,
                "bridge {}-{} matches must follow ground truth (median {median:.1}px)",
                r.pair.i,
                r.pair.j
            );
        }
        // Known arrangement, gauge-invariant relative to project image 0
        // (the BA root): per-image relative yaw/pitch vs the permuted truth.
        let truth0 = grid[perm[0]];
        for (k, cam) in result.cameras.iter().enumerate() {
            let (y0, p0) = (
                result.cameras[0].rotation[0][2]
                    .atan2(result.cameras[0].rotation[0][0])
                    .to_degrees(),
                result.cameras[0].rotation[2][1]
                    .clamp(-1.0, 1.0)
                    .asin()
                    .to_degrees(),
            );
            let (y, p) = (
                cam.rotation[0][2].atan2(cam.rotation[0][0]).to_degrees(),
                cam.rotation[2][1].clamp(-1.0, 1.0).asin().to_degrees(),
            );
            let truth = grid[perm[k]];
            assert!(
                (y - y0 - (truth.0 - truth0.0)).abs() < 2.0,
                "cam {k} relative yaw {:.2} off ground truth",
                y - y0
            );
            assert!(
                (p - p0 - (truth.1 - truth0.1)).abs() < 2.0,
                "cam {k} relative pitch {:.2} off ground truth",
                p - p0
            );
        }
    }

    /// A wall of random grey rectangles seen by a camera turned by `yaw`, with
    /// sun glitter on the lower part of the frame: specks far stronger than
    /// the scene, different in every frame.
    fn render_glitter_fixture(yaw: f64, scene: u64, frame: u64) -> DynamicImage {
        const WALL: (u32, u32) = (1100, 700);
        let mut rng = DeterministicRng::new(scene);
        let mut below = |n: u32| (rng.next_f32() * n as f32) as u32;
        let mut wall = image::GrayImage::from_pixel(WALL.0, WALL.1, image::Luma([125]));
        for _ in 0..900 {
            let (x, y) = (below(WALL.0), below(WALL.1));
            let (w, h, v) = (8 + below(40), 8 + below(40), 80 + below(90) as u8);
            for py in y..(y + h).min(WALL.1) {
                for px in x..(x + w).min(WALL.0) {
                    wall.put_pixel(px, py, image::Luma([v]));
                }
            }
        }
        let r = rot_yx(yaw, 0.0);
        let mut img = image::RgbImage::from_fn(W, H, |px, py| {
            let world = r * Vector3::new(
                (px as f64 + 0.5 - W as f64 / 2.0) / F,
                (py as f64 + 0.5 - H as f64 / 2.0) / F,
                1.0,
            );
            let x = world.x / world.z * F + WALL.0 as f64 / 2.0;
            let y = world.y / world.z * F + WALL.1 as f64 / 2.0;
            image::Rgb([wall.get_pixel(x as u32, y as u32).0[0]; 3])
        });
        let mut rng = DeterministicRng::new(0x611773 + frame);
        for _ in 0..1500 {
            let x = (rng.next_f32() * (W - 2) as f32) as u32;
            let y = GLITTER_TOP + (rng.next_f32() * (H - GLITTER_TOP - 2) as f32) as u32;
            let v = if rng.next_f32() < 0.5 { 0 } else { 255 };
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                img.put_pixel(x + dx, y + dy, image::Rgb([v; 3]));
            }
        }
        DynamicImage::ImageRgb8(img)
    }
    const GLITTER_TOP: u32 = 270;

    /// A small budget the specks alone can fill: debug-build matching is slow.
    fn glitter_features() -> FeatureConfig {
        FeatureConfig {
            detector: FeatureDetector::OrbRust,
            target_keypoints: 400,
            pyramid_levels: 1,
            ..Default::default()
        }
    }

    fn glitter_pipeline() -> crate::alignment::AlignmentPipeline {
        crate::alignment::AlignmentPipeline::new(crate::alignment::AlignmentPipelineConfig {
            feature_config: glitter_features(),
            generate_debug_artifacts: false,
            ..Default::default()
        })
    }

    /// Waves-CoastSun-01 in miniature: the strongest corners of every frame are
    /// glitter, so the first pass verifies nothing, and only the retry with
    /// keypoints spread over the frame finds the static scene.
    #[test]
    fn pipeline_aligns_a_scene_whose_strongest_corners_are_glitter() {
        let yaws = [-10.0, 0.0, 10.0];
        let images: Vec<DynamicImage> = yaws
            .iter()
            .enumerate()
            .map(|(i, &yaw)| render_glitter_fixture(yaw, 0x1234, i as u64))
            .collect();

        let first_pass = FeatureExtractor::new(glitter_features())
            .detect_batch(&images)
            .unwrap();
        for d in &first_pass {
            let glitter = d
                .keypoints
                .iter()
                .filter(|k| k.keypoint.y >= GLITTER_TOP as f32 - 4.0)
                .count();
            assert!(
                glitter * 20 >= d.count() * 19,
                "frame {}: only {glitter} of {} first-pass keypoints are glitter",
                d.image_idx,
                d.count()
            );
        }
        let matcher = RobustMatcher::new(RansacConfig::default());
        for (i, j) in [(0u32, 1u32), (1, 2), (0, 2)] {
            let r = matcher
                .match_pair(
                    &first_pass[i as usize],
                    &first_pass[j as usize],
                    ImagePair::new(i, j),
                )
                .unwrap();
            assert!(!r.is_valid(), "first pass must not verify pair {i}-{j}");
        }

        let result = glitter_pipeline().align_images(&images, None).unwrap();
        assert!(
            result.success && result.graph.stats.is_connected,
            "the spread-keypoint retry must connect the set: {:?}",
            result
                .match_results
                .iter()
                .map(|r| (r.pair, r.num_raw_matches, r.num_inliers))
                .collect::<Vec<_>>()
        );
        let yaw_of = |k: usize| {
            let r = &result.cameras[k].rotation;
            r[0][2].atan2(r[0][0]).to_degrees()
        };
        for k in 1..yaws.len() {
            let (got, want) = (yaw_of(k) - yaw_of(0), yaws[k] - yaws[0]);
            assert!(
                (got - want).abs() < 1.0,
                "frame {k}: yaw {got:.2}, expected {want:.2}"
            );
        }
    }

    /// The retry goes through the standard gates: unrelated scenes still fail.
    #[test]
    fn glitter_retry_does_not_connect_unrelated_scenes() {
        let images = [
            render_glitter_fixture(0.0, 0x1234, 0),
            render_glitter_fixture(0.0, 0x9876, 1),
        ];
        let result = glitter_pipeline().align_images(&images, None).unwrap();
        assert!(!result.success && !result.graph.stats.is_connected);
    }
}
