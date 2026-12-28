//! Robust CP generation with RANSAC/outlier rejection.
//!
//! Provides robust matching between image pairs with geometric
//! verification using RANSAC to reject outliers.

use super::watch::Watch;
use crate::alignment::features::{
    Descriptor, DetectionResult, DeterministicRng, KeypointDescriptor,
};
use crate::alignment::pairs::ImagePair;
use serde::{Deserialize, Serialize};

/// RANSAC configuration for geometric verification.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RansacConfig {
    /// Maximum iterations.
    pub max_iterations: u32,
    /// Inlier threshold in pixels.
    pub inlier_threshold_px: f32,
    /// Minimum inlier ratio to accept a match.
    pub min_inlier_ratio: f32,
    /// Minimum number of inliers required.
    pub min_inliers: u32,
    /// Confidence level (0.0-1.0).
    pub confidence: f32,
    /// Model type for geometric verification.
    pub model_type: GeometricModel,
}

impl Default for RansacConfig {
    fn default() -> Self {
        Self {
            max_iterations: 1000,
            inlier_threshold_px: 3.0,
            min_inlier_ratio: 0.3,
            min_inliers: 10,
            confidence: 0.99,
            model_type: GeometricModel::Homography,
        }
    }
}

impl RansacConfig {
    /// Fast preset for quick matching.
    pub fn fast() -> Self {
        Self {
            max_iterations: 200,
            inlier_threshold_px: 5.0,
            min_inlier_ratio: 0.2,
            min_inliers: 6,
            confidence: 0.95,
            model_type: GeometricModel::Similarity,
        }
    }

    /// Accurate preset for high-quality matching.
    pub fn accurate() -> Self {
        Self {
            max_iterations: 2000,
            inlier_threshold_px: 2.0,
            min_inlier_ratio: 0.4,
            min_inliers: 15,
            confidence: 0.999,
            model_type: GeometricModel::Fundamental,
        }
    }
}

/// Geometric model for verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeometricModel {
    /// Similarity transform (translation, rotation, uniform scale).
    Similarity,
    /// Affine transform.
    Affine,
    /// Homography (perspective).
    Homography,
    /// Fundamental matrix (epipolar geometry).
    Fundamental,
}

/// A matched keypoint pair.
#[derive(Debug, Clone, Copy)]
pub struct KeypointMatch {
    /// Index of keypoint in first image.
    pub idx_i: u32,
    /// Index of keypoint in second image.
    pub idx_j: u32,
    /// Distance between descriptors.
    pub distance: f32,
    /// Is this match an inlier after geometric verification.
    pub is_inlier: bool,
    /// Reprojection error in pixels (if computed).
    pub reprojection_error_px: f32,
}

/// Match result for a single pair of images.
#[derive(Debug, Clone)]
pub struct MatchResult {
    /// Image pair.
    pub pair: ImagePair,
    /// Number of raw matches before geometric verification.
    pub num_raw_matches: u32,
    /// Number of inliers after geometric verification.
    pub num_inliers: u32,
    /// Inlier ratio.
    pub inlier_ratio: f32,
    /// Matched keypoints (inliers only).
    pub inlier_matches: Vec<KeypointMatch>,
    /// All matches (including outliers).
    pub all_matches: Vec<KeypointMatch>,
    /// Estimated transform (if computed).
    pub transform: Option<GeometricTransform>,
    /// Residual statistics.
    pub residuals: ResidualStats,
    /// Match time in milliseconds.
    pub match_ms: f64,
    /// Rejection reason if matching failed.
    pub rejection_reason: Option<String>,
    /// True when this result was produced by the geometry-guided bridge
    /// recovery (`alignment::recovery`) rather than stage-1 matching. Only
    /// the pipeline's `try_bridge_recovery` sets it; telemetry consumers use
    /// it to attribute accepted edges to the recovery path.
    pub recovered_by_bridge: bool,
}

/// Residual statistics for a match.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct ResidualStats {
    pub mean_px: f32,
    pub median_px: f32,
    pub std_px: f32,
    pub max_px: f32,
    pub min_px: f32,
}

/// Geometric transform model.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum GeometricTransform {
    /// 2D translation [dx, dy].
    Translation([f32; 2]),
    /// Similarity: [tx, ty, scale, rotation].
    Similarity([f32; 4]),
    /// Affine 2x3 matrix.
    Affine([f32; 6]),
    /// Homography 3x3 matrix (row-major).
    Homography([f32; 9]),
    /// Fundamental matrix 3x3 (row-major).
    Fundamental([f32; 9]),
}

impl MatchResult {
    /// Check if this match is valid (sufficient inliers).
    pub fn is_valid(&self) -> bool {
        self.rejection_reason.is_none()
    }

    /// Get control points for bundle adjustment.
    pub fn to_control_points(
        &self,
        img_i: &DetectionResult,
        img_j: &DetectionResult,
    ) -> Vec<ControlPointMatch> {
        self.inlier_matches
            .iter()
            .map(|m| {
                let kp_i = &img_i.keypoints[m.idx_i as usize];
                let kp_j = &img_j.keypoints[m.idx_j as usize];

                ControlPointMatch {
                    image_i: img_i.image_idx,
                    image_j: img_j.image_idx,
                    x_i: kp_i.keypoint.x,
                    y_i: kp_i.keypoint.y,
                    x_j: kp_j.keypoint.x,
                    y_j: kp_j.keypoint.y,
                    residual_px: m.reprojection_error_px,
                }
            })
            .collect()
    }
}

/// A control point match between two images.
#[derive(Debug, Clone, Copy)]
pub struct ControlPointMatch {
    pub image_i: u32,
    pub image_j: u32,
    pub x_i: f32,
    pub y_i: f32,
    pub x_j: f32,
    pub y_j: f32,
    pub residual_px: f32,
}

/// Forward matches that pass the ratio test, and for the cross check the best
/// `i` (lowest index on ties) and its distance for every `j`.
#[derive(Debug, PartialEq)]
struct NearestMatches {
    provisional: Vec<(u32, u32, f32)>,
    reverse: Option<(Vec<Option<u32>>, Vec<f32>)>,
}

/// The descriptors as 32-byte arrays; `None` unless every one is that size.
fn packed_descriptors(kps: &[KeypointDescriptor]) -> Option<Vec<[u8; 32]>> {
    kps.iter()
        .map(|kp| match &kp.descriptor {
            Descriptor::Binary(bytes) => bytes.as_slice().try_into().ok(),
            Descriptor::Float(_) => None,
        })
        .collect()
}

/// Rows of this many distances are checked together for a closer match.
const LANES: usize = 16;

/// [`nearest_generic`] for 256-bit descriptors: each distance is computed
/// once and serves both directions, with the same tie rules.
fn nearest_packed(
    a: &[[u8; 32]],
    b: &[[u8; 32]],
    ratio_thresh: f32,
    cross_check: bool,
) -> NearestMatches {
    let mut provisional = Vec::new();
    let mut distances = vec![0u16; b.len()];
    let mut reverse_best = vec![u16::MAX; if cross_check { b.len() } else { 0 }];
    let mut reverse_index = vec![0u32; reverse_best.len()];
    for (i, x) in a.iter().enumerate() {
        // Byte by byte: this form compiles to vector popcounts.
        for (d, y) in distances.iter_mut().zip(b) {
            *d = (0..32).map(|k| (x[k] ^ y[k]).count_ones() as u16).sum();
        }
        for ((row, best), index) in distances
            .chunks(LANES)
            .zip(reverse_best.chunks_mut(LANES))
            .zip(reverse_index.chunks_mut(LANES))
        {
            // Rare after the first few rows.
            if row
                .iter()
                .zip(&*best)
                .fold(false, |any, (d, b)| any | (d < b))
            {
                for ((&d, best), index) in row.iter().zip(best).zip(index) {
                    if d < *best {
                        *best = d;
                        *index = i as u32;
                    }
                }
            }
        }
        // The ratio test needs a second candidate.
        if b.len() < 2 {
            continue;
        }
        let least = |part: &[u16]| part.iter().fold(u16::MAX, |m, &d| m.min(d));
        let best = least(&distances);
        let first = distances
            .iter()
            .position(|&d| d == best)
            .expect("the minimum is present");
        let second = least(&distances[..first]).min(least(&distances[first + 1..]));
        if f32::from(best) < ratio_thresh * f32::from(second) {
            provisional.push((i as u32, first as u32, f32::from(best)));
        }
    }
    let reverse = cross_check.then(|| {
        if a.is_empty() {
            (vec![None; b.len()], vec![f32::MAX; b.len()])
        } else {
            (
                reverse_index.into_iter().map(Some).collect(),
                reverse_best.into_iter().map(f32::from).collect(),
            )
        }
    });
    NearestMatches {
        provisional,
        reverse,
    }
}

/// Brute-force nearest neighbours for any descriptor type.
fn nearest_generic(
    kps_i: &[KeypointDescriptor],
    kps_j: &[KeypointDescriptor],
    ratio_thresh: f32,
    cross_check: bool,
) -> NearestMatches {
    let mut provisional: Vec<(u32, u32, f32)> = Vec::new(); // (i, j, dist)

    for (idx_i, kp_i) in kps_i.iter().enumerate() {
        let mut best_dist = f32::MAX;
        let mut best_idx = None::<u32>;
        let mut second_dist = f32::MAX;

        for (idx_j, kp_j) in kps_j.iter().enumerate() {
            let dist = match (&kp_i.descriptor, &kp_j.descriptor) {
                (Descriptor::Binary(_), Descriptor::Binary(_)) => {
                    kp_i.descriptor.hamming_distance(&kp_j.descriptor) as f32
                }
                (Descriptor::Float(_), Descriptor::Float(_)) => {
                    kp_i.descriptor.euclidean_distance(&kp_j.descriptor)
                }
                _ => continue,
            };
            if dist < best_dist {
                second_dist = best_dist;
                best_dist = dist;
                best_idx = Some(idx_j as u32);
            } else if dist < second_dist {
                second_dist = dist;
            }
        }

        let Some(best_j) = best_idx else {
            continue;
        };
        // Ratio test requires a valid second-best.
        if second_dist == f32::MAX {
            continue;
        }
        if best_dist < ratio_thresh * second_dist {
            provisional.push((idx_i as u32, best_j, best_dist));
        }
    }

    let reverse = cross_check.then(|| {
        // Compute reverse best match for each keypoint in j.
        let mut best_i_for_j: Vec<Option<u32>> = vec![None; kps_j.len()];
        let mut best_dist_for_j: Vec<f32> = vec![f32::MAX; kps_j.len()];
        for (idx_j, kp_j) in kps_j.iter().enumerate() {
            let mut best_dist = f32::MAX;
            let mut best_i = None::<u32>;
            for (idx_i, kp_i) in kps_i.iter().enumerate() {
                let dist = match (&kp_i.descriptor, &kp_j.descriptor) {
                    (Descriptor::Binary(_), Descriptor::Binary(_)) => {
                        kp_i.descriptor.hamming_distance(&kp_j.descriptor) as f32
                    }
                    (Descriptor::Float(_), Descriptor::Float(_)) => {
                        kp_i.descriptor.euclidean_distance(&kp_j.descriptor)
                    }
                    _ => continue,
                };
                if dist < best_dist {
                    best_dist = dist;
                    best_i = Some(idx_i as u32);
                }
            }
            best_i_for_j[idx_j] = best_i;
            best_dist_for_j[idx_j] = best_dist;
        }
        (best_i_for_j, best_dist_for_j)
    });
    NearestMatches {
        provisional,
        reverse,
    }
}

/// Robust feature matcher.
pub struct RobustMatcher {
    config: RansacConfig,
}

impl RobustMatcher {
    /// Create a new robust matcher.
    pub fn new(config: RansacConfig) -> Self {
        Self { config }
    }

    /// Match features between two images.
    pub fn match_pair(
        &self,
        img_i: &DetectionResult,
        img_j: &DetectionResult,
        pair: ImagePair,
    ) -> crate::alignment::Result<MatchResult> {
        let start = std::time::Instant::now();

        let (raw_matches, low_quality) = self.raw_matches(img_i, img_j);
        self.finalize_matches(raw_matches, img_i, img_j, pair, low_quality, start)
    }

    /// Verify two geometric models against the same descriptor matches.
    /// Descriptor matching is independent of the RANSAC configuration, so this
    /// gives each model exactly the matches it would receive from `match_pair`.
    pub fn match_pair_with_alternate(
        &self,
        alternate: &Self,
        img_i: &DetectionResult,
        img_j: &DetectionResult,
        pair: ImagePair,
    ) -> crate::alignment::Result<(MatchResult, MatchResult)> {
        let start = std::time::Instant::now();
        let (raw_matches, low_quality) = self.raw_matches(img_i, img_j);
        let first =
            self.finalize_matches(raw_matches.clone(), img_i, img_j, pair, low_quality, start)?;
        let second =
            alternate.finalize_matches(raw_matches, img_i, img_j, pair, low_quality, start)?;
        Ok((first, second))
    }

    fn raw_matches(
        &self,
        img_i: &DetectionResult,
        img_j: &DetectionResult,
    ) -> (Vec<KeypointMatch>, bool) {
        let low_quality = img_i.quality.is_low_quality_for_matching()
            || img_j.quality.is_low_quality_for_matching();
        // Binary (ORB/BRIEF) hamming distances are discrete integers, which
        // makes the Lowe ratio test coarse; a mutual-best (cross) check
        // removes most one-way mismatches in that case.
        let binary_descriptors = matches!(
            (
                img_i.keypoints.first().map(|k| &k.descriptor),
                img_j.keypoints.first().map(|k| &k.descriptor)
            ),
            (Some(Descriptor::Binary(_)), Some(Descriptor::Binary(_)))
        );
        let (ratio_thresh, cross_check, max_matches) = if low_quality {
            (0.60, true, 300usize)
        } else if binary_descriptors {
            (0.75, true, 500usize)
        } else {
            (0.75, false, 500usize)
        };

        let raw_matches = self.match_descriptors_with_opts(
            &img_i.keypoints,
            &img_j.keypoints,
            ratio_thresh,
            cross_check,
            max_matches,
        );

        (raw_matches, low_quality)
    }

    /// Geometric verification + acceptance gating of pre-computed raw
    /// matches. Shared by [`Self::match_pair`] and the geometry-guided
    /// bridge recovery (`alignment::recovery`), so recovered pairs pass
    /// through exactly the same RANSAC verification and inlier gates as
    /// stage-1 matches.
    pub(crate) fn finalize_matches(
        &self,
        raw_matches: Vec<KeypointMatch>,
        img_i: &DetectionResult,
        img_j: &DetectionResult,
        pair: ImagePair,
        low_quality: bool,
        start: std::time::Instant,
    ) -> crate::alignment::Result<MatchResult> {
        if raw_matches.len() < self.config.min_inliers as usize {
            return Ok(MatchResult {
                pair,
                num_raw_matches: raw_matches.len() as u32,
                num_inliers: 0,
                inlier_ratio: 0.0,
                inlier_matches: Vec::new(),
                all_matches: raw_matches,
                transform: None,
                residuals: ResidualStats::default(),
                match_ms: start.elapsed().as_secs_f64() * 1000.0,
                rejection_reason: Some(if low_quality {
                    "Too few raw matches (blur/low-texture guard)".to_string()
                } else {
                    "Too few raw matches".to_string()
                }),
                recovered_by_bridge: false,
            });
        }

        // 2. Geometric verification with RANSAC
        let (inliers, transform, errors_px) =
            self.ransac_verification(&raw_matches, &img_i.keypoints, &img_j.keypoints);

        let num_inliers = inliers.iter().filter(|&&is_inlier| is_inlier).count() as u32;
        let inlier_ratio = if raw_matches.is_empty() {
            0.0
        } else {
            num_inliers as f32 / raw_matches.len() as f32
        };

        let mut all_matches = raw_matches.clone();
        for (idx, m) in all_matches.iter_mut().enumerate() {
            m.is_inlier = inliers.get(idx).copied().unwrap_or(false);
            m.reprojection_error_px = errors_px.get(idx).copied().unwrap_or(0.0);
        }

        let inlier_matches: Vec<_> = all_matches
            .iter()
            .filter(|m| m.is_inlier)
            .copied()
            .collect();

        // Compute residuals
        let residuals = if !inlier_matches.is_empty() {
            self.compute_residuals(&inlier_matches)
        } else {
            ResidualStats::default()
        };

        // Check validity
        let rejection_reason = if num_inliers < self.config.min_inliers {
            Some(format!(
                "Insufficient inliers: {} < {}",
                num_inliers, self.config.min_inliers
            ))
        } else if inlier_ratio < self.config.min_inlier_ratio {
            Some(format!(
                "Low inlier ratio: {:.2} < {:.2}",
                inlier_ratio, self.config.min_inlier_ratio
            ))
        } else {
            None
        };

        let match_ms = start.elapsed().as_secs_f64() * 1000.0;

        Ok(MatchResult {
            pair,
            num_raw_matches: all_matches.len() as u32,
            num_inliers,
            inlier_ratio,
            inlier_matches,
            all_matches,
            transform,
            residuals,
            match_ms,
            rejection_reason,
            recovered_by_bridge: false,
        })
    }

    /// Match all pairs in a batch.
    pub fn match_batch(
        &self,
        detections: &[DetectionResult],
        pairs: &[ImagePair],
    ) -> crate::alignment::Result<Vec<MatchResult>> {
        self.match_batch_watched(detections, pairs, &Watch::default())
    }

    pub(crate) fn match_batch_watched(
        &self,
        detections: &[DetectionResult],
        pairs: &[ImagePair],
        watch: &Watch,
    ) -> crate::alignment::Result<Vec<MatchResult>> {
        let counter = watch.start("match", pairs.len());
        // Pairs are independent (each RANSAC seeds its own RNG): match them
        // in parallel and collect in pair order.
        use rayon::prelude::*;
        pairs
            .par_iter()
            .map(|pair| {
                let img_i = &detections[pair.i as usize];
                let img_j = &detections[pair.j as usize];
                watch.check()?;
                let matched = self.match_pair(img_i, img_j, *pair)?;
                counter.one_done();
                Ok(matched)
            })
            .collect()
    }

    /// Match descriptors using nearest neighbor search.
    fn match_descriptors_with_opts(
        &self,
        kps_i: &[KeypointDescriptor],
        kps_j: &[KeypointDescriptor],
        ratio_thresh: f32,
        cross_check: bool,
        max_matches: usize,
    ) -> Vec<KeypointMatch> {
        let ratio_thresh = ratio_thresh.clamp(0.0, 1.0);
        let NearestMatches {
            mut provisional,
            reverse,
        } = match (packed_descriptors(kps_i), packed_descriptors(kps_j)) {
            (Some(a), Some(b)) => nearest_packed(&a, &b, ratio_thresh, cross_check),
            _ => nearest_generic(kps_i, kps_j, ratio_thresh, cross_check),
        };

        if let Some((best_i_for_j, best_dist_for_j)) = reverse {
            provisional.retain(|(i, j, dist)| {
                let jj = *j as usize;
                if jj >= best_i_for_j.len() {
                    return false;
                }
                best_i_for_j[jj] == Some(*i) && best_dist_for_j[jj] <= *dist + 1e-6
            });
        }

        let mut matches: Vec<KeypointMatch> = provisional
            .into_iter()
            .map(|(i, j, dist)| KeypointMatch {
                idx_i: i,
                idx_j: j,
                distance: dist,
                is_inlier: false,
                reprojection_error_px: 0.0,
            })
            .collect();

        // Sort by distance for determinism
        matches.sort_by(|a, b| {
            a.distance
                .partial_cmp(&b.distance)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.idx_i.cmp(&b.idx_i))
        });

        if matches.len() > max_matches {
            matches.truncate(max_matches);
        }

        matches
    }

    /// RANSAC geometric verification.
    fn ransac_verification(
        &self,
        matches: &[KeypointMatch],
        kps_i: &[KeypointDescriptor],
        kps_j: &[KeypointDescriptor],
    ) -> (Vec<bool>, Option<GeometricTransform>, Vec<f32>) {
        if matches.len() < 2 {
            return (vec![false; matches.len()], None, vec![0.0; matches.len()]);
        }

        let points_i: Vec<(f32, f32)> = matches
            .iter()
            .map(|m| {
                let kp = &kps_i[m.idx_i as usize];
                (kp.keypoint.x, kp.keypoint.y)
            })
            .collect();

        let points_j: Vec<(f32, f32)> = matches
            .iter()
            .map(|m| {
                let kp = &kps_j[m.idx_j as usize];
                (kp.keypoint.x, kp.keypoint.y)
            })
            .collect();

        match self.config.model_type {
            GeometricModel::Similarity => {
                self.ransac_similarity(&points_i, &points_j, matches.len())
            }
            GeometricModel::Affine => self.ransac_affine(&points_i, &points_j, matches.len()),
            GeometricModel::Homography => {
                self.ransac_homography(&points_i, &points_j, matches.len())
            }
            GeometricModel::Fundamental => {
                self.ransac_fundamental(&points_i, &points_j, matches.len())
            }
        }
    }

    /// RANSAC for similarity transform.
    fn ransac_similarity(
        &self,
        points_i: &[(f32, f32)],
        points_j: &[(f32, f32)],
        num_points: usize,
    ) -> (Vec<bool>, Option<GeometricTransform>, Vec<f32>) {
        let mut best_inliers = Vec::new();
        let mut best_model: Option<GeometricTransform> = None;
        let mut rng = DeterministicRng::new(42);
        let mut iterations_done = 0usize;

        for _ in 0..self.config.max_iterations {
            iterations_done += 1;
            // Sample 2 points
            let idx1 = rng.next_usize(num_points);
            let idx2 = loop {
                let i = rng.next_usize(num_points);
                if i != idx1 {
                    break i;
                }
            };

            // Estimate similarity from 2 points
            let (x1_i, y1_i) = points_i[idx1];
            let (x2_i, y2_i) = points_i[idx2];
            let (x1_j, y1_j) = points_j[idx1];
            let (x2_j, y2_j) = points_j[idx2];

            let dx_i = x2_i - x1_i;
            let dy_i = y2_i - y1_i;
            let dx_j = x2_j - x1_j;
            let dy_j = y2_j - y1_j;

            let len_i = (dx_i * dx_i + dy_i * dy_i).sqrt();
            let len_j = (dx_j * dx_j + dy_j * dy_j).sqrt();

            if len_i < 1e-6 || len_j < 1e-6 {
                continue;
            }

            let scale = len_j / len_i;
            let angle_i = dy_i.atan2(dx_i);
            let angle_j = dy_j.atan2(dx_j);
            let rotation = angle_j - angle_i;

            let tx = x1_j - scale * (x1_i * rotation.cos() - y1_i * rotation.sin());
            let ty = y1_j - scale * (x1_i * rotation.sin() + y1_i * rotation.cos());

            // Count inliers
            let mut inliers = Vec::new();
            for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
                let xp = tx + scale * (xi * rotation.cos() - yi * rotation.sin());
                let yp = ty + scale * (xi * rotation.sin() + yi * rotation.cos());
                let err = ((xp - xj).powi(2) + (yp - yj).powi(2)).sqrt();

                // `<=` for consistency with the affine/homography/fundamental
                // inlier helpers (and the refined-mask recompute, which every
                // model routes through): a residual exactly at the threshold
                // is an inlier for every model type.
                if err <= self.config.inlier_threshold_px {
                    inliers.push(idx);
                }
            }

            if inliers.len() > best_inliers.len() {
                best_inliers = inliers.clone();
                best_model = Some(GeometricTransform::Similarity([tx, ty, scale, rotation]));
            }

            if iterations_done
                >= ransac_early_exit_iterations(
                    best_inliers.len(),
                    num_points,
                    2,
                    self.config.confidence as f64,
                )
            {
                break;
            }
        }

        let mut is_inlier = vec![false; num_points];
        for &idx in &best_inliers {
            is_inlier[idx] = true;
        }

        // Compute per-match reprojection errors for diagnostics.
        let mut errors_px = vec![0.0f32; num_points];
        if let Some(GeometricTransform::Similarity(params)) = best_model.as_ref() {
            let [tx, ty, scale, rotation] = *params;
            let (sr, cr) = rotation.sin_cos();
            for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
                let xp = tx + scale * (xi * cr - yi * sr);
                let yp = ty + scale * (xi * sr + yi * cr);
                let err = ((xp - xj).powi(2) + (yp - yj).powi(2)).sqrt();
                errors_px[idx] = err;
            }
        }

        (is_inlier, best_model, errors_px)
    }

    /// RANSAC for affine transform.
    fn ransac_affine(
        &self,
        points_i: &[(f32, f32)],
        points_j: &[(f32, f32)],
        num_points: usize,
    ) -> (Vec<bool>, Option<GeometricTransform>, Vec<f32>) {
        if num_points < 3 {
            return (vec![false; num_points], None, vec![0.0; num_points]);
        }

        let mut best_inliers: Vec<usize> = Vec::new();
        let mut best_model: Option<[f64; 6]> = None;
        let mut best_mean_err: f64 = f64::INFINITY;

        let mut rng = DeterministicRng::new(42);
        let max_iters = self.config.max_iterations.max(1);
        let sample_size = 3usize;
        let mut iterations_done = 0usize;
        for _ in 0..max_iters {
            iterations_done += 1;
            let idxs = match sample_unique_indices(&mut rng, num_points, 3) {
                Some(v) => v,
                None => continue,
            };
            let mut s_i = Vec::with_capacity(3);
            let mut s_j = Vec::with_capacity(3);
            for &k in &idxs {
                s_i.push((points_i[k].0 as f64, points_i[k].1 as f64));
                s_j.push((points_j[k].0 as f64, points_j[k].1 as f64));
            }

            let Some(model) =
                estimate_affine_ls(&s_i, &s_j).filter(|m| affine_keeps_orientation(m))
            else {
                continue;
            };

            let (inliers, mean_err) = affine_inliers(
                points_i,
                points_j,
                &model,
                self.config.inlier_threshold_px as f64,
            );
            if best_model.is_none()
                || inliers.len() > best_inliers.len()
                || (inliers.len() == best_inliers.len() && mean_err < best_mean_err)
            {
                best_inliers = inliers;
                best_model = Some(model);
                best_mean_err = mean_err;
            }
            if iterations_done
                >= ransac_early_exit_iterations(
                    best_inliers.len(),
                    num_points,
                    sample_size,
                    self.config.confidence as f64,
                )
            {
                break;
            }
        }

        let mut is_inlier = vec![false; num_points];
        for &idx in &best_inliers {
            if idx < is_inlier.len() {
                is_inlier[idx] = true;
            }
        }

        let mut errors_px = vec![0.0f32; num_points];
        let refined = if best_inliers.len() >= 3 {
            let mut in_i = Vec::with_capacity(best_inliers.len());
            let mut in_j = Vec::with_capacity(best_inliers.len());
            for &k in &best_inliers {
                in_i.push((points_i[k].0 as f64, points_i[k].1 as f64));
                in_j.push((points_j[k].0 as f64, points_j[k].1 as f64));
            }
            estimate_affine_ls(&in_i, &in_j).or(best_model)
        } else {
            best_model
        };

        if let Some(model) = refined {
            // The mask built above describes the sampled best model, but the
            // returned transform and the residuals below describe `refined`.
            // Recompute the mask from the refined model with the same
            // threshold so num_inliers / inlier_ratio / inlier_matches and
            // the residuals all describe one geometry — and so every match
            // reported as an inlier actually fits the returned model
            // (independent review 2026-11-08 §2.2).
            let (refined_inliers, _) = affine_inliers(
                points_i,
                points_j,
                &model,
                self.config.inlier_threshold_px as f64,
            );
            is_inlier.iter_mut().for_each(|v| *v = false);
            for &idx in &refined_inliers {
                is_inlier[idx] = true;
            }
            for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
                let (xp, yp) = apply_affine(&model, xi as f64, yi as f64);
                let err = ((xp - xj as f64).powi(2) + (yp - yj as f64).powi(2)).sqrt();
                errors_px[idx] = err as f32;
            }
            let m32 = [
                model[0] as f32,
                model[1] as f32,
                model[2] as f32,
                model[3] as f32,
                model[4] as f32,
                model[5] as f32,
            ];
            (is_inlier, Some(GeometricTransform::Affine(m32)), errors_px)
        } else {
            (is_inlier, None, errors_px)
        }
    }

    /// RANSAC for homography.
    fn ransac_homography(
        &self,
        points_i: &[(f32, f32)],
        points_j: &[(f32, f32)],
        num_points: usize,
    ) -> (Vec<bool>, Option<GeometricTransform>, Vec<f32>) {
        if num_points < 4 {
            return (vec![false; num_points], None, vec![0.0; num_points]);
        }

        let mut best_inliers: Vec<usize> = Vec::new();
        let mut best_model: Option<[f64; 9]> = None;
        let mut best_mean_err: f64 = f64::INFINITY;

        let mut rng = DeterministicRng::new(42);
        let max_iters = self.config.max_iterations.max(1);
        let sample_size = 4usize;
        let mut iterations_done = 0usize;
        for _ in 0..max_iters {
            iterations_done += 1;
            let idxs = match sample_unique_indices(&mut rng, num_points, 4) {
                Some(v) => v,
                None => continue,
            };
            let mut s_i = Vec::with_capacity(4);
            let mut s_j = Vec::with_capacity(4);
            for &k in &idxs {
                s_i.push((points_i[k].0 as f64, points_i[k].1 as f64));
                s_j.push((points_j[k].0 as f64, points_j[k].1 as f64));
            }
            // Reject unusable minimal samples before fitting: the
            // 4-point DLT silently produces a garbage homography when any
            // three sample points are (nearly) collinear on either side.
            // Skipping happens AFTER the sample draw, so the RNG stream and
            // the iteration accounting behave exactly like a sample whose
            // `estimate_homography_dlt` returned None.
            if homography_sample_is_unusable(&s_i, &s_j) {
                continue;
            }
            let Some(model) = estimate_homography_dlt(&s_i, &s_j) else {
                continue;
            };
            let (inliers, mean_err) = homography_inliers(
                points_i,
                points_j,
                &model,
                self.config.inlier_threshold_px as f64,
            );
            if best_model.is_none()
                || inliers.len() > best_inliers.len()
                || (inliers.len() == best_inliers.len() && mean_err < best_mean_err)
            {
                best_inliers = inliers;
                best_model = Some(model);
                best_mean_err = mean_err;
            }
            if iterations_done
                >= ransac_early_exit_iterations(
                    best_inliers.len(),
                    num_points,
                    sample_size,
                    self.config.confidence as f64,
                )
            {
                break;
            }
        }

        let mut is_inlier = vec![false; num_points];
        for &idx in &best_inliers {
            if idx < is_inlier.len() {
                is_inlier[idx] = true;
            }
        }

        let mut errors_px = vec![0.0f32; num_points];
        let refined = if best_inliers.len() >= 4 {
            let mut in_i = Vec::with_capacity(best_inliers.len());
            let mut in_j = Vec::with_capacity(best_inliers.len());
            for &k in &best_inliers {
                in_i.push((points_i[k].0 as f64, points_i[k].1 as f64));
                in_j.push((points_j[k].0 as f64, points_j[k].1 as f64));
            }
            estimate_homography_dlt(&in_i, &in_j).or(best_model)
        } else {
            best_model
        };

        if let Some(model) = refined {
            // Recompute the mask from the refined model (same threshold as
            // the residuals below) so the reported inliers describe the
            // returned transform, not the pre-refinement sample
            // (independent review 2026-11-08 §2.2).
            let (refined_inliers, _) = homography_inliers(
                points_i,
                points_j,
                &model,
                self.config.inlier_threshold_px as f64,
            );
            is_inlier.iter_mut().for_each(|v| *v = false);
            for &idx in &refined_inliers {
                is_inlier[idx] = true;
            }
            for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
                let (xp, yp) = apply_homography(&model, xi as f64, yi as f64);
                let err = ((xp - xj as f64).powi(2) + (yp - yj as f64).powi(2)).sqrt();
                errors_px[idx] = err as f32;
            }
            let m32 = [
                model[0] as f32,
                model[1] as f32,
                model[2] as f32,
                model[3] as f32,
                model[4] as f32,
                model[5] as f32,
                model[6] as f32,
                model[7] as f32,
                model[8] as f32,
            ];
            (
                is_inlier,
                Some(GeometricTransform::Homography(m32)),
                errors_px,
            )
        } else {
            (is_inlier, None, errors_px)
        }
    }

    /// RANSAC for fundamental matrix (normalized 8-point algorithm with
    /// rank-2 enforcement and Sampson-distance inliers).
    fn ransac_fundamental(
        &self,
        points_i: &[(f32, f32)],
        points_j: &[(f32, f32)],
        num_points: usize,
    ) -> (Vec<bool>, Option<GeometricTransform>, Vec<f32>) {
        if num_points < 8 {
            return (vec![false; num_points], None, vec![0.0; num_points]);
        }

        let mut best_inliers: Vec<usize> = Vec::new();
        let mut best_model: Option<[f64; 9]> = None;
        let mut best_mean_err: f64 = f64::INFINITY;

        let mut rng = DeterministicRng::new(42);
        let max_iters = self.config.max_iterations.max(1);
        let sample_size = 8usize;
        let mut iterations_done = 0usize;
        for _ in 0..max_iters {
            iterations_done += 1;
            let idxs = match sample_unique_indices(&mut rng, num_points, sample_size) {
                Some(v) => v,
                None => continue,
            };
            let s_i: Vec<(f64, f64)> = idxs
                .iter()
                .map(|&k| (points_i[k].0 as f64, points_i[k].1 as f64))
                .collect();
            let s_j: Vec<(f64, f64)> = idxs
                .iter()
                .map(|&k| (points_j[k].0 as f64, points_j[k].1 as f64))
                .collect();
            let Some(model) = estimate_fundamental_8pt(&s_i, &s_j) else {
                continue;
            };
            let (inliers, mean_err) = fundamental_inliers(
                points_i,
                points_j,
                &model,
                self.config.inlier_threshold_px as f64,
            );
            if best_model.is_none()
                || inliers.len() > best_inliers.len()
                || (inliers.len() == best_inliers.len() && mean_err < best_mean_err)
            {
                best_inliers = inliers;
                best_model = Some(model);
                best_mean_err = mean_err;
            }
            if iterations_done
                >= ransac_early_exit_iterations(
                    best_inliers.len(),
                    num_points,
                    sample_size,
                    self.config.confidence as f64,
                )
            {
                break;
            }
        }

        let mut is_inlier = vec![false; num_points];
        for &idx in &best_inliers {
            if idx < is_inlier.len() {
                is_inlier[idx] = true;
            }
        }

        let mut errors_px = vec![0.0f32; num_points];
        let refined = if best_inliers.len() >= 8 {
            let in_i: Vec<(f64, f64)> = best_inliers
                .iter()
                .map(|&k| (points_i[k].0 as f64, points_i[k].1 as f64))
                .collect();
            let in_j: Vec<(f64, f64)> = best_inliers
                .iter()
                .map(|&k| (points_j[k].0 as f64, points_j[k].1 as f64))
                .collect();
            estimate_fundamental_8pt(&in_i, &in_j).or(best_model)
        } else {
            best_model
        };

        if let Some(model) = refined {
            // Recompute the mask from the refined model (Sampson threshold,
            // same as the residuals below) so the reported inliers describe
            // the returned transform, not the pre-refinement sample
            // (independent review 2026-11-08 §2.2).
            let (refined_inliers, _) = fundamental_inliers(
                points_i,
                points_j,
                &model,
                self.config.inlier_threshold_px as f64,
            );
            is_inlier.iter_mut().for_each(|v| *v = false);
            for &idx in &refined_inliers {
                is_inlier[idx] = true;
            }
            for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
                let err = sampson_distance(&model, xi as f64, yi as f64, xj as f64, yj as f64);
                errors_px[idx] = err as f32;
            }
            let m32 = [
                model[0] as f32,
                model[1] as f32,
                model[2] as f32,
                model[3] as f32,
                model[4] as f32,
                model[5] as f32,
                model[6] as f32,
                model[7] as f32,
                model[8] as f32,
            ];
            (
                is_inlier,
                Some(GeometricTransform::Fundamental(m32)),
                errors_px,
            )
        } else {
            (is_inlier, None, errors_px)
        }
    }

    /// Compute residual statistics.
    fn compute_residuals(&self, inliers: &[KeypointMatch]) -> ResidualStats {
        // Note: perfect inliers (error == 0) legitimately belong in the stats;
        // do not filter them out or synthetic-data residuals collapse to empty.
        let errors: Vec<f32> = inliers.iter().map(|m| m.reprojection_error_px).collect();

        if errors.is_empty() {
            return ResidualStats::default();
        }

        let sum: f32 = errors.iter().sum();
        let mean = sum / errors.len() as f32;

        let mut sorted = errors.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median = sorted[sorted.len() / 2];

        let variance: f32 =
            errors.iter().map(|e| (e - mean).powi(2)).sum::<f32>() / errors.len() as f32;
        let std = variance.sqrt();

        let max = *sorted.last().unwrap();
        let min = *sorted.first().unwrap();

        ResidualStats {
            mean_px: mean,
            median_px: median,
            std_px: std,
            max_px: max,
            min_px: min,
        }
    }
}

/// Iterations needed so that, at inlier ratio `best_inliers / num_points`,
/// a minimal sample of `sample_size` all-inlier points has been seen with
/// probability >= `confidence` (classic RANSAC adaptive early exit).
///
/// The caller breaks once `iterations_done >=` the returned value. Returns
/// `usize::MAX` while no inliers have been found yet (never exit) and for
/// degenerate inputs.
fn ransac_early_exit_iterations(
    best_inliers: usize,
    num_points: usize,
    sample_size: usize,
    confidence: f64,
) -> usize {
    if num_points == 0 || best_inliers == 0 {
        return usize::MAX;
    }
    if best_inliers >= num_points {
        // Every point is an inlier (w = 1): a single minimal sample satisfies
        // the confidence criterion, so exit after one iteration instead of
        // running the full schedule.
        return 1;
    }
    let w = best_inliers as f64 / num_points as f64;
    let p_good = w.powi(sample_size as i32);
    if p_good >= 1.0 {
        return usize::MAX;
    }
    let denom = (1.0 - p_good).ln();
    if denom >= 0.0 || denom == f64::NEG_INFINITY {
        return usize::MAX;
    }
    let needed = ((1.0 - confidence.clamp(0.0, 1.0)).ln() / denom).ceil();
    if !needed.is_finite() {
        return usize::MAX;
    }
    needed.max(1.0) as usize
}

fn sample_unique_indices(rng: &mut DeterministicRng, n: usize, k: usize) -> Option<Vec<usize>> {
    if k == 0 {
        return Some(Vec::new());
    }
    if n < k {
        return None;
    }
    if n == k {
        // The rejection loop below degenerates to resampling the same k
        // indices (success probability ~k!/k^k per draw: with exactly 8 pool
        // matches and the fundamental model it succeeded only ~0.24% of the
        // time, silently biasing the iteration budget). The only possible
        // unique k-sample is the identity permutation; return it without
        // consuming RNG.
        return Some((0..k).collect());
    }
    let mut out: Vec<usize> = Vec::with_capacity(k);
    let mut tries = 0usize;
    while out.len() < k && tries < 1000 {
        let idx = rng.next_usize(n);
        if !out.contains(&idx) {
            out.push(idx);
        }
        tries += 1;
    }
    if out.len() == k {
        Some(out)
    } else {
        None
    }
}

/// True when no camera turn can produce a minimal 4-point sample's homography:
/// near-degenerate samples, and those that turn a triangle inside out. The
/// signed area of a triangle changes by `det(H) / (w1·w2·w3)`, which is positive
/// for points in front of both cameras, so a flipped triangle means a mirror
/// image (reflections in water, symmetric facades) or a fold across the horizon.
///
/// Near-degenerate means that any three of its points are (nearly) collinear on
/// either side of the match, which makes the DLT system underdetermined and its smallest-eigenvector
/// "solution" arbitrary garbage. The per-triple area is compared against the
/// side's squared point spread (`MIN_AREA_RATIO`), so the check is
/// scale-invariant and never rejects well-spread wide-baseline samples in
/// large-coordinate frames (the same tolerance style as `normalize_points`'s
/// 1e-9 spread floor, tightened to a relative area form).
pub(crate) fn homography_sample_is_unusable(s_i: &[(f64, f64)], s_j: &[(f64, f64)]) -> bool {
    /// Smallest accepted twice-triangle-area / spread^2 ratio for a triple.
    /// 1e-4 means the middle point may sit at most ~spread * 1e-4 off the
    /// line through the other two (e.g. 0.1px on a 1000px baseline) before
    /// the sample counts as collinear.
    const MIN_AREA_RATIO: f64 = 1.0e-4;

    // Whether each triangle runs clockwise; `None` when one is degenerate.
    let orientations = |pts: &[(f64, f64)]| -> Option<Vec<bool>> {
        // Spread: the longest pairwise distance (4 points -> 6 pairs).
        let mut spread_sq = 0.0f64;
        for a in 0..pts.len() {
            for b in (a + 1)..pts.len() {
                let dx = pts[b].0 - pts[a].0;
                let dy = pts[b].1 - pts[a].1;
                spread_sq = spread_sq.max(dx * dx + dy * dy);
            }
        }
        if !spread_sq.is_finite() || spread_sq <= 0.0 {
            // Coincident (or non-finite) points cannot constrain a homography.
            return None;
        }
        let mut clockwise = Vec::with_capacity(4);
        for a in 0..pts.len() {
            for b in (a + 1)..pts.len() {
                for c in (b + 1)..pts.len() {
                    let abx = pts[b].0 - pts[a].0;
                    let aby = pts[b].1 - pts[a].1;
                    let acx = pts[c].0 - pts[a].0;
                    let acy = pts[c].1 - pts[a].1;
                    // Twice the triangle area relative to the squared spread.
                    let area2 = abx * acy - aby * acx;
                    if !area2.is_finite() || area2.abs() < MIN_AREA_RATIO * spread_sq {
                        return None;
                    }
                    clockwise.push(area2 > 0.0);
                }
            }
        }
        Some(clockwise)
    };

    match (orientations(s_i), orientations(s_j)) {
        (Some(i), Some(j)) => i != j,
        _ => true,
    }
}

/// Whether the affine model (`[a, b, c, d, e, f, ..]`, row by row) keeps triangles
/// the way round they are: a negative determinant is a mirror image, which no
/// camera sees.
pub(crate) fn affine_keeps_orientation(m: &[f64]) -> bool {
    m[0] * m[4] > m[1] * m[3]
}

/// Whether the homography with determinant `det` keeps the point in front of the
/// camera: `det(H)·w` is positive there, whatever the scale (and sign) of `H`.
pub(crate) fn homography_keeps_in_front(det: f64, h: &[f64; 9], x: f64, y: f64) -> bool {
    det * (h[6] * x + h[7] * y + h[8]) > 0.0
}

fn apply_affine(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    // [a b c; d e f] * [x y 1]^T
    let a = m[0];
    let b = m[1];
    let c = m[2];
    let d = m[3];
    let e = m[4];
    let f = m[5];
    (a * x + b * y + c, d * x + e * y + f)
}

fn apply_homography(h: &[f64; 9], x: f64, y: f64) -> (f64, f64) {
    let u = h[0] * x + h[1] * y + h[2];
    let v = h[3] * x + h[4] * y + h[5];
    let w = h[6] * x + h[7] * y + h[8];
    if w.abs() < 1e-12 || !w.is_finite() {
        return (f64::INFINITY, f64::INFINITY);
    }
    (u / w, v / w)
}

fn affine_inliers(
    points_i: &[(f32, f32)],
    points_j: &[(f32, f32)],
    model: &[f64; 6],
    thresh_px: f64,
) -> (Vec<usize>, f64) {
    let t = thresh_px.max(0.0);
    let mut inliers = Vec::new();
    let mut sum = 0.0f64;
    let mut n = 0u32;
    for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
        let (xp, yp) = apply_affine(model, xi as f64, yi as f64);
        let err = ((xp - xj as f64).powi(2) + (yp - yj as f64).powi(2)).sqrt();
        if err.is_finite() && err <= t {
            inliers.push(idx);
            sum += err;
            n += 1;
        }
    }
    let mean = if n > 0 {
        sum / (n as f64)
    } else {
        f64::INFINITY
    };
    (inliers, mean)
}

/// Points the homography carries to their match. One it takes behind the camera
/// is none, however well it lands.
fn homography_inliers(
    points_i: &[(f32, f32)],
    points_j: &[(f32, f32)],
    model: &[f64; 9],
    thresh_px: f64,
) -> (Vec<usize>, f64) {
    let t = thresh_px.max(0.0);
    let det = nalgebra::Matrix3::from_row_slice(model).determinant();
    let mut inliers = Vec::new();
    let mut sum = 0.0f64;
    let mut n = 0u32;
    for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
        let (xp, yp) = apply_homography(model, xi as f64, yi as f64);
        let err = ((xp - xj as f64).powi(2) + (yp - yj as f64).powi(2)).sqrt();
        if err.is_finite()
            && err <= t
            && homography_keeps_in_front(det, model, xi as f64, yi as f64)
        {
            inliers.push(idx);
            sum += err;
            n += 1;
        }
    }
    let mean = if n > 0 {
        sum / (n as f64)
    } else {
        f64::INFINITY
    };
    (inliers, mean)
}

fn estimate_affine_ls(src: &[(f64, f64)], dst: &[(f64, f64)]) -> Option<[f64; 6]> {
    if src.len() != dst.len() || src.len() < 3 {
        return None;
    }
    let n = src.len();
    let mut a = nalgebra::DMatrix::<f64>::zeros(2 * n, 6);
    let mut b = nalgebra::DVector::<f64>::zeros(2 * n);
    for (i, (&(x, y), &(u, v))) in src.iter().zip(dst.iter()).enumerate() {
        let r0 = 2 * i;
        let r1 = r0 + 1;
        a[(r0, 0)] = x;
        a[(r0, 1)] = y;
        a[(r0, 2)] = 1.0;
        b[r0] = u;
        a[(r1, 3)] = x;
        a[(r1, 4)] = y;
        a[(r1, 5)] = 1.0;
        b[r1] = v;
    }
    // Solve least squares via normal equations (6x6), deterministic and avoids QR non-square panic.
    let ata = a.transpose() * &a;
    let atb = a.transpose() * b;
    let sol = ata.lu().solve(&atb)?;
    Some([sol[0], sol[1], sol[2], sol[3], sol[4], sol[5]])
}

/// (mean-centered/scaled points, similarity transform applied to them)
type NormalizedPoints = (Vec<(f64, f64)>, nalgebra::Matrix3<f64>);

fn normalize_points(pts: &[(f64, f64)]) -> Option<NormalizedPoints> {
    if pts.is_empty() {
        return None;
    }
    let mut mx = 0.0f64;
    let mut my = 0.0f64;
    for &(x, y) in pts {
        mx += x;
        my += y;
    }
    mx /= pts.len() as f64;
    my /= pts.len() as f64;
    let mut mean_dist = 0.0f64;
    for &(x, y) in pts {
        mean_dist += ((x - mx).powi(2) + (y - my).powi(2)).sqrt();
    }
    mean_dist /= pts.len() as f64;
    if !mean_dist.is_finite() || mean_dist < 1e-9 {
        return None;
    }
    let s = (2.0f64).sqrt() / mean_dist;
    let t = nalgebra::Matrix3::new(s, 0.0, -s * mx, 0.0, s, -s * my, 0.0, 0.0, 1.0);
    let mut out = Vec::with_capacity(pts.len());
    for &(x, y) in pts {
        out.push((s * (x - mx), s * (y - my)));
    }
    Some((out, t))
}

fn estimate_homography_dlt(src: &[(f64, f64)], dst: &[(f64, f64)]) -> Option<[f64; 9]> {
    if src.len() != dst.len() || src.len() < 4 {
        return None;
    }
    let (src_n, t_src) = normalize_points(src)?;
    let (dst_n, t_dst) = normalize_points(dst)?;

    let n = src_n.len();
    let mut a = nalgebra::DMatrix::<f64>::zeros(2 * n, 9);
    for (i, (&(x, y), &(u, v))) in src_n.iter().zip(dst_n.iter()).enumerate() {
        let r0 = 2 * i;
        let r1 = r0 + 1;
        a[(r0, 0)] = -x;
        a[(r0, 1)] = -y;
        a[(r0, 2)] = -1.0;
        a[(r0, 6)] = u * x;
        a[(r0, 7)] = u * y;
        a[(r0, 8)] = u;

        a[(r1, 3)] = -x;
        a[(r1, 4)] = -y;
        a[(r1, 5)] = -1.0;
        a[(r1, 6)] = v * x;
        a[(r1, 7)] = v * y;
        a[(r1, 8)] = v;
    }

    // Solve Ah=0 by finding the smallest-eigenvector of (A^T A).
    // This works even when A has fewer rows than columns (e.g. 4-point DLT => 8x9).
    let ata = a.transpose() * a;
    let eig = nalgebra::linalg::SymmetricEigen::new(ata);
    let mut min_idx = 0usize;
    let mut min_val = f64::INFINITY;
    for (i, &v) in eig.eigenvalues.iter().enumerate() {
        if v.is_finite() && v < min_val {
            min_val = v;
            min_idx = i;
        }
    }
    if !min_val.is_finite() {
        return None;
    }
    let h = eig.eigenvectors.column(min_idx);
    if h.len() != 9 {
        return None;
    }
    let h_n = nalgebra::Matrix3::<f64>::new(h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], h[8]);

    // Denormalize: H = T_dst^{-1} * Hn * T_src
    let t_dst_inv = t_dst.try_inverse()?;
    let mut h_d = t_dst_inv * h_n * t_src;

    // Normalize scale in a stable way.
    let s = h_d[(2, 2)];
    if s.is_finite() && s.abs() > 1e-6 {
        h_d /= s;
    } else {
        let mut max_abs = 0.0f64;
        for v in h_d.iter() {
            max_abs = max_abs.max(v.abs());
        }
        if max_abs.is_finite() && max_abs > 0.0 {
            h_d /= max_abs;
        }
    }

    Some([
        h_d[(0, 0)],
        h_d[(0, 1)],
        h_d[(0, 2)],
        h_d[(1, 0)],
        h_d[(1, 1)],
        h_d[(1, 2)],
        h_d[(2, 0)],
        h_d[(2, 1)],
        h_d[(2, 2)],
    ])
}

/// Estimate the fundamental matrix from correspondences with the normalized
/// 8-point algorithm (Hartley). Needs at least 8 points. The result is
/// enforced to rank 2 and scaled so that `F[8] == 1` when possible.
fn estimate_fundamental_8pt(src: &[(f64, f64)], dst: &[(f64, f64)]) -> Option<[f64; 9]> {
    if src.len() != dst.len() || src.len() < 8 {
        return None;
    }
    let (src_n, t_src) = normalize_points(src)?;
    let (dst_n, t_dst) = normalize_points(dst)?;

    let n = src_n.len();
    let mut a = nalgebra::DMatrix::<f64>::zeros(n, 9);
    for (i, (&(x, y), &(u, v))) in src_n.iter().zip(dst_n.iter()).enumerate() {
        // Constraint: [u v 1] * F * [x y 1]^T = 0.
        a[(i, 0)] = u * x;
        a[(i, 1)] = u * y;
        a[(i, 2)] = u;
        a[(i, 3)] = v * x;
        a[(i, 4)] = v * y;
        a[(i, 5)] = v;
        a[(i, 6)] = x;
        a[(i, 7)] = y;
        a[(i, 8)] = 1.0;
    }

    // Smallest eigenvector of A^T A (mirrors the homography DLT solver).
    let ata = a.transpose() * a;
    let eig = nalgebra::linalg::SymmetricEigen::new(ata);
    let mut min_idx = 0usize;
    let mut min_val = f64::INFINITY;
    for (i, &v) in eig.eigenvalues.iter().enumerate() {
        if v.is_finite() && v < min_val {
            min_val = v;
            min_idx = i;
        }
    }
    if !min_val.is_finite() {
        return None;
    }
    let f = eig.eigenvectors.column(min_idx);
    if f.len() != 9 {
        return None;
    }
    let mut f_n =
        nalgebra::Matrix3::<f64>::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8]);

    // Enforce the rank-2 constraint (the epipolar constraint is only satisfied
    // by rank-2 fundamental matrices): zero the smallest singular value.
    let svd = nalgebra::linalg::SVD::new(f_n, true, true);
    let s = svd.singular_values;
    if !s.iter().all(|v| v.is_finite()) {
        return None;
    }
    let (u, vt) = match (svd.u, svd.v_t) {
        (Some(u), Some(vt)) => (u, vt),
        _ => return None,
    };
    let mut min_sv_idx = 0usize;
    let mut min_sv = f64::INFINITY;
    for (i, &v) in s.iter().enumerate() {
        if v < min_sv {
            min_sv = v;
            min_sv_idx = i;
        }
    }
    let diag = nalgebra::Matrix3::<f64>::new(
        if min_sv_idx == 0 { 0.0 } else { s[0] },
        0.0,
        0.0,
        0.0,
        if min_sv_idx == 1 { 0.0 } else { s[1] },
        0.0,
        0.0,
        0.0,
        if min_sv_idx == 2 { 0.0 } else { s[2] },
    );
    // Reconstruction: F = U * diag * V^T with the smallest singular value zeroed.
    f_n = u * diag * vt;

    // Denormalize: F = T_dst^T * Fn * T_src.
    let mut f_d = t_dst.transpose() * f_n * t_src;

    // Normalize scale in a stable way.
    if f_d[(2, 2)].is_finite() && f_d[(2, 2)].abs() > 1e-12 {
        f_d /= f_d[(2, 2)];
    } else {
        let mut max_abs = 0.0f64;
        for v in f_d.iter() {
            max_abs = max_abs.max(v.abs());
        }
        if !max_abs.is_finite() || max_abs <= 0.0 {
            return None;
        }
        f_d /= max_abs;
    }

    Some([
        f_d[(0, 0)],
        f_d[(0, 1)],
        f_d[(0, 2)],
        f_d[(1, 0)],
        f_d[(1, 1)],
        f_d[(1, 2)],
        f_d[(2, 0)],
        f_d[(2, 1)],
        f_d[(2, 2)],
    ])
}

/// First-order geometric (Sampson) distance in pixels for the epipolar
/// constraint `xj^T F xi = 0`. Returns INFINITY for degenerate geometry.
fn sampson_distance(f: &[f64; 9], xi: f64, yi: f64, xj: f64, yj: f64) -> f64 {
    let fx = |r: usize, x: f64, y: f64| f[r * 3] * x + f[r * 3 + 1] * y + f[r * 3 + 2];
    let num = xj * fx(0, xi, yi) + yj * fx(1, xi, yi) + fx(2, xi, yi);
    let f_x1_sq = fx(0, xi, yi).powi(2) + fx(1, xi, yi).powi(2);
    let ft_x2_sq = (f[0] * xj + f[3] * yj + f[6]).powi(2) + (f[1] * xj + f[4] * yj + f[7]).powi(2);
    let den = f_x1_sq + ft_x2_sq;
    if !den.is_finite() || den < 1e-12 || !num.is_finite() {
        return f64::INFINITY;
    }
    (num / den.sqrt()).abs()
}

fn fundamental_inliers(
    points_i: &[(f32, f32)],
    points_j: &[(f32, f32)],
    model: &[f64; 9],
    thresh_px: f64,
) -> (Vec<usize>, f64) {
    let t = thresh_px.max(0.0);
    let mut inliers = Vec::new();
    let mut sum = 0.0f64;
    let mut n = 0u32;
    for (idx, (&(xi, yi), &(xj, yj))) in points_i.iter().zip(points_j.iter()).enumerate() {
        let err = sampson_distance(model, xi as f64, yi as f64, xj as f64, yj as f64);
        if err.is_finite() && err <= t {
            inliers.push(idx);
            sum += err;
            n += 1;
        }
    }
    let mean = if n > 0 {
        sum / (n as f64)
    } else {
        f64::INFINITY
    };
    (inliers, mean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::features::Keypoint;
    use crate::alignment::quality::ImageQualityMetrics;

    #[test]
    fn packed_matching_equals_the_generic_search() {
        let mut rng = crate::alignment::features::DeterministicRng::new(5);
        // Few distinct bits, so equal distances are common.
        let mut keypoints = |n: usize, mask: u64| -> Vec<KeypointDescriptor> {
            (0..n)
                .map(|i| KeypointDescriptor {
                    keypoint: crate::alignment::features::Keypoint {
                        id: i as u32,
                        x: 0.0,
                        y: 0.0,
                        scale: 1.0,
                        orientation: None,
                        pyramid_level: 0,
                        response: 1.0,
                    },
                    descriptor: Descriptor::Binary(
                        (0..4)
                            .flat_map(|_| (rng.next_u64() & mask).to_ne_bytes())
                            .collect(),
                    ),
                })
                .collect()
        };
        for (n, m) in [
            (0, 9),
            (9, 0),
            (5, 1),
            (1, 5),
            (70, 33),
            (48, 16),
            (200, 191),
        ] {
            for mask in [u64::MAX, 0x0103, 0] {
                let (a, b) = (keypoints(n, mask), keypoints(m, mask));
                let packed = (
                    packed_descriptors(&a).expect("256-bit descriptors"),
                    packed_descriptors(&b).expect("256-bit descriptors"),
                );
                for (ratio, cross) in [(0.75, true), (0.95, true), (1.0, false)] {
                    assert_eq!(
                        nearest_packed(&packed.0, &packed.1, ratio, cross),
                        nearest_generic(&a, &b, ratio, cross),
                        "{n}x{m} mask {mask:x} ratio {ratio}"
                    );
                }
            }
        }
    }

    fn apply_h(h: &[f64; 9], x: f64, y: f64) -> (f64, f64) {
        apply_homography(h, x, y)
    }

    fn create_dummy_detection(idx: u32, num_kps: usize) -> DetectionResult {
        let mut kps = Vec::new();
        for i in 0..num_kps {
            kps.push(KeypointDescriptor {
                keypoint: Keypoint {
                    id: i as u32,
                    x: (i % 10) as f32 * 10.0,
                    y: (i / 10) as f32 * 10.0,
                    scale: 1.0,
                    orientation: Some(0.0),
                    pyramid_level: 0,
                    response: 1.0,
                },
                descriptor: Descriptor::Binary(vec![(i % 256) as u8; 32]),
            });
        }

        DetectionResult {
            image_idx: idx,
            dimensions: (100, 100),
            keypoints: kps,
            quality: Default::default(),
            pyramid_scales: vec![1.0],
            detection_ms: 0.0,
        }
    }

    #[test]
    fn alternate_model_reuses_matches_without_changing_results() {
        let a = create_dummy_detection(0, 40);
        let mut b = a.clone();
        b.image_idx = 1;
        for kp in &mut b.keypoints {
            kp.keypoint.x += 3.0;
            kp.keypoint.y += 2.0;
        }
        let sim = RobustMatcher::new(RansacConfig {
            model_type: GeometricModel::Similarity,
            ..Default::default()
        });
        let hom = RobustMatcher::new(RansacConfig {
            model_type: GeometricModel::Homography,
            ..Default::default()
        });
        let pair = ImagePair { i: 0, j: 1 };
        let independent = (
            sim.match_pair(&a, &b, pair).unwrap(),
            hom.match_pair(&a, &b, pair).unwrap(),
        );
        let shared = sim.match_pair_with_alternate(&hom, &a, &b, pair).unwrap();
        for (expected, actual) in [(independent.0, shared.0), (independent.1, shared.1)] {
            assert_eq!(expected.num_raw_matches, actual.num_raw_matches);
            assert_eq!(expected.num_inliers, actual.num_inliers);
            assert_eq!(expected.inlier_ratio, actual.inlier_ratio);
            assert_eq!(expected.rejection_reason, actual.rejection_reason);
            assert_eq!(
                format!("{:?}", expected.transform),
                format!("{:?}", actual.transform)
            );
            assert_eq!(
                format!("{:?}", expected.all_matches),
                format!("{:?}", actual.all_matches)
            );
        }
    }

    #[test]
    fn match_pair_rejects_descriptor_matches_without_geometric_consensus() {
        let mut a = create_dummy_detection(0, 40);
        let mut b = a.clone();
        b.image_idx = 1;
        for (i, kp) in a.keypoints.iter_mut().enumerate() {
            kp.keypoint.x = (i % 8) as f32 * 10.0;
            kp.keypoint.y = (i / 8) as f32 * 10.0;
        }
        for (i, kp) in b.keypoints.iter_mut().enumerate() {
            kp.keypoint.x = ((i * 37 + 11) % 97) as f32;
            kp.keypoint.y = ((i * i * 13 + 7) % 89) as f32;
        }
        let matcher = RobustMatcher::new(RansacConfig {
            model_type: GeometricModel::Similarity,
            min_inliers: 20,
            min_inlier_ratio: 0.8,
            inlier_threshold_px: 0.1,
            ..Default::default()
        });
        let result = matcher.match_pair(&a, &b, ImagePair::new(0, 1)).unwrap();
        assert_eq!(result.num_raw_matches, 40);
        assert_eq!(result.num_inliers as usize, result.inlier_matches.len());
        assert!(result.inlier_ratio < 0.8);
        assert!(!result.is_valid());
    }

    /// Invariant (independent review 2026-11-08 §2.2): the reported inlier
    /// mask must describe the returned (refined) transform, not the
    /// pre-refinement RANSAC sample. Every match reported as an inlier must
    /// fit the returned model within the configured threshold, and every
    /// match beyond it must not be marked as an inlier.
    fn assert_inlier_mask_matches_returned_transform(result: &MatchResult, threshold: f32) {
        assert!(result.transform.is_some(), "scene must solve");
        assert_eq!(
            result.num_inliers as usize,
            result.inlier_matches.len(),
            "num_inliers must count the reported inlier matches"
        );
        for m in &result.all_matches {
            let fits =
                m.reprojection_error_px.is_finite() && m.reprojection_error_px <= threshold + 1e-3;
            assert_eq!(
                m.is_inlier, fits,
                "inlier mask disagrees with the returned model's residual ({:.4}px)",
                m.reprojection_error_px
            );
        }
    }

    /// 48-point grid under a per-model ground-truth map with deterministic
    /// per-point noise (no RNG) plus five gross outliers.
    fn noisy_scene_detections(model: GeometricModel) -> (DetectionResult, DetectionResult) {
        let mut src = Vec::new();
        let mut dst = Vec::new();
        for row in 0..6u32 {
            for col in 0..8u32 {
                let idx = row * 8 + col;
                let x = col as f32 * 90.0 + 10.0;
                let y = row as f32 * 85.0 + 10.0;
                let (tx, ty) = match model {
                    GeometricModel::Affine => {
                        // ~2° rotation + 1% scale + small translation.
                        let (s, c) = 2.0f32.to_radians().sin_cos();
                        (1.01 * (c * x - s * y) + 3.0, 1.01 * (s * x + c * y) - 2.0)
                    }
                    GeometricModel::Homography => {
                        // Mild projective map.
                        let w = 2.0e-5 * x + 1.5e-5 * y + 1.0;
                        (
                            (1.03 * x + 0.002 * y + 4.0) / w,
                            (-0.001 * x + 0.97 * y - 3.0) / w,
                        )
                    }
                    GeometricModel::Fundamental => {
                        // Pure translation with per-point depth: the parallax
                        // varies across the grid, keeping the scene
                        // non-planar so the fundamental matrix is
                        // identifiable (planar data admits any epipole).
                        let depth = 60.0 + (idx % 9) as f32 * 30.0;
                        let parallax = 90.0 / depth;
                        (x + 12.0 * parallax, y + 7.0 * parallax)
                    }
                    GeometricModel::Similarity => unreachable!("similarity has no refinement"),
                };
                let mut nx = (((idx * 7) % 13) as f32 - 6.0) * 0.12;
                let mut ny = (((idx * 11) % 17) as f32 - 8.0) * 0.12;
                if matches!(idx, 5 | 17 | 29 | 41 | 47) {
                    // Gross outliers, far beyond any sane threshold.
                    nx += 37.0;
                    ny -= 29.0;
                }
                src.push((x, y));
                dst.push((tx + nx, ty + ny));
            }
        }

        let build = |image_idx: u32, pts: &[(f32, f32)]| DetectionResult {
            image_idx,
            dimensions: (800, 600),
            keypoints: pts
                .iter()
                .enumerate()
                .map(|(i, &(x, y))| KeypointDescriptor {
                    keypoint: Keypoint {
                        id: i as u32,
                        x,
                        y,
                        scale: 1.0,
                        orientation: Some(0.0),
                        pyramid_level: 0,
                        response: 1.0,
                    },
                    descriptor: Descriptor::Binary(vec![i as u8; 32]),
                })
                .collect(),
            quality: ImageQualityMetrics::default(),
            pyramid_scales: vec![1.0],
            detection_ms: 0.0,
        };
        (build(0, &src), build(1, &dst))
    }

    #[test]
    fn inlier_mask_describes_the_refined_model_for_every_model_type() {
        for (model, threshold) in [
            (GeometricModel::Affine, 1.5f32),
            (GeometricModel::Homography, 1.5),
            (GeometricModel::Fundamental, 1.5),
        ] {
            let (a, b) = noisy_scene_detections(model);
            let matcher = RobustMatcher::new(RansacConfig {
                model_type: model,
                inlier_threshold_px: threshold,
                min_inliers: 12,
                min_inlier_ratio: 0.25,
                ..Default::default()
            });
            let result = matcher.match_pair(&a, &b, ImagePair::new(0, 1)).unwrap();
            assert!(
                result.num_inliers >= 12,
                "{model:?}: expected a real consensus, got {} inliers",
                result.num_inliers
            );
            // The five gross outliers must stay out of the consensus.
            for idx in [5usize, 17, 29, 41, 47] {
                assert!(
                    !result.all_matches[idx].is_inlier,
                    "{model:?}: gross outlier {idx} was accepted"
                );
            }
            assert_inlier_mask_matches_returned_transform(&result, threshold);
        }
    }

    #[test]
    fn low_quality_guard_enables_cross_check_and_reduces_duplicate_links() {
        // Construct a case where two keypoints in image i both prefer the same keypoint in j.
        // Cross-check should remove one of them.
        let mut img_i = DetectionResult {
            image_idx: 0,
            dimensions: (100, 100),
            keypoints: vec![
                KeypointDescriptor {
                    keypoint: Keypoint {
                        id: 0,
                        x: 10.0,
                        y: 10.0,
                        scale: 1.0,
                        orientation: Some(0.0),
                        pyramid_level: 0,
                        response: 10.0,
                    },
                    descriptor: Descriptor::Float(vec![0.0; 8]),
                },
                KeypointDescriptor {
                    keypoint: Keypoint {
                        id: 1,
                        x: 20.0,
                        y: 10.0,
                        scale: 1.0,
                        orientation: Some(0.0),
                        pyramid_level: 0,
                        response: 10.0,
                    },
                    descriptor: Descriptor::Float(vec![0.0; 8]),
                },
            ],
            quality: ImageQualityMetrics::default(),
            pyramid_scales: vec![1.0],
            detection_ms: 0.0,
        };

        let img_j = DetectionResult {
            image_idx: 1,
            dimensions: (100, 100),
            keypoints: vec![
                KeypointDescriptor {
                    keypoint: Keypoint {
                        id: 0,
                        x: 11.0,
                        y: 10.0,
                        scale: 1.0,
                        orientation: Some(0.0),
                        pyramid_level: 0,
                        response: 10.0,
                    },
                    descriptor: Descriptor::Float(vec![0.0; 8]),
                },
                KeypointDescriptor {
                    keypoint: Keypoint {
                        id: 1,
                        x: 90.0,
                        y: 90.0,
                        scale: 1.0,
                        orientation: Some(0.0),
                        pyramid_level: 0,
                        response: 10.0,
                    },
                    descriptor: Descriptor::Float(vec![255.0; 8]),
                },
            ],
            quality: ImageQualityMetrics::default(),
            pyramid_scales: vec![1.0],
            detection_ms: 0.0,
        };

        let cfg = RansacConfig {
            min_inliers: 1,
            ..Default::default()
        };
        let matcher = RobustMatcher::new(cfg);

        let r_hi = matcher
            .match_pair(&img_i, &img_j, ImagePair::new(0, 1))
            .unwrap();
        assert_eq!(r_hi.num_raw_matches, 2);

        // Mark image i as low-texture, triggering cross-check.
        img_i.quality = ImageQualityMetrics {
            likely_low_texture: true,
            ..ImageQualityMetrics::default()
        };
        let r_lo = matcher
            .match_pair(&img_i, &img_j, ImagePair::new(0, 1))
            .unwrap();
        assert_eq!(r_lo.num_raw_matches, 1);
    }

    #[test]
    fn ransac_early_exit_short_circuits_on_all_inlier_fit() {
        // A perfect fit (w = 1) satisfies the adaptive criterion after a single
        // iteration; previously it returned usize::MAX and ran the full schedule.
        assert_eq!(ransac_early_exit_iterations(10, 10, 2, 0.99), 1);
        assert_eq!(ransac_early_exit_iterations(200, 100, 2, 0.99), 1);
        // No inliers / no points: never exit early (degenerate).
        assert_eq!(ransac_early_exit_iterations(0, 10, 2, 0.99), usize::MAX);
        assert_eq!(ransac_early_exit_iterations(5, 0, 2, 0.99), usize::MAX);
        // Partial inlier ratios: finite, and decreasing confidence-demand with
        // better ratios (monotone sanity).
        let weak = ransac_early_exit_iterations(3, 10, 2, 0.99);
        let strong = ransac_early_exit_iterations(8, 10, 2, 0.99);
        assert!(
            weak > strong,
            "weak ratio {weak} must need more iterations than strong {strong}"
        );
        assert!(
            strong < 1000,
            "strong ratio should terminate quickly, got {strong}"
        );
    }

    #[test]
    fn ransac_populates_reprojection_errors_when_model_exists() {
        let cfg = RansacConfig {
            max_iterations: 50,
            inlier_threshold_px: 1.0,
            min_inlier_ratio: 0.1,
            min_inliers: 4,
            confidence: 0.99,
            model_type: GeometricModel::Similarity,
        };
        let matcher = RobustMatcher::new(cfg);

        // 4 perfect matches under a translation-only similarity model.
        let pts_i = [(10.0, 10.0), (20.0, 10.0), (10.0, 20.0), (20.0, 20.0)];
        let pts_j = [(15.0, 7.0), (25.0, 7.0), (15.0, 17.0), (25.0, 17.0)];

        let kps_i: Vec<KeypointDescriptor> = pts_i
            .iter()
            .enumerate()
            .map(|(id, (x, y))| KeypointDescriptor {
                keypoint: Keypoint {
                    id: id as u32,
                    x: *x,
                    y: *y,
                    scale: 1.0,
                    orientation: Some(0.0),
                    pyramid_level: 0,
                    response: 10.0,
                },
                descriptor: Descriptor::Binary(vec![id as u8; 32]),
            })
            .collect();

        let kps_j: Vec<KeypointDescriptor> = pts_j
            .iter()
            .enumerate()
            .map(|(id, (x, y))| KeypointDescriptor {
                keypoint: Keypoint {
                    id: id as u32,
                    x: *x,
                    y: *y,
                    scale: 1.0,
                    orientation: Some(0.0),
                    pyramid_level: 0,
                    response: 10.0,
                },
                descriptor: Descriptor::Binary(vec![id as u8; 32]),
            })
            .collect();

        let matches: Vec<KeypointMatch> = (0..4)
            .map(|i| KeypointMatch {
                idx_i: i,
                idx_j: i,
                distance: 0.0,
                is_inlier: false,
                reprojection_error_px: 0.0,
            })
            .collect();

        let (inliers, _model, errors) = matcher.ransac_verification(&matches, &kps_i, &kps_j);
        assert_eq!(inliers.len(), 4);
        assert_eq!(errors.len(), 4);
        // Errors should be finite and near zero for the perfect model.
        assert!(errors.iter().all(|e| e.is_finite() && *e < 1e-3));
    }

    #[test]
    fn ransac_early_exit_formula_matches_classic_ransac() {
        use super::ransac_early_exit_iterations as needed;
        // No inliers yet: never exit.
        assert_eq!(needed(0, 100, 2, 0.99), usize::MAX);
        // Perfect fit: the criterion is already satisfied — exit after one
        // iteration (the earlier code returned usize::MAX and always ran the
        // full schedule; deliberately changed, perf-only).
        assert_eq!(needed(100, 100, 2, 0.99), 1);
        // w=0.5, s=2, confidence=0.99: N = ceil(ln(0.01)/ln(1-0.25)) = 17.
        assert_eq!(needed(50, 100, 2, 0.99), 17);
        // Confidence 1.0 can never be reached exactly -> never exit.
        assert_eq!(needed(50, 100, 2, 1.0), usize::MAX);
        // Higher sample size requires more iterations at the same ratio.
        assert!(needed(50, 100, 4, 0.99) > needed(50, 100, 2, 0.99));
    }

    #[test]
    fn ransac_perfect_synthetic_data_reports_zero_error_inliers() {
        let cfg = RansacConfig {
            max_iterations: 2_000,
            inlier_threshold_px: 1.0,
            min_inlier_ratio: 0.1,
            min_inliers: 4,
            confidence: 0.99,
            model_type: GeometricModel::Similarity,
        };
        let matcher = RobustMatcher::new(cfg);

        // 8 perfect matches under a rotation+scale similarity; residuals for
        // perfect inliers must be included in the stats (not filtered out).
        let pts_i: Vec<(f32, f32)> = (0..8)
            .map(|k| (k as f32 * 7.0, (k % 3) as f32 * 5.0))
            .collect();
        let pts_j: Vec<(f32, f32)> = pts_i
            .iter()
            .map(|(x, y)| (2.0 * y, -2.0 * x + 100.0))
            .collect();

        let kps_i: Vec<KeypointDescriptor> = pts_i
            .iter()
            .enumerate()
            .map(|(id, (x, y))| KeypointDescriptor {
                keypoint: Keypoint {
                    id: id as u32,
                    x: *x,
                    y: *y,
                    scale: 1.0,
                    orientation: Some(0.0),
                    pyramid_level: 0,
                    response: 10.0,
                },
                descriptor: Descriptor::Binary(vec![id as u8; 32]),
            })
            .collect();
        let kps_j: Vec<KeypointDescriptor> = pts_j
            .iter()
            .enumerate()
            .map(|(id, (x, y))| KeypointDescriptor {
                keypoint: Keypoint {
                    id: id as u32,
                    x: *x,
                    y: *y,
                    scale: 1.0,
                    orientation: Some(0.0),
                    pyramid_level: 0,
                    response: 10.0,
                },
                descriptor: Descriptor::Binary(vec![id as u8; 32]),
            })
            .collect();
        let matches: Vec<KeypointMatch> = (0..8)
            .map(|i| KeypointMatch {
                idx_i: i,
                idx_j: i,
                distance: 0.0,
                is_inlier: false,
                reprojection_error_px: 0.0,
            })
            .collect();

        let (inliers, model, errors) = matcher.ransac_verification(&matches, &kps_i, &kps_j);
        assert_eq!(inliers.len(), 8, "all perfect matches must be inliers");
        assert!(model.is_some());
        assert!(errors.iter().all(|e| e.is_finite() && *e < 1e-2));

        // Perfect inliers (error == 0) must be part of the residual stats.
        let stats = matcher.compute_residuals(&matches);
        assert_eq!(stats.min_px, 0.0);
        assert_eq!(stats.max_px, 0.0);
        assert_eq!(stats.mean_px, 0.0);
    }

    #[test]
    fn ransac_config_presets() {
        let fast = RansacConfig::fast();
        assert_eq!(fast.max_iterations, 200);
        assert_eq!(fast.model_type, GeometricModel::Similarity);

        let accurate = RansacConfig::accurate();
        assert_eq!(accurate.max_iterations, 2000);
        assert_eq!(accurate.model_type, GeometricModel::Fundamental);
    }

    #[test]
    fn robust_matcher_rejects_few_matches() {
        let config = RansacConfig::default();
        let matcher = RobustMatcher::new(config);

        let img_i = create_dummy_detection(0, 5);
        let img_j = create_dummy_detection(1, 5);

        let result = matcher
            .match_pair(&img_i, &img_j, ImagePair::new(0, 1))
            .unwrap();

        // With random binary descriptors, few matches expected
        assert!(result.num_raw_matches < 10 || result.rejection_reason.is_some());
    }

    #[test]
    fn residual_stats_computation() {
        let config = RansacConfig::default();
        let matcher = RobustMatcher::new(config);

        let inliers = vec![
            KeypointMatch {
                idx_i: 0,
                idx_j: 0,
                distance: 0.0,
                is_inlier: true,
                reprojection_error_px: 1.0,
            },
            KeypointMatch {
                idx_i: 1,
                idx_j: 1,
                distance: 0.0,
                is_inlier: true,
                reprojection_error_px: 2.0,
            },
            KeypointMatch {
                idx_i: 2,
                idx_j: 2,
                distance: 0.0,
                is_inlier: true,
                reprojection_error_px: 3.0,
            },
        ];

        let stats = matcher.compute_residuals(&inliers);
        assert!((stats.mean_px - 2.0).abs() < 0.001);
        assert_eq!(stats.median_px, 2.0);
        assert_eq!(stats.max_px, 3.0);
        assert_eq!(stats.min_px, 1.0);
    }

    #[test]
    fn deterministic_rng_produces_consistent_values() {
        let mut rng1 = DeterministicRng::new(12345);
        let mut rng2 = DeterministicRng::new(12345);

        for _ in 0..100 {
            assert_eq!(rng1.next_u64(), rng2.next_u64());
        }
    }

    #[test]
    fn match_result_validity() {
        let valid = MatchResult {
            pair: ImagePair::new(0, 1),
            num_raw_matches: 100,
            num_inliers: 20,
            inlier_ratio: 0.5,
            inlier_matches: vec![KeypointMatch {
                idx_i: 0,
                idx_j: 0,
                distance: 1.0,
                is_inlier: true,
                reprojection_error_px: 1.0,
            }],
            all_matches: Vec::new(),
            transform: None,
            residuals: ResidualStats::default(),
            match_ms: 0.0,
            rejection_reason: None,
            recovered_by_bridge: false,
        };
        assert!(valid.is_valid());

        let invalid = MatchResult {
            pair: ImagePair::new(0, 1),
            num_raw_matches: 100,
            num_inliers: 2,
            inlier_ratio: 0.05,
            inlier_matches: vec![],
            all_matches: Vec::new(),
            transform: None,
            residuals: ResidualStats::default(),
            match_ms: 0.0,
            rejection_reason: Some("test".to_string()),
            recovered_by_bridge: false,
        };
        assert!(!invalid.is_valid());
    }

    #[test]
    fn affine_ls_recovers_simple_transform() {
        // x' = 2x + 0.5y + 10
        // y' = -0.25x + 1.5y - 3
        let m_true = [2.0, 0.5, 10.0, -0.25, 1.5, -3.0];
        let src: Vec<(f64, f64)> = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (0.0, 10.0),
            (10.0, 10.0),
            (3.0, 7.0),
        ];
        let dst: Vec<(f64, f64)> = src
            .iter()
            .map(|&(x, y)| apply_affine(&m_true, x, y))
            .collect();

        let m_est = estimate_affine_ls(&src, &dst).unwrap();
        for (a, b) in m_est.iter().zip(m_true.iter()) {
            assert!((a - b).abs() < 1e-9, "{m_est:?} vs {m_true:?}");
        }
    }

    #[test]
    fn homography_dlt_recovers_perspective_transform() {
        // A mild perspective warp.
        let h_true = [1.0, 0.1, 15.0, -0.05, 1.2, -7.0, 0.0008, 0.0005, 1.0];

        let src: Vec<(f64, f64)> = vec![
            (0.0, 0.0),
            (100.0, 0.0),
            (0.0, 80.0),
            (100.0, 80.0),
            (50.0, 40.0),
            (20.0, 60.0),
        ];
        let dst: Vec<(f64, f64)> = src.iter().map(|&(x, y)| apply_h(&h_true, x, y)).collect();
        let h_est = estimate_homography_dlt(&src, &dst).unwrap();

        // Validate by reprojection error (avoid comparing matrix scale/parameterization).
        let mut max_err = 0.0f64;
        for (s, d) in src.iter().zip(dst.iter()) {
            let (xp, yp) = apply_h(&h_est, s.0, s.1);
            let err = ((xp - d.0).powi(2) + (yp - d.1).powi(2)).sqrt();
            max_err = max_err.max(err);
        }
        assert!(max_err < 1e-6, "max_err={max_err} h_est={h_est:?}");
    }

    #[test]
    fn ransac_homography_is_deterministic_for_same_inputs() {
        let cfg = RansacConfig {
            model_type: GeometricModel::Homography,
            max_iterations: 200,
            inlier_threshold_px: 0.5,
            min_inliers: 6,
            ..Default::default()
        };
        let m = RobustMatcher::new(cfg);

        let h_true = [1.0, 0.02, 3.0, -0.01, 1.0, -2.0, 0.0003, 0.0002, 1.0];
        let mut pts_i: Vec<(f32, f32)> = Vec::new();
        let mut pts_j: Vec<(f32, f32)> = Vec::new();
        for y in 0..3 {
            for x in 0..3 {
                let p = (x as f64 * 50.0 + 10.0, y as f64 * 40.0 + 5.0);
                let q = apply_h(&h_true, p.0, p.1);
                pts_i.push((p.0 as f32, p.1 as f32));
                pts_j.push((q.0 as f32, q.1 as f32));
            }
        }
        // Add a couple of outliers.
        pts_i.push((10.0, 10.0));
        pts_j.push((999.0, 999.0));
        pts_i.push((20.0, 30.0));
        pts_j.push((-999.0, 500.0));

        let (_in1, t1, _e1) = m.ransac_homography(&pts_i, &pts_j, pts_i.len());
        let (_in2, t2, _e2) = m.ransac_homography(&pts_i, &pts_j, pts_i.len());
        match (t1, t2) {
            (Some(GeometricTransform::Homography(a)), Some(GeometricTransform::Homography(b))) => {
                for (x, y) in a.iter().zip(b.iter()) {
                    assert!(((*x as f64) - (*y as f64)).abs() < 1e-12);
                }
            }
            other => panic!("unexpected transforms: {other:?}"),
        }
    }

    struct SyntheticEpipolarData {
        src: Vec<(f64, f64)>,
        dst: Vec<(f64, f64)>,
    }

    /// Project a synthetic 3D point cloud through two pinhole cameras and
    /// return the pixel correspondences (both K = I; F = [t]x R up to scale).
    fn synthetic_epipolar_correspondences() -> SyntheticEpipolarData {
        let rot = nalgebra::Rotation3::from_euler_angles(0.05, -0.08, 0.02);
        let t = nalgebra::Vector3::new(1.0, 0.05, -0.1);
        let r = rot.matrix();

        let project = |p: nalgebra::Vector3<f64>| ((p.x / p.z), (p.y / p.z));
        let mut src = Vec::new();
        let mut dst = Vec::new();
        for yy in -3i32..=3 {
            for xx in -3i32..=3 {
                let p = nalgebra::Vector3::new(xx as f64, yy as f64, 6.0);
                let p2 = r * p + t;
                if p2.z <= 0.1 {
                    continue;
                }
                src.push(project(p));
                dst.push(project(p2));
            }
        }
        assert!(src.len() >= 8);
        SyntheticEpipolarData { src, dst }
    }

    fn epipolar_residual(f: &[f64; 9], x: (f64, f64), u: (f64, f64)) -> f64 {
        (u.0 * (f[0] * x.0 + f[1] * x.1 + f[2])
            + u.1 * (f[3] * x.0 + f[4] * x.1 + f[5])
            + (f[6] * x.0 + f[7] * x.1 + f[8]))
            .abs()
    }

    #[test]
    fn fundamental_8pt_recovers_epipolar_geometry() {
        let d = synthetic_epipolar_correspondences();
        let (src, dst) = (&d.src, &d.dst);
        let f = estimate_fundamental_8pt(src, dst).expect("8pt estimate should succeed");

        let mut max_res = 0.0f64;
        for (x, u) in src.iter().zip(dst.iter()) {
            max_res = max_res.max(epipolar_residual(&f, *x, *u));
        }
        assert!(max_res < 1e-6, "max epipolar residual {max_res}");
    }

    #[test]
    fn fundamental_8pt_enforces_rank2() {
        let d = synthetic_epipolar_correspondences();
        let (src, dst) = (&d.src, &d.dst);
        let f = estimate_fundamental_8pt(src, dst).unwrap();
        let m = nalgebra::Matrix3::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8]);
        let s = nalgebra::linalg::SVD::new(m, false, false).singular_values;
        // Two nonzero singular values; the smallest is zeroed by construction.
        assert!(s[0] > 1e-9 && s[1] > 1e-9);
        assert!(s[2] < 1e-9, "singular values {s}");
    }

    #[test]
    fn ransac_fundamental_rejects_outliers_and_is_deterministic() {
        let mut cfg = RansacConfig::accurate();
        cfg.max_iterations = 2000;
        // Normalized-camera test data: good matches sit at ~1e-14 Sampson
        // distance, so a tight threshold separates the injected outliers.
        cfg.inlier_threshold_px = 0.05;
        cfg.min_inliers = 8;
        let m = RobustMatcher::new(cfg);

        let d = synthetic_epipolar_correspondences();
        let (src_raw, dst_raw) = (&d.src, &d.dst);
        let mut pts_i: Vec<(f32, f32)> = src_raw
            .iter()
            .map(|(x, y)| (*x as f32, *y as f32))
            .collect();
        let mut pts_j: Vec<(f32, f32)> = dst_raw
            .iter()
            .map(|(x, y)| (*x as f32, *y as f32))
            .collect();
        let num_good = pts_i.len();
        // Add outliers that violate the epipolar geometry.
        pts_i.push((1.0, 1.0));
        pts_j.push((50.0, -30.0));
        pts_i.push((-2.0, 3.0));
        pts_j.push((17.5, 900.0));

        let (in1, t1, _e1) = m.ransac_fundamental(&pts_i, &pts_j, pts_i.len());
        let (in2, t2, _e2) = m.ransac_fundamental(&pts_i, &pts_j, pts_i.len());

        assert_eq!(in1, in2, "deterministic for identical inputs");
        assert!(in1.iter().filter(|&&v| v).count() >= num_good);
        // Outliers (last two) must be rejected.
        assert!(!in1[num_good]);
        assert!(!in1[num_good + 1]);
        assert!(matches!(t1, Some(GeometricTransform::Fundamental(_))));
        match (t1, t2) {
            (
                Some(GeometricTransform::Fundamental(a)),
                Some(GeometricTransform::Fundamental(b)),
            ) => {
                for (x, y) in a.iter().zip(b.iter()) {
                    assert!(((*x as f64) - (*y as f64)).abs() < 1e-12);
                }
            }
            other => panic!("unexpected transforms: {other:?}"),
        }
    }

    #[test]
    fn ransac_fundamental_marks_synthetic_epipolar_inliers_with_zero_error() {
        let mut cfg = RansacConfig::accurate();
        cfg.inlier_threshold_px = 0.05;
        cfg.min_inliers = 8;
        let m = RobustMatcher::new(cfg);

        let d = synthetic_epipolar_correspondences();
        let (src_raw, dst_raw) = (&d.src, &d.dst);
        let pts_i: Vec<(f32, f32)> = src_raw
            .iter()
            .map(|(x, y)| (*x as f32, *y as f32))
            .collect();
        let pts_j: Vec<(f32, f32)> = dst_raw
            .iter()
            .map(|(x, y)| (*x as f32, *y as f32))
            .collect();

        let (inliers, model, errors) = m.ransac_fundamental(&pts_i, &pts_j, pts_i.len());
        assert!(
            inliers.iter().all(|&v| v),
            "all perfect epipolar matches must be inliers"
        );
        assert!(model.is_some());
        assert!(errors.iter().all(|e| e.is_finite() && *e < 1e-3));
    }

    /// Near-degenerate minimal homography samples (any three points
    /// near-collinear on either side) must be flagged, while well-spread
    /// samples pass regardless of coordinate scale.
    #[test]
    fn homography_sample_degeneracy_flags_collinear_minimal_samples() {
        // Exact collinearity (three points on one line) is rejected.
        let collinear = [(0.0, 0.0), (100.0, 0.0), (200.0, 0.0), (0.0, 150.0)];
        assert!(homography_sample_is_unusable(&collinear, &collinear));
        // Near-collinear (0.002px sag on a 400px baseline) is rejected.
        let near_collinear = [(0.0, 0.0), (200.0, 0.002), (400.0, 0.0), (0.0, 150.0)];
        assert!(homography_sample_is_unusable(
            &near_collinear,
            &near_collinear
        ));
        // Well-spread samples pass, including tiny-coordinate frames
        // (scale-aware: small coordinates alone are not degeneracy) and
        // wide-baseline large-coordinate frames.
        let spread_small = [(0.0, 0.0), (1.0, 0.1), (0.2, 1.0), (0.9, 0.8)];
        let spread_large = [
            (0.0, 0.0),
            (4000.0, 200.0),
            (800.0, 3000.0),
            (3900.0, 2900.0),
        ];
        assert!(!homography_sample_is_unusable(&spread_small, &spread_small));
        assert!(!homography_sample_is_unusable(&spread_large, &spread_large));
        // Degeneracy on either side alone rejects the sample.
        assert!(homography_sample_is_unusable(&spread_large, &collinear));
        assert!(homography_sample_is_unusable(&collinear, &spread_large));
        // Coincident points have no spread and cannot constrain a model.
        let flat = [(1.0, 1.0); 4];
        assert!(homography_sample_is_unusable(&flat, &spread_large));
    }

    /// 12 good correspondences on a circle under a ground-truth homography
    /// plus 16 outliers that are EXACTLY collinear in image i (their dst is a
    /// second homography's image of that line). A 4-point DLT sample drawn
    /// from the outlier line used to fit a garbage homography that agrees
    /// with the outliers projectively along the whole line, so the degenerate
    /// consensus (16 inliers) beat the true model (12) and won RANSAC. The
    /// minimal-sample collinearity rejection drops those samples, so the true
    /// model wins. Disabling `homography_sample_is_unusable` in
    /// `ransac_homography` flips this test: the degenerate model is returned.
    #[test]
    fn ransac_homography_rejects_collinear_minimal_samples_and_recovers_true_model() {
        let h_true = [1.0, 0.02, 5.0, -0.01, 0.98, -3.0, 2.0e-5, 1.0e-5, 1.0];
        let h_bad = [0.8, 0.1, 60.0, -0.05, 1.1, 40.0, 1.0e-4, -3.0e-5, 1.0];

        let mut pts_i: Vec<(f32, f32)> = Vec::new();
        let mut pts_j: Vec<(f32, f32)> = Vec::new();
        // Good correspondences: 12 points on a circle (no three collinear).
        let num_good = 12usize;
        for k in 0..num_good {
            let phi = std::f64::consts::TAU * (k as f64) / (num_good as f64) + 0.3;
            let p = (400.0 + 200.0 * phi.cos(), 280.0 + 200.0 * phi.sin());
            let q = apply_h(&h_true, p.0, p.1);
            pts_i.push((p.0 as f32, p.1 as f32));
            pts_j.push((q.0 as f32, q.1 as f32));
        }
        // Outliers: exactly collinear in image i; dst = H_bad(src) so the
        // whole outlier line is mutually consistent under a degenerate fit.
        for k in 0..16usize {
            let p = (15.0 + 40.0 * k as f64, 250.0);
            let q = apply_h(&h_bad, p.0, p.1);
            pts_i.push((p.0 as f32, p.1 as f32));
            pts_j.push((q.0 as f32, q.1 as f32));
        }

        let mut cfg = RansacConfig {
            model_type: GeometricModel::Homography,
            inlier_threshold_px: 1.5,
            min_inliers: 6,
            ..Default::default()
        };
        cfg.max_iterations = 2000;
        let m = RobustMatcher::new(cfg);
        let (inliers, model, _errors) = m.ransac_homography(&pts_i, &pts_j, pts_i.len());

        let Some(GeometricTransform::Homography(h32)) = model else {
            panic!("the true consensus must produce a homography");
        };
        let h: [f64; 9] = h32.map(|v| v as f64);
        // The recovered model is the TRUE homography, not the degenerate
        // line-to-line fit: good points reproject far inside the threshold.
        let mut max_good_err = 0.0f64;
        for (idx, &(x, y)) in pts_i.iter().enumerate().take(num_good) {
            let (xp, yp) = apply_h(&h, x as f64, y as f64);
            let err =
                ((xp - pts_j[idx].0 as f64).powi(2) + (yp - pts_j[idx].1 as f64).powi(2)).sqrt();
            max_good_err = max_good_err.max(err);
            assert!(
                inliers[idx],
                "good point {idx} ({err:.2}px) must be an inlier of the true model"
            );
        }
        assert!(
            max_good_err < 0.5,
            "recovered model deviates from ground truth on good points: {max_good_err}"
        );
        for (outlier_idx, &inlier) in inliers.iter().enumerate().skip(num_good) {
            assert!(
                !inlier,
                "collinear outlier {outlier_idx} must not join the consensus"
            );
        }
    }

    /// Threshold semantics are unified to `err <= threshold` across models
    /// (similarity previously used `<`, contradicting the affine / homography
    /// / fundamental inlier helpers and the refined-mask recompute).
    #[test]
    fn similarity_inliers_include_residual_exactly_at_threshold() {
        let cfg = RansacConfig {
            model_type: GeometricModel::Similarity,
            inlier_threshold_px: 3.0,
            ..Default::default()
        };
        let matcher = RobustMatcher::new(cfg);
        let pts_i: Vec<(f32, f32)> = vec![(10.0, 10.0), (20.0, 10.0), (30.0, 30.0), (40.0, 40.0)];
        // Pure translation by exactly the threshold distance: every residual
        // is exactly 3.0px, so only `err <= t` admits them.
        let pts_j: Vec<(f32, f32)> = pts_i.iter().map(|(x, y)| (x + 3.0, *y)).collect();

        let (inliers, model, _errors) = matcher.ransac_similarity(&pts_i, &pts_j, pts_i.len());
        assert!(model.is_some());
        assert_eq!(
            inliers.iter().filter(|&&v| v).count(),
            pts_i.len(),
            "residuals exactly at the threshold must be inliers"
        );
    }

    #[test]
    fn sample_unique_indices_returns_identity_when_pool_equals_sample_size() {
        let mut rng = DeterministicRng::new(7);
        // Pool == sample: the only fully-unique k-sample is the identity
        // permutation, returned without consuming RNG (the rejection loop it
        // replaces succeeded ~0.24% of the time for the 8-point fundamental
        // sample and silently biased the iteration budget).
        assert_eq!(
            sample_unique_indices(&mut rng, 8, 8),
            Some(vec![0, 1, 2, 3, 4, 5, 6, 7])
        );
        assert_eq!(
            sample_unique_indices(&mut rng, 4, 4),
            Some(vec![0, 1, 2, 3])
        );
        assert_eq!(sample_unique_indices(&mut rng, 1, 1), Some(vec![0]));
        // Pool > sample keeps the rejection-sampling path: k unique in-range
        // indices in draw order.
        let idxs = sample_unique_indices(&mut rng, 20, 4).expect("pool larger than sample");
        assert_eq!(idxs.len(), 4);
        assert!(idxs.iter().all(|&i| i < 20));
        let mut sorted = idxs.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 4, "indices must be unique");
        // Pool < sample stays None.
        assert_eq!(sample_unique_indices(&mut rng, 3, 4), None);
    }

    /// Mirror images (water, symmetric facades) and folds across the horizon
    /// fit a homography exactly, but no camera turn produces one.
    #[test]
    fn ransac_rejects_mirrored_and_folded_matches() {
        let points: Vec<(f32, f32)> = (0..40)
            .map(|k| ((k * 53 % 600) as f32, (k * 97 % 400) as f32))
            .collect();
        let matcher = |model_type| {
            RobustMatcher::new(RansacConfig {
                model_type,
                ..Default::default()
            })
        };
        let homography = matcher(GeometricModel::Homography);
        let affine = matcher(GeometricModel::Affine);

        let mirrored: Vec<_> = points.iter().map(|&(x, y)| (620.0 - x, y)).collect();
        let (inliers, _, _) = homography.ransac_homography(&points, &mirrored, points.len());
        assert!(inliers.iter().filter(|&&i| i).count() < 6);
        let (inliers, _, _) = affine.ransac_affine(&points, &mirrored, points.len());
        assert!(inliers.iter().filter(|&&i| i).count() < 6);

        // w = 0 at x = 300: only one side can be in front of the camera.
        let fold = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.01, 0.0, -3.005];
        let folded: Vec<_> = points
            .iter()
            .map(|&(x, y)| {
                let (u, v) = apply_h(&fold, x as f64, y as f64);
                (u as f32, v as f32)
            })
            .collect();
        let (inliers, _, _) = homography.ransac_homography(&points, &folded, points.len());
        let sides: std::collections::BTreeSet<bool> = points
            .iter()
            .zip(&inliers)
            .filter(|(_, &inlier)| inlier)
            .map(|(p, _)| p.0 > 300.5)
            .collect();
        assert_eq!(sides.len(), 1);
    }
}
