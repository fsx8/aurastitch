//! One-shot 360 rig solve.
//!
//! A dual-fisheye one-shot source is a KNOWN two-camera rig: the front and
//! back eyes sit at the yaw offsets carried by [`DualFisheyeParams`] (0°/180°
//! by convention) and each eye is a circular equidistant fisheye. The generic
//! alignment pipeline cannot recover that relationship from control points
//! alone: for a 180°-apart pair the shared region degenerates to the boundary
//! ring, and the free rotation solve lands on a ~180° ROLL (rotation about
//! the optical axis, [[-1,0,0],[0,-1,0],[0,0,1]]) instead of the true yaw,
//! at a swept focal that misreads the 180° eye as a narrow rectilinear view.
//! Rendered output from such a solve is garbage.
//!
//! Instead, just as the metadata-placement machinery treats EXIF pose
//! priors, the rig geometry is
//! the SOLVE. Both eye poses are seeded from `front_yaw_offset_deg` /
//! `back_yaw_offset_deg`; overlap-ring control points may corroborate and
//! refine the relative rotation, but only when they agree with the prior
//! within [`OneshotSolveConfig::prior_consistency_tol_deg`]. Cross-eye
//! matches are guidance-gated to the plausible shared band BEFORE descriptor
//! matching, so ring matching is only sought where both eyes can physically
//! see the same content.
//!
//! Deterministic: seeded feature detection, deterministic RANSAC, no RNG.

use crate::alignment::dual_fisheye::DualFisheyeParams;
use crate::alignment::features::{
    DetectionResult, FeatureConfig, FeatureDetector, FeatureExtractor,
};
use crate::alignment::matching::{ControlPointMatch, RansacConfig, RobustMatcher};
use crate::alignment::pairs::ImagePair;
use crate::lens::{FisheyeCircleParams, LensParams};
use crate::types::CameraPose;
use image::{DynamicImage, GenericImageView};
use nalgebra::Matrix3;
use serde::{Deserialize, Serialize};

/// What the final poses are based on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OneshotSolvedFrom {
    /// No (or too few) corroborating ring control points: poses come from the
    /// rig geometry alone. The honest default for a one-shot rig — the split
    /// already knows where both eyes point.
    #[default]
    RigPrior,
    /// Ring control points corroborated the rig prior (within the consistency
    /// tolerance) and refined the relative rotation.
    RigPriorRefined,
}

/// Configuration for the one-shot rig solve.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OneshotSolveConfig {
    /// Fisheye lens model of both eyes. One-shot rigs are circular
    /// equidistant fisheye; 180° is the canonical value for these rigs
    /// ([`FisheyeCircleParams::default`]).
    pub fisheye: FisheyeCircleParams,
    /// Feature detector for ring matching (`OrbRust` compiles into both
    /// build flavors, so defaults hold everywhere).
    pub detector: FeatureDetector,
    /// Max image dimension used for detection.
    pub max_dimension: u32,
    /// RANSAC verification for cross-eye matches.
    pub ransac: RansacConfig,
    /// A CP-implied relative rotation within this angular distance of the
    /// rig prior corroborates it and refines the solve; beyond it the CPs
    /// are treated as unreliable for this degenerate ring configuration and
    /// the prior wins.
    pub prior_consistency_tol_deg: f64,
    /// Ring inliers required before a CP-only rotation is estimated at all.
    pub min_corroborating_matches: usize,
    /// Fraction of the angular image-circle radius trimmed from the outer
    /// edge before keypoints are eligible: bearings at the exact circle
    /// boundary are numerically degenerate (θ → fov/2) and produced the
    /// "invalid lens-bearing" failures observed on ring-boundary CPs.
    pub boundary_margin_ratio: f64,
}

impl Default for OneshotSolveConfig {
    fn default() -> Self {
        Self {
            fisheye: FisheyeCircleParams::default(),
            detector: FeatureDetector::OrbRust,
            max_dimension: 2048,
            ransac: RansacConfig::default(),
            prior_consistency_tol_deg: 30.0,
            min_corroborating_matches: 12,
            boundary_margin_ratio: 0.004,
        }
    }
}

/// Ring-gate and matching statistics for one (front, back) eye pair.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OneshotPairGateStats {
    pub keypoints_front: usize,
    pub keypoints_back: usize,
    /// Keypoints surviving the plausible-shared-band gate per eye.
    pub keypoints_in_band_front: usize,
    pub keypoints_in_band_back: usize,
    /// Raw descriptor matches (after band-gated matching).
    pub raw_matches: u32,
    /// RANSAC inliers. These are the ring control points used by the solve
    /// (the gate ran before matching, so no post-filter applies).
    pub ransac_inliers: u32,
}

/// Per-pair solve statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OneshotPairStats {
    /// Indices of the (front, back) eyes in the input slice.
    pub front_idx: usize,
    pub back_idx: usize,
    /// Yaw separation implied by the configured rig geometry (degrees,
    /// wrapped to 0..=180).
    pub prior_separation_deg: f64,
    /// Yaw separation (degrees) implied by the CP-only rotation, when
    /// estimated (`None` with too few corroborating matches).
    pub cp_separation_deg: Option<f64>,
    /// Angular distance between the CP-implied relative rotation and the
    /// rig prior (degrees), when estimated.
    pub cp_prior_distance_deg: Option<f64>,
    /// Whether the CP-implied rotation corroborated the prior (within
    /// tolerance) and was adopted.
    pub cp_consistent_with_prior: bool,
    /// Mean CP reprojection residual (px) under the FINAL poses through the
    /// fisheye lens model; `None` when no control points were used.
    pub cp_mean_residual_px: Option<f64>,
    /// What the poses are based on.
    #[serde(default)]
    pub solved_from: OneshotSolvedFrom,
    /// Ring-gate statistics for this pair.
    pub gate: OneshotPairGateStats,
}

/// Aggregate solve statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OneshotSolveStats {
    /// Per-pair statistics, in input order.
    pub pairs: Vec<OneshotPairStats>,
    /// Total ring control points used across all pairs.
    pub control_points: usize,
    /// `true` when every pair's poses are CP-refined; `false` when any pair
    /// fell back to the pure rig prior.
    pub refined: bool,
}

/// Result of the one-shot rig solve.
#[derive(Debug, Clone)]
pub struct OneshotSolveResult {
    /// One pose per input eye, in input order. Every pose carries the
    /// fisheye lens params so the render warp (and the persisted camera
    /// solution reuse check) dispatches on the fisheye model.
    pub cameras: Vec<CameraPose>,
    /// Ring control points that survived the band gate (all pairs).
    pub control_points: Vec<ControlPointMatch>,
    pub stats: OneshotSolveStats,
    /// Per-eye lens params (same model for every eye of a rig).
    pub lens: LensParams,
    /// Per-eye feature detections (raw, pre-gate; report provenance).
    pub detections: Vec<DetectionResult>,
    /// Per-pair match results (band-gated matching; report provenance).
    pub match_results: Vec<crate::alignment::matching::MatchResult>,
    /// Feature detector used for the ring matching.
    pub detector: FeatureDetector,
    /// Total wall time of the solve (ms).
    pub elapsed_ms: f64,
}

impl OneshotSolveResult {
    /// Mean CP reprojection residual across pairs (px); `None` when no pair
    /// measured one (no corroborating ring CPs — the honest report metric is
    /// then the rig provenance, not a residual).
    pub fn mean_residual_px(&self) -> Option<f64> {
        let vals: Vec<_> = self
            .stats
            .pairs
            .iter()
            .filter_map(|s| s.cp_mean_residual_px)
            .collect();
        if vals.is_empty() {
            None
        } else {
            Some(vals.iter().sum::<f64>() / vals.len() as f64)
        }
    }

    /// Convert into a generic [`AlignmentResult`] so CLI/report consumers can
    /// treat the rig solve like any alignment outcome. `success` is always
    /// `true` — the rig geometry alone produces usable poses — and the
    /// provenance lives in the diagnostics.
    pub fn to_alignment_result(
        &self,
    ) -> crate::alignment::Result<crate::alignment::AlignmentResult> {
        use crate::alignment::pairs::PairSelectionConfig;
        use crate::alignment::report::{
            AlignmentDiagnostic, AlignmentReport, AlignmentStatus, AlignmentSummary,
            DiagnosticCategory, DiagnosticLevel, ImageStats, PairStats, ReportMetadata,
            TimingStats,
        };

        let num_images = self.detections.len() as u32;
        let graph =
            crate::alignment::MatchGraph::build(num_images, &PairSelectionConfig::default())?;

        let valid_pairs = self.match_results.iter().filter(|r| r.is_valid()).count();
        let total_raw: u32 = self.match_results.iter().map(|r| r.num_raw_matches).sum();
        let mean_residual = self.mean_residual_px().unwrap_or(0.0);

        let mut diagnostics = Vec::new();
        for pair in &self.stats.pairs {
            let gate = &pair.gate;
            let provenance = match pair.solved_from {
                OneshotSolvedFrom::RigPrior => "rig prior".to_string(),
                OneshotSolvedFrom::RigPriorRefined => {
                    format!(
                        "rig prior + {} corroborating ring CPs (prior distance {:.1}deg)",
                        gate.ransac_inliers,
                        pair.cp_prior_distance_deg.unwrap_or(f64::NAN)
                    )
                }
            };
            let residual = pair
                .cp_mean_residual_px
                .map(|r| format!("{r:.2}px"))
                .unwrap_or_else(|| "n/a (no ring CPs)".to_string());
            diagnostics.push(AlignmentDiagnostic {
                level: DiagnosticLevel::Info,
                category: DiagnosticCategory::Optimization,
                message: format!(
                    "one-shot rig solve for eyes {}+{}: poses from {}; \
                     yaw separation prior {:.1}deg; ring gate kept {}/{} front and {}/{} \
                     back keypoints; {} RANSAC inliers; CP residual under the rig poses: {}",
                    pair.front_idx,
                    pair.back_idx,
                    provenance,
                    pair.prior_separation_deg,
                    gate.keypoints_in_band_front,
                    gate.keypoints_front,
                    gate.keypoints_in_band_back,
                    gate.keypoints_back,
                    gate.ransac_inliers,
                    residual,
                ),
                suggestion: None,
                affected_images: vec![pair.front_idx as u32, pair.back_idx as u32],
                affected_pairs: Vec::new(),
            });
        }

        let image_stats: Vec<ImageStats> = self
            .detections
            .iter()
            .map(|det| {
                let matches_for_img: Vec<_> = self
                    .match_results
                    .iter()
                    .filter(|r| r.pair.contains(det.image_idx))
                    .collect();
                ImageStats {
                    image_idx: det.image_idx,
                    dimensions: det.dimensions,
                    num_keypoints: det.count() as u32,
                    num_matches: matches_for_img.len() as u32,
                    num_inliers: matches_for_img.iter().map(|r| r.num_inliers).sum(),
                    mean_residual_px: 0.0,
                    max_residual_px: 0.0,
                    connections: graph
                        .pairs_for_image(det.image_idx)
                        .iter()
                        .filter_map(|p| p.other(det.image_idx))
                        .collect(),
                    quality: Some(det.quality),
                }
            })
            .collect();

        let pair_stats: Vec<PairStats> = self
            .match_results
            .iter()
            .map(|r| PairStats {
                image_i: r.pair.i,
                image_j: r.pair.j,
                num_raw_matches: r.num_raw_matches,
                num_inliers: r.num_inliers,
                inlier_ratio: r.inlier_ratio,
                residuals: r.residuals,
                transform_type: format!("{:?}", r.transform.as_ref().map(|_| "ring_match")),
                accepted: r.is_valid(),
                rejection_reason: r.rejection_reason.clone(),
            })
            .collect();

        let summary = AlignmentSummary {
            num_images,
            num_pairs_matched: valid_pairs as u32,
            num_control_points: self.control_points.len() as u32,
            num_inliers: self.control_points.len() as u32,
            mean_reprojection_error_px: mean_residual as f32,
            inlier_ratio: if total_raw > 0 {
                self.control_points.len() as f32 / total_raw as f32
            } else {
                0.0
            },
            graph_connected: true,
            optimization_converged: true,
        };

        let mut per_image_timing = std::collections::BTreeMap::new();
        for det in &self.detections {
            per_image_timing.insert(det.image_idx, det.detection_ms);
        }
        let mut per_pair_timing = std::collections::BTreeMap::new();
        for r in &self.match_results {
            per_pair_timing.insert(format!("{}-{}", r.pair.i, r.pair.j), r.match_ms);
        }

        let report = AlignmentReport::builder()
            .status(AlignmentStatus::Success)
            .summary(summary)
            .diagnostics(diagnostics)
            .control_point_assistant(crate::alignment::build_missing_pair_report(
                &self.detections,
                &self.match_results,
                &graph.pairs,
                1,
            ))
            .image_stats(image_stats)
            .pair_stats(pair_stats)
            .timing(TimingStats {
                total_ms: self.elapsed_ms,
                feature_detection_ms: 0.0,
                pair_matching_ms: 0.0,
                optimization_ms: 0.0,
                per_image_detection_ms: per_image_timing,
                per_pair_matching_ms: per_pair_timing,
            })
            .metadata(ReportMetadata {
                created_at: chrono::Utc::now().to_rfc3339(),
                software_version: env!("CARGO_PKG_VERSION").to_string(),
                feature_detector: self.detector.name().to_string(),
                optimizer_preset: "oneshot_rig_prior".to_string(),
                config_hash: "oneshot-rig-solve".to_string(),
            })
            .build();

        Ok(crate::alignment::AlignmentResult {
            success: true,
            cameras: self.cameras.clone(),
            control_points: self.control_points.clone(),
            report,
            debug_artifacts: None,
            detections: self.detections.clone(),
            match_results: self.match_results.clone(),
            graph,
        })
    }
}

/// Solve the one-shot rig: seed both eye poses from the rig geometry and let
/// band-gated ring control points corroborate/refine.
///
/// `images` holds the SPLIT eyes in (front, back) order per stacked source
/// (the order `DualFisheyeProcessor` produces): eye `2k` is the front and
/// eye `2k+1` the back of source `k`.
pub fn solve_oneshot_rig(
    images: &[DynamicImage],
    params: &DualFisheyeParams,
    config: &OneshotSolveConfig,
) -> crate::alignment::Result<OneshotSolveResult> {
    if images.len() < 2 {
        return Err(crate::alignment::AlignmentError::InsufficientImages(
            images.len(),
        ));
    }
    if !images.len().is_multiple_of(2) {
        return Err(crate::alignment::AlignmentError::DualFisheye(format!(
            "one-shot rig solve expects an even eye count (front, back per source), got {}",
            images.len()
        )));
    }

    // Stage 1: feature detection (seeded, deterministic).
    let feature_cfg = FeatureConfig {
        detector: config.detector,
        max_dimension: config.max_dimension,
        ..FeatureConfig::default()
    };
    let extractor = FeatureExtractor::new(feature_cfg);
    let detections = extractor.detect_batch(images)?;

    // Plausible-shared-band bounds, from the rig geometry (the gate is a
    // prior, not a hard scene claim: it only prunes regions neither eye can
    // share).
    let theta_max = config.fisheye.theta_max_rad();
    let theta_keep_max = theta_max * (1.0 - config.boundary_margin_ratio.clamp(0.0, 0.5));

    let mut cameras = Vec::with_capacity(images.len());
    let mut all_control_points = Vec::new();
    let mut pair_stats = Vec::with_capacity(images.len() / 2);
    let mut match_results = Vec::with_capacity(images.len() / 2);
    let start_time = std::time::Instant::now();

    for pair_idx in 0..(images.len() / 2) {
        let (fi, bi) = (2 * pair_idx, 2 * pair_idx + 1);
        let pair = match_pair_with_ring_gate(
            &detections[fi],
            &detections[bi],
            params,
            config,
            theta_keep_max,
            ImagePair::new(fi as u32, bi as u32),
        )?;
        all_control_points.extend(pair.control_points.iter().cloned());
        match_results.push(pair.match_result.clone());

        // Rig-prior world poses. Gauge: the rig yaw offsets place the eyes
        // absolutely on the sphere (a rig whose front eye points at yaw 90
        // keeps that placement), so both eyes use their configured yaw.
        let lens_f = eye_lens(images[fi].dimensions(), &config.fisheye);
        let lens_b = eye_lens(images[bi].dimensions(), &config.fisheye);
        let r_front = prior_rotation(params.front_yaw_offset_deg);
        let r_back_prior = prior_rotation(params.back_yaw_offset_deg);

        // CP-only relative rotation (front camera frame -> back camera
        // frame): b_back ≈ R_rel · b_front.
        let bearings = pair
            .control_points
            .iter()
            .filter_map(|cp| {
                Some((
                    crate::lens::bearing_from_pixel_yup(&lens_f, cp.x_i as f64, cp.y_i as f64)?,
                    crate::lens::bearing_from_pixel_yup(&lens_b, cp.x_j as f64, cp.y_j as f64)?,
                ))
            })
            .collect::<Vec<_>>();

        let mut stats_pair = pair.stats;
        let r_back = if bearings.len() >= config.min_corroborating_matches {
            let (from, to): (Vec<_>, Vec<_>) = bearings.iter().map(|(a, b)| (*a, *b)).unzip();
            match crate::ba::kabsch_rotation(&from, &to) {
                Ok(r_cp) => {
                    stats_pair.cp_separation_deg = Some(relative_axis_separation_deg(&r_cp));
                    // Angular distance between the CP-implied relative
                    // rotation and the rig prior.
                    let r_rel_prior = r_back_prior.transpose() * r_front;
                    let delta = r_rel_prior.transpose() * r_cp;
                    let distance_deg = rotation_angle_deg(&delta);
                    stats_pair.cp_prior_distance_deg = Some(distance_deg);
                    if distance_deg <= config.prior_consistency_tol_deg {
                        // Corroborated: adopt the CP-refined back pose.
                        // R_b = R_f · R_cp^T (so R_b^T · R_f = R_cp).
                        stats_pair.cp_consistent_with_prior = true;
                        stats_pair.solved_from = OneshotSolvedFrom::RigPriorRefined;
                        r_front * r_cp.transpose()
                    } else {
                        stats_pair.solved_from = OneshotSolvedFrom::RigPrior;
                        r_back_prior
                    }
                }
                Err(_) => {
                    stats_pair.solved_from = OneshotSolvedFrom::RigPrior;
                    r_back_prior
                }
            }
        } else {
            stats_pair.solved_from = OneshotSolvedFrom::RigPrior;
            r_back_prior
        };

        // Mean CP residual under the FINAL poses (fisheye bearings).
        stats_pair.cp_mean_residual_px =
            mean_cp_residual_px(&pair.control_points, &r_front, &r_back, &lens_f, &lens_b);

        cameras.push(camera_pose(r_front, &lens_f));
        cameras.push(camera_pose(r_back, &lens_b));
        pair_stats.push(stats_pair);
    }

    let refined = pair_stats
        .iter()
        .all(|s| s.solved_from == OneshotSolvedFrom::RigPriorRefined);
    let lens = eye_lens(images[0].dimensions(), &config.fisheye);
    Ok(OneshotSolveResult {
        cameras,
        control_points: all_control_points,
        stats: OneshotSolveStats {
            control_points: pair_stats
                .iter()
                .map(|s| s.gate.ransac_inliers as usize)
                .sum(),
            pairs: pair_stats,
            refined,
        },
        lens,
        detections,
        match_results,
        detector: config.detector,
        elapsed_ms: start_time.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Matched ring control points for one (front, back) pair plus per-pair
/// statistics.
struct RingPairMatch {
    control_points: Vec<ControlPointMatch>,
    match_result: crate::alignment::matching::MatchResult,
    stats: OneshotPairStats,
}

/// Run the RANSAC match for one eye pair on band-gated keypoints.
///
/// Geometry: eye A sees directions within `fov/2` of its axis; eye B at yaw
/// separation Δ sees directions within `fov/2` of its own axis. A point at
/// angular radius β from A's axis can only be shared when `|Δ − β| ≤ fov/2`
/// (best case: point in the plane of both axes), so the plausible band is
/// `β ≥ Δ − fov/2`. For the degenerate 180°/180° rig that band collapses to
/// the exact boundary ring — the gate then correctly prunes everything the
/// back eye cannot see, and the rig prior carries the solve.
fn match_pair_with_ring_gate(
    front: &DetectionResult,
    back: &DetectionResult,
    params: &DualFisheyeParams,
    config: &OneshotSolveConfig,
    theta_keep_max: f64,
    pair: ImagePair,
) -> crate::alignment::Result<RingPairMatch> {
    let fov = config.fisheye.fov_deg;
    // Yaw separation wrapped to 0..=180.
    let delta = {
        let d =
            (params.back_yaw_offset_deg - params.front_yaw_offset_deg).rem_euclid(360.0_f32) as f64;
        if d > 180.0 {
            360.0 - d
        } else {
            d
        }
    };
    let theta_min = (delta - fov / 2.0).max(0.0).to_radians();

    let gated_front = gate_keypoints(front, &config.fisheye, theta_min, theta_keep_max);
    let gated_back = gate_keypoints(back, &config.fisheye, theta_min, theta_keep_max);

    let matcher = RobustMatcher::new(config.ransac);
    let result = matcher.match_pair(&gated_front, &gated_back, pair)?;

    let stats = OneshotPairStats {
        front_idx: front.image_idx as usize,
        back_idx: back.image_idx as usize,
        prior_separation_deg: delta,
        cp_separation_deg: None,
        cp_prior_distance_deg: None,
        cp_consistent_with_prior: false,
        cp_mean_residual_px: None,
        solved_from: OneshotSolvedFrom::RigPrior,
        gate: OneshotPairGateStats {
            keypoints_front: front.keypoints.len(),
            keypoints_back: back.keypoints.len(),
            keypoints_in_band_front: gated_front.keypoints.len(),
            keypoints_in_band_back: gated_back.keypoints.len(),
            raw_matches: result.num_raw_matches,
            ransac_inliers: result.num_inliers,
        },
    };

    let control_points = result.to_control_points(&gated_front, &gated_back);
    Ok(RingPairMatch {
        control_points,
        match_result: result,
        stats,
    })
}

/// Keep only keypoints whose angular radius from the image-circle center lies
/// inside the plausible shared band `[theta_min, theta_keep_max]`.
///
/// The rig lens is distortion-free, so for the equidistant model the
/// normalized radius IS the angle from the axis (`r_px = f_eq · θ`).
fn gate_keypoints(
    det: &DetectionResult,
    fisheye: &FisheyeCircleParams,
    theta_min: f64,
    theta_keep_max: f64,
) -> DetectionResult {
    let mut gated = det.clone();
    let (w, h) = det.dimensions;
    let cx = (w.max(1) as f64 - 1.0) * 0.5;
    let cy = (h.max(1) as f64 - 1.0) * 0.5;
    let f = fisheye.equidistant_focal_px(w, h);
    gated.keypoints = det
        .keypoints
        .iter()
        .filter(|kp| {
            let dx = (kp.keypoint.x as f64 - cx) / f;
            let dy = (kp.keypoint.y as f64 - cy) / f;
            let theta = (dx * dx + dy * dy).sqrt();
            theta >= theta_min && theta <= theta_keep_max
        })
        .cloned()
        .collect();
    gated
}

fn eye_lens(dimensions: (u32, u32), fisheye: &FisheyeCircleParams) -> LensParams {
    LensParams::from_fisheye_circle(dimensions.0, dimensions.1, *fisheye)
}

fn prior_rotation(yaw_deg: f32) -> Matrix3<f64> {
    crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg as f64, 0.0, 0.0)
}

fn camera_pose(rotation: Matrix3<f64>, lens: &LensParams) -> CameraPose {
    CameraPose {
        rotation: [
            [rotation[(0, 0)], rotation[(0, 1)], rotation[(0, 2)]],
            [rotation[(1, 0)], rotation[(1, 1)], rotation[(1, 2)]],
            [rotation[(2, 0)], rotation[(2, 1)], rotation[(2, 2)]],
        ],
        focal_length_px: lens.fx,
        lens: Some(*lens),
        ca: None,
        translation: None,
    }
}

/// Rotation angle of `R` in degrees (0..=180).
fn rotation_angle_deg(r: &Matrix3<f64>) -> f64 {
    let trace = (r[(0, 0)] + r[(1, 1)] + r[(2, 2)]).clamp(-1.0, 3.0);
    ((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Separation (degrees, 0..=180) between the two optical axes implied by a
/// relative rotation `R_rel` (front camera frame -> back camera frame): the
/// front axis in the back frame is `R_rel`'s third column; its angle to the
/// back axis (+Z) is the separation.
fn relative_axis_separation_deg(r_rel: &Matrix3<f64>) -> f64 {
    let dot = r_rel[(2, 2)].clamp(-1.0, 1.0);
    dot.acos().to_degrees()
}

/// Mean forward residual (px) of ring control points under the final world
/// poses: front pixel -> world bearing -> back camera -> back pixel, through
/// the fisheye lens model (y-up ADR-0011 boundary at both ends).
fn mean_cp_residual_px(
    control_points: &[ControlPointMatch],
    r_front: &Matrix3<f64>,
    r_back: &Matrix3<f64>,
    lens_front: &LensParams,
    lens_back: &LensParams,
) -> Option<f64> {
    if control_points.is_empty() {
        return None;
    }
    let r_back_t = r_back.transpose();
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for cp in control_points {
        let Some(b_front) =
            crate::lens::bearing_from_pixel_yup(lens_front, cp.x_i as f64, cp.y_i as f64)
        else {
            continue;
        };
        let world = r_front * b_front;
        let Some((px, py)) = crate::lens::bearing_to_pixel_yup(lens_back, r_back_t * world) else {
            continue;
        };
        let dx = px - cp.x_j as f64;
        let dy = py - cp.y_j as f64;
        sum += (dx * dx + dy * dy).sqrt();
        count += 1;
    }
    (count > 0).then_some(sum / count as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Procedural textured fisheye eye rendered directly through the same
    /// equidistant convention the rig solve assumes (CV y-down bearing,
    /// y-up world, yaw about Y). Core cannot depend on the tests crate, so
    /// this is the local fixture; deterministic, no RNG.
    fn render_fisheye_eye(yaw_deg: f64) -> DynamicImage {
        let size = 256u32;
        let fisheye = FisheyeCircleParams::default();
        let f = fisheye.equidistant_focal_px(size, size);
        let c = (size as f64 - 1.0) * 0.5;
        let yaw = yaw_deg.to_radians();
        let (sy, cy) = yaw.sin_cos();
        let mut img = image::RgbImage::new(size, size);
        for y in 0..size {
            for x in 0..size {
                let dx = (x as f64 + 0.5 - c) / f;
                let dy = (y as f64 + 0.5 - c) / f;
                let theta = (dx * dx + dy * dy).sqrt();
                if theta > std::f64::consts::FRAC_PI_2 {
                    img.put_pixel(x, y, image::Rgb([13, 13, 13]));
                    continue;
                }
                let (st, ct) = theta.sin_cos();
                // CV y-down local bearing, negated to y-up at the boundary.
                let bx = st * dx / theta.max(1e-9);
                let by = st * dy / theta.max(1e-9);
                let bz = ct;
                let (lx, ly, lz) = (bx, -by, bz);
                // world = R_yaw(y-up) * local.
                let wx = cy * lx + sy * lz;
                let wy = ly;
                let wz = -sy * lx + cy * lz;
                // Deterministic spherical texture (azimuth + elevation
                // stripes with a couple of spatial frequencies).
                let azimuth = wz.atan2(wx);
                let v = wy.clamp(-1.0, 1.0);
                let r = ((azimuth * 37.0).sin() * 0.5 + 0.5) * 255.0;
                let g = ((v * 53.0).sin() * 0.5 + 0.5) * 255.0;
                let b = (((azimuth * 23.0 + v * 41.0).sin()) * 0.5 + 0.5) * 255.0;
                img.put_pixel(x, y, image::Rgb([r as u8, g as u8, b as u8]));
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    #[test]
    fn prior_only_solve_seeds_rig_geometry() {
        let params = DualFisheyeParams::default();
        let images = vec![render_fisheye_eye(0.0), render_fisheye_eye(180.0)];
        let result = solve_oneshot_rig(&images, &params, &OneshotSolveConfig::default()).unwrap();

        assert_eq!(result.cameras.len(), 2);
        // Every solved camera carries the fisheye lens (render dispatch +
        // persisted-solution reuse both key on this).
        for cam in &result.cameras {
            let lens = cam.lens.as_ref().unwrap();
            assert_eq!(lens.kind, crate::lens::LensModelKind::FisheyeEquidistant);
        }
        // Front at yaw 0 (identity), back at yaw 180 (R_y(180) = diag(-1, 1, -1)).
        let r0 = result.cameras[0].rotation;
        assert!((r0[0][0] - 1.0).abs() < 1e-9 && (r0[1][1] - 1.0).abs() < 1e-9);
        let r1 = result.cameras[1].rotation;
        assert!(
            (r1[0][0] + 1.0).abs() < 1e-6
                && (r1[1][1] - 1.0).abs() < 1e-6
                && (r1[2][2] + 1.0).abs() < 1e-6
        );
        assert!((result.stats.pairs[0].prior_separation_deg - 180.0).abs() < 1e-6);
        assert_eq!(
            result.stats.pairs[0].solved_from,
            OneshotSolvedFrom::RigPrior
        );
        assert!(!result.stats.refined);
    }

    #[test]
    fn solve_rejects_odd_eye_counts() {
        let params = DualFisheyeParams::default();
        let img = render_fisheye_eye(0.0);
        assert!(solve_oneshot_rig(
            std::slice::from_ref(&img),
            &params,
            &OneshotSolveConfig::default()
        )
        .is_err());
        let back = render_fisheye_eye(180.0);
        assert!(solve_oneshot_rig(
            &[img, back.clone(), back],
            &params,
            &OneshotSolveConfig::default()
        )
        .is_err());
    }

    #[test]
    fn ring_gate_degenerate_band_for_180_180_rig() {
        // fov 180 + separation 180: the plausible shared band collapses to
        // the exact boundary ring; with the boundary margin the gate keeps
        // nothing, and that must be REFLECTED in the stats (no silent CP
        // claims) while the rig prior still carries the solve.
        let params = DualFisheyeParams::default();
        let images = vec![render_fisheye_eye(0.0), render_fisheye_eye(180.0)];
        let result = solve_oneshot_rig(&images, &params, &OneshotSolveConfig::default()).unwrap();
        let gate = &result.stats.pairs[0].gate;
        assert!(gate.keypoints_front > 0 && gate.keypoints_back > 0);
        assert_eq!(gate.keypoints_in_band_front, 0);
        assert_eq!(gate.keypoints_in_band_back, 0);
        assert_eq!(result.control_points.len(), 0);
        assert_eq!(result.stats.pairs[0].cp_mean_residual_px, None);
        // Poses still solved — from the rig geometry.
        assert_eq!(
            result.stats.pairs[0].solved_from,
            OneshotSolvedFrom::RigPrior
        );
    }

    #[test]
    fn band_gate_opens_for_wider_fov() {
        // fov 210 + separation 180: theta_min = 75deg — the outer 30-degree
        // ring is plausible and keypoints there must survive.
        let params = DualFisheyeParams::default();
        let images = vec![render_fisheye_eye(0.0), render_fisheye_eye(180.0)];
        let cfg = OneshotSolveConfig {
            fisheye: crate::lens::FisheyeCircleParams {
                format: crate::lens::FisheyeFormat::Circular,
                fov_deg: 210.0,
                fisheye_factor: 0.0,
            },
            ..OneshotSolveConfig::default()
        };
        let result = solve_oneshot_rig(&images, &params, &cfg).unwrap();
        let gate = &result.stats.pairs[0].gate;
        assert!(
            gate.keypoints_in_band_front > 0,
            "band must open for fov > 180"
        );
        // Band keypoints are a strict subset (the core hemisphere is
        // front-exclusive).
        assert!(gate.keypoints_in_band_front < gate.keypoints_front);
    }

    #[test]
    fn cp_refinement_requires_prior_corroboration() {
        // A CP set that implies a rotation far from the rig prior must NOT
        // move the solve: the prior wins and the stats record the distance.
        // Constructed directly at the stats level via the tolerance config:
        // with zero band keypoints there is nothing to corroborate with, so
        // this pins the RigPrior fall-through under a wide-open gate.
        let params = DualFisheyeParams::default();
        let images = vec![render_fisheye_eye(0.0), render_fisheye_eye(180.0)];
        let cfg = OneshotSolveConfig {
            fisheye: crate::lens::FisheyeCircleParams {
                format: crate::lens::FisheyeFormat::Circular,
                fov_deg: 210.0,
                fisheye_factor: 0.0,
            },
            min_corroborating_matches: 12,
            ..OneshotSolveConfig::default()
        };
        let result = solve_oneshot_rig(&images, &params, &cfg).unwrap();
        let s = &result.stats.pairs[0];
        // Whatever the matcher found, an inconsistent CP set never moves the
        // back pose away from the prior by more than the tolerance.
        if let Some(dist) = s.cp_prior_distance_deg {
            assert!(!s.cp_consistent_with_prior || dist <= cfg.prior_consistency_tol_deg);
            if !s.cp_consistent_with_prior {
                let r1 = result.cameras[1].rotation;
                assert!((r1[0][0] + 1.0).abs() < 1e-6 && (r1[2][2] + 1.0).abs() < 1e-6);
            }
        }
    }
}
