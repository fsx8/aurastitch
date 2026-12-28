//! Calibration utilities: guardrails + metrics for lens fitting.
//!
//! This module is used by:
//! - the UI calibration wizard
//! - the regression harness (calibration datasets)

use crate::exif::ExifSummary;
use crate::lens::LensParams;
use crate::observations::schema as obs_schema;
use crate::types::{BundleResultV2, CameraPose};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum CalibrationPreset {
    Fast,
    #[default]
    Accurate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationSolveOptions {
    #[serde(default)]
    pub preset: CalibrationPreset,
    /// Minimum number of valid tracks (>= 2 enabled observations).
    #[serde(default = "default_min_tracks")]
    pub min_tracks: u32,
    /// Minimum required min-per-image coverage (0..1).
    #[serde(default = "default_min_coverage")]
    pub min_coverage: f64,
    /// Coverage binning granularity.
    #[serde(default = "default_bins_x")]
    pub bins_x: u32,
    #[serde(default = "default_bins_y")]
    pub bins_y: u32,
    /// Require EXIF focal length consistency when at least 2 values exist.
    #[serde(default = "default_require_exif_consistency")]
    pub require_exif_consistency: bool,
    /// Allowed fractional drift for focal length across inputs (e.g. 0.02 = 2%).
    #[serde(default = "default_exif_focal_tol_frac")]
    pub exif_focal_tol_frac: f64,
}

fn default_min_tracks() -> u32 {
    80
}
fn default_min_coverage() -> f64 {
    0.18
}
fn default_bins_x() -> u32 {
    8
}
fn default_bins_y() -> u32 {
    6
}
fn default_require_exif_consistency() -> bool {
    true
}
fn default_exif_focal_tol_frac() -> f64 {
    0.02
}

impl Default for CalibrationSolveOptions {
    fn default() -> Self {
        Self {
            preset: CalibrationPreset::default(),
            min_tracks: default_min_tracks(),
            min_coverage: default_min_coverage(),
            bins_x: default_bins_x(),
            bins_y: default_bins_y(),
            require_exif_consistency: default_require_exif_consistency(),
            exif_focal_tol_frac: default_exif_focal_tol_frac(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CoverageStats {
    pub bins_x: u32,
    pub bins_y: u32,
    pub by_image: Vec<f64>,
    pub min: f64,
    pub mean: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalibrationWorstTrack {
    pub track_id: u32,
    pub mean_error_px: f64,
    pub max_error_px: f64,
    pub points: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalibrationMetrics {
    pub mean_reprojection_error_px: f64,
    pub rms_reprojection_error_px: f64,
    pub observations: u32,
    pub tracks: u32,
    pub residual_histogram: Vec<u32>,
    pub worst_tracks: Vec<CalibrationWorstTrack>,
    pub coverage: CoverageStats,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationRecommendationStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CalibrationRecommendation {
    pub status: CalibrationRecommendationStatus,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalibrationAnalysis {
    pub metrics: CalibrationMetrics,
    pub recommendation: CalibrationRecommendation,
}

#[derive(Debug, thiserror::Error)]
pub enum CalibrationError {
    #[error("insufficient coverage (min_coverage={min_coverage:.3} required={required_min_coverage:.3})")]
    InsufficientCoverage {
        min_coverage: f64,
        required_min_coverage: f64,
    },
    #[error("insufficient observations (tracks={tracks} required={required_tracks})")]
    InsufficientObservations { tracks: u32, required_tracks: u32 },
    #[error("inconsistent exif focal length (min_mm={min_mm:.3} max_mm={max_mm:.3} tol_frac={tol_frac:.3})")]
    InconsistentExifFocalLength {
        min_mm: f64,
        max_mm: f64,
        tol_frac: f64,
    },
    #[error("inconsistent exif lens model across inputs")]
    InconsistentExifLensModel { a: String, b: String },
}

pub fn preset_to_optimize(preset: CalibrationPreset) -> obs_schema::OptimizeV1 {
    match preset {
        CalibrationPreset::Fast => {
            let mut o = obs_schema::OptimizeV1::fast();
            // For calibration, "fast" means focal-only.
            o.self_calib = "focal".to_string();
            o.self_calib_iters = 6;
            o.optimize_distortion = false;
            o.optimize_principal_point = false;
            o.optimize_shift = false;
            o
        }
        CalibrationPreset::Accurate => {
            let mut o = obs_schema::OptimizeV1::accurate();
            // For calibration, keep poses on but allow focal+dist.
            o.self_calib = "focal+dist".to_string();
            o.self_calib_iters = 18;
            o.optimize_viewpoint = false;
            o
        }
    }
}

pub fn validate_exif_consistency(
    exif: &[Option<ExifSummary>],
    focal_tol_frac: f64,
) -> Result<(), CalibrationError> {
    let mut lens_model: Option<String> = None;
    let mut focal_values = Vec::new();

    for e in exif.iter().filter_map(|x| x.as_ref()) {
        if let Some(lm) = e
            .lens_model
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            if let Some(prev) = lens_model.as_ref() {
                if prev != lm {
                    return Err(CalibrationError::InconsistentExifLensModel {
                        a: prev.clone(),
                        b: lm.to_string(),
                    });
                }
            } else {
                lens_model = Some(lm.to_string());
            }
        }
        if let Some(mm) = e.focal_length_mm {
            if mm.is_finite() && mm > 0.0 {
                focal_values.push(mm);
            }
        }
    }

    if focal_values.len() >= 2 {
        let mut min_mm = focal_values[0];
        let mut max_mm = focal_values[0];
        for v in &focal_values[1..] {
            min_mm = min_mm.min(*v);
            max_mm = max_mm.max(*v);
        }
        let mid = ((min_mm + max_mm) * 0.5).max(1e-9);
        let frac = (max_mm - min_mm).abs() / mid;
        if frac > focal_tol_frac.max(0.0) {
            return Err(CalibrationError::InconsistentExifFocalLength {
                min_mm,
                max_mm,
                tol_frac: focal_tol_frac,
            });
        }
    }

    Ok(())
}

pub fn count_valid_tracks(obs: &obs_schema::ObservationsV2) -> u32 {
    use std::collections::{BTreeMap, BTreeSet};
    let mut by: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for o in &obs.observations {
        if !o.enabled {
            continue;
        }
        by.entry(o.point_idx).or_default().insert(o.image_idx);
    }
    by.values().filter(|s| s.len() >= 2).count() as u32
}

pub fn compute_coverage(
    obs: &obs_schema::ObservationsV2,
    bins_x: u32,
    bins_y: u32,
) -> CoverageStats {
    let bins_x = bins_x.max(1);
    let bins_y = bins_y.max(1);
    let n_images = obs.image_sizes.len();
    let mut grids: Vec<Vec<bool>> = vec![vec![false; (bins_x * bins_y) as usize]; n_images];

    for o in &obs.observations {
        if !o.enabled {
            continue;
        }
        let i = o.image_idx as usize;
        let Some((w, h)) = obs.image_sizes.get(i).copied() else {
            continue;
        };
        if w == 0 || h == 0 {
            continue;
        }
        let nx = (o.x_px / (w as f64)).clamp(0.0, 0.999_999);
        let ny = (o.y_px / (h as f64)).clamp(0.0, 0.999_999);
        let bx = (nx * (bins_x as f64)).floor() as u32;
        let by = (ny * (bins_y as f64)).floor() as u32;
        let bx = bx.min(bins_x - 1);
        let by = by.min(bins_y - 1);
        let idx = (by * bins_x + bx) as usize;
        if let Some(cell) = grids.get_mut(i).and_then(|g| g.get_mut(idx)) {
            *cell = true;
        }
    }

    let total = (bins_x * bins_y) as f64;
    let mut by_image = Vec::with_capacity(n_images);
    for g in grids {
        let covered = g.iter().filter(|x| **x).count() as f64;
        by_image.push(if total > 0.0 { covered / total } else { 0.0 });
    }
    let min = by_image.iter().copied().fold(1.0_f64, |a, b| a.min(b));
    let mean = if by_image.is_empty() {
        0.0
    } else {
        by_image.iter().sum::<f64>() / (by_image.len() as f64)
    };
    CoverageStats {
        bins_x,
        bins_y,
        by_image,
        min,
        mean,
    }
}

pub fn validate_calibration_inputs(
    obs: &obs_schema::ObservationsV2,
    exif: Option<&[Option<ExifSummary>]>,
    opts: &CalibrationSolveOptions,
) -> Result<CoverageStats, CalibrationError> {
    let tracks = count_valid_tracks(obs);
    if tracks < opts.min_tracks {
        return Err(CalibrationError::InsufficientObservations {
            tracks,
            required_tracks: opts.min_tracks,
        });
    }

    if opts.require_exif_consistency {
        if let Some(exif) = exif {
            validate_exif_consistency(exif, opts.exif_focal_tol_frac)?;
        }
    }

    let cov = compute_coverage(obs, opts.bins_x, opts.bins_y);
    if cov.min < opts.min_coverage {
        return Err(CalibrationError::InsufficientCoverage {
            min_coverage: cov.min,
            required_min_coverage: opts.min_coverage,
        });
    }
    Ok(cov)
}

fn lens_params_for_image_from_solution(image_idx: usize, ba: &BundleResultV2) -> LensParams {
    let gid = ba
        .image_lens_group_ids
        .get(image_idx)
        .cloned()
        .unwrap_or_else(|| "lg0".to_string());
    ba.lens_groups
        .iter()
        .find(|g| g.id == gid)
        .map(|g| g.params)
        .unwrap_or_else(|| LensParams::from_image_size_default(1, 1))
}

fn rotations_from_cameras(cameras: &[CameraPose]) -> Vec<nalgebra::Matrix3<f64>> {
    cameras
        .iter()
        .map(|c| crate::ba::rotation_array_to_matrix(&c.rotation))
        .collect()
}

pub fn analyze_solution(
    obs: &obs_schema::ObservationsV2,
    ba: &BundleResultV2,
    cov: CoverageStats,
) -> Result<CalibrationAnalysis, crate::Error> {
    obs.validate_basic()?;

    let rotations = rotations_from_cameras(&ba.cameras);

    // Track -> observations.
    let by_track = {
        let mut by: std::collections::BTreeMap<u32, Vec<&obs_schema::ObservationV1>> =
            std::collections::BTreeMap::new();
        for o in &obs.observations {
            by.entry(o.point_idx).or_default().push(o);
        }
        for v in by.values_mut() {
            v.sort_by(|a, b| {
                (a.image_idx)
                    .cmp(&b.image_idx)
                    .then_with(|| a.x_px.total_cmp(&b.x_px))
                    .then_with(|| a.y_px.total_cmp(&b.y_px))
            });
        }
        by
    };

    let mut track_means: Vec<(u32, f64, f64, u32)> = Vec::new();
    let mut sum_err = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut n_err = 0u32;
    let mut enabled_obs = 0u32;

    for v in by_track.values() {
        for o in v.iter().filter(|o| o.enabled) {
            let _ = o;
            enabled_obs += 1;
        }
    }

    for (track_id, v) in by_track {
        let enabled: Vec<_> = v.into_iter().filter(|o| o.enabled).collect();
        if enabled.len() < 2 {
            continue;
        }
        // Reference: first enabled.
        let ref_o = enabled[0];
        let ref_idx = ref_o.image_idx as usize;
        if ref_idx >= rotations.len() {
            continue;
        }
        let p_ref = lens_params_for_image_from_solution(ref_idx, ba);
        let Some(b0) = crate::lens::bearing_from_pixel(&p_ref, ref_o.x_px, ref_o.y_px) else {
            continue;
        };
        let wdir = rotations[ref_idx] * b0;

        let mut sum = 0.0f64;
        let mut max = 0.0f64;
        let mut n = 0u32;
        for o in enabled {
            let j = o.image_idx as usize;
            if j >= rotations.len() {
                continue;
            }
            let b_pred = rotations[j].transpose() * wdir;
            let p_j = lens_params_for_image_from_solution(j, ba);
            // The dispatching projection owns the behind-camera /
            // image-circle culls (a >180° fisheye sees past z = 0).
            let Some((u, vv)) = crate::lens::project_bearing_to_pixel(&p_j, b_pred) else {
                continue;
            };
            let dx = u - o.x_px;
            let dy = vv - o.y_px;
            let err = (dx * dx + dy * dy).sqrt();
            if err.is_finite() {
                sum += err;
                max = max.max(err);
                sum_err += err;
                sum_sq += err * err;
                n_err += 1;
                n += 1;
            }
        }
        if n > 0 {
            let mean = sum / (n as f64);
            track_means.push((track_id, mean, max, n));
        }
    }

    track_means.sort_by(|a, b| b.1.total_cmp(&a.1));
    let tracks = track_means.len().min(u32::MAX as usize) as u32;

    let mut histogram = vec![0u32; 20]; // 0.5px buckets up to 10px
    for (_id, mean, _max, _n) in &track_means {
        let bucket = (*mean / 0.5).floor() as usize;
        if bucket < histogram.len() {
            histogram[bucket] += 1;
        } else {
            *histogram.last_mut().unwrap() += 1;
        }
    }

    let worst_tracks = track_means
        .iter()
        .take(10)
        .map(|(id, mean, max, n)| CalibrationWorstTrack {
            track_id: *id,
            mean_error_px: *mean,
            max_error_px: *max,
            points: *n,
        })
        .collect::<Vec<_>>();

    let mean_err = if n_err > 0 {
        sum_err / (n_err as f64)
    } else {
        0.0
    };
    let rms = if n_err > 0 {
        (sum_sq / (n_err as f64)).sqrt()
    } else {
        0.0
    };

    let metrics = CalibrationMetrics {
        mean_reprojection_error_px: mean_err,
        rms_reprojection_error_px: rms,
        observations: enabled_obs,
        tracks,
        residual_histogram: histogram,
        worst_tracks,
        coverage: cov.clone(),
    };

    // Recommendation: simple guardrail thresholds.
    let (status, message) = if metrics.mean_reprojection_error_px <= 1.0 && cov.min >= 0.25 {
        (
            CalibrationRecommendationStatus::Pass,
            "Calibration looks good (low residuals, decent coverage).".to_string(),
        )
    } else if metrics.mean_reprojection_error_px <= 2.0 && cov.min >= 0.18 {
        (
            CalibrationRecommendationStatus::Warn,
            "Calibration is usable, but consider adding more overlap/coverage for better stability.".to_string(),
        )
    } else {
        (
            CalibrationRecommendationStatus::Fail,
            "Calibration quality is low (high residuals or weak coverage).".to_string(),
        )
    };

    Ok(CalibrationAnalysis {
        metrics,
        recommendation: CalibrationRecommendation { status, message },
    })
}

fn objective_tracks_fixed_poses(
    obs: &obs_schema::ObservationsV2,
    rotations: &[nalgebra::Matrix3<f64>],
    image_mask: &[bool],
    p: &LensParams,
) -> Result<f64, crate::Error> {
    // A lens whose domain guard rejects a sample must pay for the loss: the
    // objective is a weighted MEAN over surviving samples, so silently
    // skipping p-dependent drops (project_bearing_to_pixel returning None
    // outside the invertible domain) let the coordinate descent REWARD
    // discarding the outer field — it converged to a degenerate solve with a
    // sign-flipped k2 whose invertible preimage covered ~1/3 of the frame.
    // A dropped sample is priced as a 100 px residual — the same order as
    // the folded-mirrored residual the UNGUARDED solve used to absorb (the
    // guard replaced "project folded garbage at large residual" with "skip"),
    // so the descent sees a comparable landscape and the converged point
    // matches the pre-guard solve. Measured alternatives: free skips reward
    // degenerate shedding (k2 sign flip, 1/3-frame preimage); a 1e6 sentinel
    // flattens the descent (strands at fx 527, mean 27 px); 30 px lands near
    // truth but 0.22 px mean outside this fixture's tolerance. The P5 sweep
    // harness additionally re-measures the truth-vs-fold ordering across a
    // drop-price grid (`objective_fixed_poses_diagnostics`) — 100 px keeps
    // the ordering on every sweep fixture.
    objective_tracks_fixed_poses_priced(obs, rotations, image_mask, p, DROPPED_SAMPLE_COST_PX)
}

/// The production drop price for p-dependent sample shedding
/// (`objective_tracks_fixed_poses`); kept a named const so the diagnostics
/// wrapper and the sweep harness can reference the same number.
const DROPPED_SAMPLE_COST_PX: f64 = 100.0;

/// [`objective_tracks_fixed_poses`] with the drop price made explicit (the
/// production path always passes [`DROPPED_SAMPLE_COST_PX`]; the P5 sweep
/// harness uses the parameterized form for its measured-alternatives table).
fn objective_tracks_fixed_poses_priced(
    obs: &obs_schema::ObservationsV2,
    rotations: &[nalgebra::Matrix3<f64>],
    image_mask: &[bool],
    p: &LensParams,
    dropped_sample_cost_px: f64,
) -> Result<f64, crate::Error> {
    let mut sum = 0.0f64;
    let mut wsum = 0.0f64;
    for (w, residual) in residuals_fixed_poses(obs, rotations, image_mask, p) {
        let err = residual.map_or(dropped_sample_cost_px, |[dx, dy]| {
            (dx * dx + dy * dy).sqrt()
        });
        sum += w * huber(err);
        wsum += w;
    }
    Ok(if wsum > 0.0 { sum / wsum } else { 0.0 })
}

/// Residuals beyond this many pixels count linearly.
const HUBER_DELTA: f64 = 3.0;

/// Huber loss of one residual length.
fn huber(r: f64) -> f64 {
    if !(r.is_finite() && r >= 0.0) {
        return 1.0e12;
    }
    if r <= HUBER_DELTA {
        r * r
    } else {
        2.0 * HUBER_DELTA * r - HUBER_DELTA * HUBER_DELTA
    }
}

/// Weight and reprojection residual of every observation after the first one
/// of its track, in an order that does not depend on `p`. `None` marks a
/// sample that left the invertible domain of `p`.
fn residuals_fixed_poses(
    obs: &obs_schema::ObservationsV2,
    rotations: &[nalgebra::Matrix3<f64>],
    image_mask: &[bool],
    p: &LensParams,
) -> Vec<(f64, Option<[f64; 2]>)> {
    let mut by_track: std::collections::BTreeMap<u32, Vec<&obs_schema::ObservationV1>> =
        std::collections::BTreeMap::new();
    for o in &obs.observations {
        let i = o.image_idx as usize;
        if o.enabled && i < rotations.len() && image_mask.get(i).copied().unwrap_or(false) {
            by_track.entry(o.point_idx).or_default().push(o);
        }
    }
    let mut out = Vec::with_capacity(obs.observations.len());
    for (_track_id, mut track) in by_track {
        track.sort_by(|a, b| {
            (a.image_idx)
                .cmp(&b.image_idx)
                .then_with(|| a.x_px.total_cmp(&b.x_px))
                .then_with(|| a.y_px.total_cmp(&b.y_px))
        });
        let (ref_o, others) = (track[0], &track[1..]);
        // Plane assumption: intersect with Z=1.
        let world_pos = crate::lens::bearing_from_pixel(p, ref_o.x_px, ref_o.y_px)
            .map(|b0| rotations[ref_o.image_idx as usize] * b0)
            .filter(|wdir| wdir.z > 1e-9)
            .map(|wdir| wdir * (1.0 / wdir.z));
        for o in others {
            let residual = world_pos.and_then(|world_pos| {
                let b_pred = rotations[o.image_idx as usize].transpose() * world_pos;
                let (u, v) = crate::lens::project_bearing_to_pixel(p, b_pred)?;
                Some([u - o.x_px, v - o.y_px])
            });
            out.push((o.weight.max(1e-6), residual));
        }
    }
    out
}

/// Refines focal length, `k1` and `k2` together (Levenberg-Marquardt).
///
/// The three trade off against each other: along the valley a shorter focal
/// length needs a different curve, so a search that moves the focal length and
/// the curve in turn stops wherever neither helps alone. A step is only taken
/// when it lowers the objective of [`objective_tracks_fixed_poses`].
fn refine_fixed_poses(
    obs: &obs_schema::ObservationsV2,
    rotations: &[nalgebra::Matrix3<f64>],
    image_mask: &[bool],
    clamps: crate::lens::LensClamps,
    start: LensParams,
) -> Result<LensParams, crate::Error> {
    // Curve units per unit of the parameter vector: 1 % of focal length moves
    // the frame edge about as far as 0.01 of `k1`.
    let focal_scale = start.fx.abs().max(1.0);
    let moved = |p: &LensParams, d: &nalgebra::Vector3<f64>| {
        let mut q = *p;
        q.fx = (q.fx + d[0] * focal_scale).max(1.0);
        q.fy = (q.fy + d[0] * focal_scale).max(1.0);
        q.k1 += d[1];
        q.k2 += d[2];
        crate::lens::clamp_lens_params(q, clamps)
    };
    let objective = |p: &LensParams| objective_tracks_fixed_poses(obs, rotations, image_mask, p);

    let mut p = start;
    let mut best = objective(&p)?;
    let mut damping = 1e-3f64;
    for _ in 0..60 {
        let base = residuals_fixed_poses(obs, rotations, image_mask, &p);
        const STEP: f64 = 1e-5;
        let probes: Vec<_> = (0..3)
            .map(|k| {
                let mut d = nalgebra::Vector3::zeros();
                d[k] = STEP;
                let at = |d| residuals_fixed_poses(obs, rotations, image_mask, &moved(&p, &d));
                (at(d), at(-d))
            })
            .collect();
        let mut jtj = nalgebra::Matrix3::<f64>::zeros();
        let mut jtr = nalgebra::Vector3::<f64>::zeros();
        for (i, (w, residual)) in base.iter().enumerate() {
            let Some(r) = residual else { continue };
            // Huber as a weight on the squared residual.
            let len = (r[0] * r[0] + r[1] * r[1]).sqrt();
            let w = w * if len > HUBER_DELTA {
                HUBER_DELTA / len
            } else {
                1.0
            };
            for axis in 0..2 {
                let mut row = nalgebra::Vector3::zeros();
                for (k, (plus, minus)) in probes.iter().enumerate() {
                    if let (Some(a), Some(b)) = (plus[i].1, minus[i].1) {
                        row[k] = (a[axis] - b[axis]) / (2.0 * STEP);
                    }
                }
                jtj += w * row * row.transpose();
                jtr += w * row * r[axis];
            }
        }
        let mut improved = false;
        while damping < 1e9 {
            let mut a = jtj;
            for k in 0..3 {
                a[(k, k)] += damping * jtj[(k, k)].max(1e-12);
            }
            let trial = a.cholesky().map(|c| moved(&p, &-c.solve(&jtr)));
            if let Some(trial) = trial {
                let obj = objective(&trial)?;
                if obj < best {
                    improved = best - obj > 1e-12 * best;
                    (p, best) = (trial, obj);
                    damping = (damping * 0.1).max(1e-9);
                    break;
                }
            }
            damping *= 10.0;
        }
        if !improved {
            break;
        }
    }
    Ok(p)
}

/// Doc-hidden diagnostics hook: evaluate the fixed-poses calibration
/// objective for an arbitrary candidate lens, deriving the rotations and the
/// lens-group mask exactly as [`fit_lens_group_fixed_poses`] does. Used by the
/// `calibration_sweep` harness to
/// verify the objective's ordering properties — truth lens vs converged solve
/// vs degenerate fold candidates, across a drop-price grid — independently of
/// the optimizer. Not a stable SDK surface; `drop_price_px` overrides
/// [`DROPPED_SAMPLE_COST_PX`] for the measured-alternatives table only.
#[doc(hidden)]
pub fn objective_fixed_poses_diagnostics(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
    lens_group_id: &str,
    p: &LensParams,
    drop_price_px: f64,
) -> Result<f64, crate::Error> {
    let mut image_mask = vec![false; obs.image_sizes.len()];
    for (idx, gid) in obs.image_lens_group_ids.iter().enumerate() {
        if gid == lens_group_id {
            image_mask[idx] = true;
        }
    }
    let rotations = rotations_from_cameras(cameras);
    objective_tracks_fixed_poses_priced(obs, &rotations, &image_mask, p, drop_price_px)
}

pub fn fit_lens_group_fixed_poses(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
    lens_group_id: &str,
    preset: CalibrationPreset,
) -> Result<(LensParams, CalibrationAnalysis), anyhow::Error> {
    obs.validate_basic().map_err(anyhow::Error::new)?;
    if cameras.len() != obs.image_sizes.len() {
        return Err(anyhow::Error::new(crate::Error::InvalidControlPoints {
            message: "camera count mismatch".to_string(),
        }));
    }

    let opts = CalibrationSolveOptions {
        preset,
        ..Default::default()
    };
    let cov = validate_calibration_inputs(obs, None, &opts).map_err(anyhow::Error::new)?;

    // Determine which images belong to the lens group being calibrated.
    let mut image_mask = vec![false; obs.image_sizes.len()];
    for (idx, gid) in obs.image_lens_group_ids.iter().enumerate() {
        if gid == lens_group_id {
            image_mask[idx] = true;
        }
    }

    let Some((gw, gh)) = obs
        .image_sizes
        .iter()
        .enumerate()
        .find_map(|(i, sz)| image_mask[i].then_some(*sz))
    else {
        return Err(anyhow::anyhow!(
            "lens group not present in observations: {lens_group_id}"
        ));
    };
    let clamps = crate::lens::LensClamps::from_image_size(gw, gh);

    let rotations = rotations_from_cameras(cameras);
    let p0 = obs
        .lens_groups
        .iter()
        .find(|g| g.id == lens_group_id)
        .map(|g| g.params)
        .unwrap_or_else(|| LensParams::from_image_size_default(gw, gh));

    let mut p = p0;
    p = crate::lens::clamp_lens_params(p, clamps);
    let mut best_obj = objective_tracks_fixed_poses(obs, &rotations, &image_mask, &p)
        .map_err(anyhow::Error::new)?;

    let (max_outer, mut f_step, mut k1_step, mut k2_step) = match preset {
        CalibrationPreset::Fast => (18u32, p.fx.abs().max(1.0) * 0.10, 0.0, 0.0),
        CalibrationPreset::Accurate => (40u32, p.fx.abs().max(1.0) * 0.08, 0.35, 0.20),
    };

    for _ in 0..max_outer {
        let mut improved = false;

        // Focal (linked fx/fy).
        if f_step > 1e-3 {
            for dir in [-1.0, 1.0] {
                let mut trial = p;
                trial.fx = (trial.fx + dir * f_step).max(1.0);
                trial.fy = (trial.fy + dir * f_step).max(1.0);
                trial = crate::lens::clamp_lens_params(trial, clamps);
                let obj = objective_tracks_fixed_poses(obs, &rotations, &image_mask, &trial)
                    .map_err(anyhow::Error::new)?;
                if obj < best_obj {
                    best_obj = obj;
                    p = trial;
                    improved = true;
                }
            }
        }

        // Distortion.
        if preset == CalibrationPreset::Accurate {
            // Joint neighborhood search helps escape coupled k1/k2 minima.
            if k1_step > 1e-5 || k2_step > 1e-5 {
                let dk1s = if k1_step > 1e-5 {
                    [-k1_step, 0.0, k1_step]
                } else {
                    [0.0, 0.0, 0.0]
                };
                let dk2s = if k2_step > 1e-5 {
                    [-k2_step, 0.0, k2_step]
                } else {
                    [0.0, 0.0, 0.0]
                };
                for dk1 in dk1s {
                    for dk2 in dk2s {
                        if dk1 == 0.0 && dk2 == 0.0 {
                            continue;
                        }
                        let mut trial = p;
                        trial.k1 += dk1;
                        trial.k2 += dk2;
                        trial = crate::lens::clamp_lens_params(trial, clamps);
                        let obj =
                            objective_tracks_fixed_poses(obs, &rotations, &image_mask, &trial)
                                .map_err(anyhow::Error::new)?;
                        if obj < best_obj {
                            best_obj = obj;
                            p = trial;
                            improved = true;
                        }
                    }
                }
            }
        }

        if !improved {
            f_step *= 0.5;
            k1_step *= 0.5;
            k2_step *= 0.5;
            if f_step < 1e-3 && k1_step < 1e-4 && k2_step < 1e-4 {
                break;
            }
        }
    }

    if preset == CalibrationPreset::Accurate {
        p = refine_fixed_poses(obs, &rotations, &image_mask, clamps, p)
            .map_err(anyhow::Error::new)?;
    }

    // Build a synthetic BA container to reuse analysis.
    let mut ba = BundleResultV2 {
        version: 2,
        cameras: cameras.to_vec(),
        lens_groups: obs
            .lens_groups
            .iter()
            .map(|g| {
                if g.id == lens_group_id {
                    let mut gg = g.clone();
                    gg.params = p;
                    gg
                } else {
                    g.clone()
                }
            })
            .collect(),
        image_lens_group_ids: obs.image_lens_group_ids.clone(),
        mean_reprojection_error: 0.0,
        median_reprojection_error: 0.0,
        iterations: 0,
        converged: true,
        warnings: Vec::new(),
    };
    // Ensure cameras carry a lens for bearing computations in analysis.
    for (idx, cam) in ba.cameras.iter_mut().enumerate() {
        if idx < image_mask.len() && image_mask[idx] {
            cam.lens = Some(p);
            cam.focal_length_px = p.fx.max(1.0);
        }
    }
    let analysis = analyze_solution(obs, &ba, cov).map_err(anyhow::Error::new)?;
    Ok((p, analysis))
}

pub fn solve_and_analyze(
    obs: &obs_schema::ObservationsV2,
    exif: Option<&[Option<ExifSummary>]>,
    opts: CalibrationSolveOptions,
) -> Result<(BundleResultV2, CalibrationAnalysis), anyhow::Error> {
    // Validate inputs (guardrails).
    let cov = validate_calibration_inputs(obs, exif, &opts).map_err(anyhow::Error::new)?;

    // Solve with preset-derived optimize settings, but keep caller's lens groups and tracks.
    let mut obs2 = obs.clone();
    let mut o = preset_to_optimize(opts.preset);
    // Preserve caller's selection/pose choices; presets mainly control lens degrees of freedom.
    o.optimize_poses = obs.optimize.optimize_poses;
    o.fixed_images = obs.optimize.fixed_images.clone();
    o.optimize_viewpoint = obs.optimize.optimize_viewpoint;
    o.viewpoint_plane_axis = obs.optimize.viewpoint_plane_axis.clone();
    obs2.optimize = o;

    let ba = crate::ba::solve_observations_tracks_v2(&obs2, crate::ba::BaOptions::default())
        .map_err(anyhow::Error::new)?;
    let analysis = analyze_solution(&obs2, &ba, cov).map_err(anyhow::Error::new)?;
    Ok((ba, analysis))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lens::{LensGroup, LensLocks, LensModelKind};
    use crate::observations::schema::{ObservationV1, ObservationsV2};
    use crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg;
    use crate::types::CameraPose;

    #[derive(Clone)]
    struct XorShift64 {
        s: u64,
    }
    impl XorShift64 {
        fn new(seed: u64) -> Self {
            Self { s: seed.max(1) }
        }
        fn next_u64(&mut self) -> u64 {
            let mut x = self.s;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.s = x;
            x
        }
        fn next_f64(&mut self) -> f64 {
            // [0,1)
            let v = self.next_u64() >> 11;
            (v as f64) / ((1u64 << 53) as f64)
        }
        fn range_f64(&mut self, a: f64, b: f64) -> f64 {
            a + (b - a) * self.next_f64()
        }
        fn normalish(&mut self) -> f64 {
            // Poor-man's normal: sum of uniforms - 6.
            let mut s = 0.0;
            for _ in 0..12 {
                s += self.next_f64();
            }
            s - 6.0
        }
    }

    fn mk_cam(r: nalgebra::Matrix3<f64>, lens: LensParams) -> CameraPose {
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: lens.fx,
            lens: Some(lens),
            ca: None,
            translation: None,
        }
    }

    fn gen_synthetic_obs(
        seed: u64,
        w: u32,
        h: u32,
        yaws: &[f64],
        truth: LensParams,
        initial: LensParams,
        noise_px: f64,
    ) -> ObservationsV2 {
        let mut rng = XorShift64::new(seed);
        let mut initial_cameras = Vec::new();
        for &yaw in yaws {
            let r = rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0);
            initial_cameras.push(mk_cam(r, initial));
        }
        let lens_groups = vec![LensGroup {
            id: "g0".to_string(),
            kind: LensModelKind::PinholeRadtan,
            params: initial,
            locks: LensLocks::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }];
        let image_lens_group_ids = yaws.iter().map(|_| "g0".to_string()).collect::<Vec<_>>();

        let rotations: Vec<_> = yaws
            .iter()
            .map(|&yaw| rotation_matrix_from_yaw_pitch_roll_deg(yaw, 0.0, 0.0))
            .collect();

        let mut observations = Vec::new();
        let mut track_id = 0u32;

        // Build tracks by sampling pixels in a reference image to ensure frame coverage.
        let ref_idx = (yaws.len() / 2).min(yaws.len().saturating_sub(1));
        let r_ref = rotations[ref_idx];
        for _ in 0..1000 {
            // Sample across the whole frame.
            let u = rng.range_f64(10.0, (w as f64 - 11.0).max(11.0));
            let v = rng.range_f64(10.0, (h as f64 - 11.0).max(11.0));
            let Some(b_ref) = crate::lens::bearing_from_pixel(&truth, u, v) else {
                continue;
            };
            let wdir = r_ref * b_ref;
            // Match the BA plane assumption: points lie on the Z=1 plane.
            if wdir.z.abs() <= 1e-9 {
                continue;
            }
            let world_pos = wdir * (1.0 / wdir.z);
            let mut obs_this = Vec::new();
            for (i, r_cam) in rotations.iter().enumerate() {
                let b = r_cam.transpose() * world_pos;
                if b.z <= 1e-9 {
                    continue;
                }
                let Some((pu, pv)) = crate::lens::project_bearing_to_pixel(&truth, b) else {
                    continue;
                };
                if pu < 5.0 || pv < 5.0 || pu > (w as f64 - 6.0) || pv > (h as f64 - 6.0) {
                    continue;
                }
                let nu = pu + rng.normalish() * noise_px;
                let nv = pv + rng.normalish() * noise_px;
                obs_this.push(ObservationV1 {
                    image_idx: i as u32,
                    point_idx: track_id,
                    x_px: nu,
                    y_px: nv,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
            }
            if obs_this.len() >= 2 {
                observations.extend(obs_this);
                track_id += 1;
            }
            if track_id >= 240 {
                break;
            }
        }

        ObservationsV2 {
            version: 2,
            observations,
            image_sizes: yaws.iter().map(|_| (w, h)).collect(),
            initial_cameras,
            lens_groups,
            image_lens_group_ids,
            optimize: obs_schema::OptimizeV1 {
                optimize_poses: false,
                fixed_images: vec![],
                optimize_lens: true,
                optimize_distortion: true,
                optimize_principal_point: false,
                optimize_shift: false,
                optimize_viewpoint: false,
                viewpoint_plane_axis: "z".to_string(),
                robust_loss: "huber".to_string(),
                lens_regularization: Default::default(),
                self_calib: "focal+dist".to_string(),
                self_calib_iters: 18,
                optimize_rolling_shutter: false,
                viewpoint_modes: Default::default(),
            },
            viewpoint_images: vec![],
            rig: None,
        }
    }

    #[test]
    fn synthetic_wide_calibration_recovers_close_params() {
        let w = 1600;
        let h = 1200;
        let truth = LensParams {
            fx: 1100.0,
            fy: 1100.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: -0.15,
            k2: 0.03,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let initial = LensParams {
            fx: truth.fx * 0.85,
            fy: truth.fy * 0.85,
            cx: truth.cx,
            cy: truth.cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let yaws = [-40.0, -20.0, 0.0, 20.0, 40.0];
        let obs = gen_synthetic_obs(1, w, h, &yaws, truth, initial, 0.15);

        // Baseline error without calibration.
        let mut obs0 = obs.clone();
        obs0.optimize.optimize_lens = false;
        obs0.optimize.optimize_distortion = false;
        obs0.optimize.self_calib = "off".to_string();
        let ba0 = crate::ba::solve_observations_tracks_v2(&obs0, crate::ba::BaOptions::default())
            .unwrap();

        let (ba, analysis) = solve_and_analyze(
            &obs,
            None,
            CalibrationSolveOptions {
                preset: CalibrationPreset::Accurate,
                min_tracks: 120,
                min_coverage: 0.10,
                ..Default::default()
            },
        )
        .unwrap();

        let p = ba.lens_groups[0].params;
        assert!(p.fx.is_finite() && p.fx > 0.0);
        assert!(analysis.metrics.mean_reprojection_error_px.is_finite());
        assert!(analysis.metrics.mean_reprojection_error_px < ba0.mean_reprojection_error);
    }

    #[test]
    fn synthetic_strong_distortion_calibration_converges() {
        let w = 1400;
        let h = 1050;
        let truth = LensParams {
            fx: 700.0,
            fy: 700.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: -0.55,
            k2: 0.18,
            k3: -0.05,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let initial = LensParams {
            fx: truth.fx * 1.15,
            fy: truth.fy * 1.15,
            cx: truth.cx,
            cy: truth.cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let yaws = [-50.0, -25.0, 0.0, 25.0, 50.0];
        let obs = gen_synthetic_obs(2, w, h, &yaws, truth, initial, 0.20);

        let mut obs0 = obs.clone();
        obs0.optimize.optimize_lens = false;
        obs0.optimize.optimize_distortion = false;
        obs0.optimize.self_calib = "off".to_string();
        let ba0 = crate::ba::solve_observations_tracks_v2(&obs0, crate::ba::BaOptions::default())
            .unwrap();

        let (ba, analysis) = solve_and_analyze(
            &obs,
            None,
            CalibrationSolveOptions {
                preset: CalibrationPreset::Accurate,
                min_tracks: 100,
                min_coverage: 0.08,
                ..Default::default()
            },
        )
        .unwrap();
        let p = ba.lens_groups[0].params;
        assert!(p.fx.is_finite() && p.fx > 0.0);
        println!(
            "[cal-debug] analysis={:.4} ba0={:.4} recovered fx={:.1} (truth 700, k1 {:.3})",
            analysis.metrics.mean_reprojection_error_px, ba0.mean_reprojection_error, p.fx, p.k1
        );
        assert!(analysis.metrics.mean_reprojection_error_px < ba0.mean_reprojection_error);
    }

    #[test]
    fn synthetic_dataset_error_is_sensitive_to_distortion() {
        let w = 1200;
        let h = 900;
        let truth = LensParams {
            fx: 650.0,
            fy: 650.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: -0.45,
            k2: 0.12,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let initial = LensParams {
            fx: truth.fx,
            fy: truth.fy,
            cx: truth.cx,
            cy: truth.cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let yaws = [-40.0, -20.0, 0.0, 20.0, 40.0];
        let mut obs = gen_synthetic_obs(7, w, h, &yaws, truth, initial, 0.0);

        // Evaluate mean error with correct lens.
        obs.lens_groups[0].params = truth;
        obs.optimize.optimize_lens = false;
        obs.optimize.optimize_distortion = false;
        obs.optimize.self_calib = "off".to_string();
        let ba_truth =
            crate::ba::solve_observations_tracks_v2(&obs, crate::ba::BaOptions::default()).unwrap();

        // Evaluate mean error with zero distortion.
        obs.lens_groups[0].params = initial;
        let ba_zero =
            crate::ba::solve_observations_tracks_v2(&obs, crate::ba::BaOptions::default()).unwrap();

        assert!(
            ba_truth.mean_reprojection_error < ba_zero.mean_reprojection_error,
            "expected truth error < zero error ({} vs {})",
            ba_truth.mean_reprojection_error,
            ba_zero.mean_reprojection_error
        );
    }

    #[test]
    fn fixed_pose_fitter_recovers_wide_like_params() {
        let w = 1600;
        let h = 1200;
        let truth = LensParams {
            fx: 1100.0,
            fy: 1100.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: -0.12,
            k2: 0.03,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let initial = LensParams {
            fx: 935.0,
            fy: 935.0,
            cx: truth.cx,
            cy: truth.cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let yaws = [-45.0, -22.5, 0.0, 22.5, 45.0];
        let obs = gen_synthetic_obs(101, w, h, &yaws, truth, initial, 0.15);
        let cams = obs.initial_cameras.clone();
        let (p, analysis) =
            fit_lens_group_fixed_poses(&obs, &cams, "g0", CalibrationPreset::Accurate).unwrap();
        assert!((p.fx - truth.fx).abs() < 3.0, "{p:?}");
        assert!((p.k1 - truth.k1).abs() < 0.005, "{p:?}");
        assert!((p.k2 - truth.k2).abs() < 0.005, "{p:?}");
        assert!(analysis.metrics.mean_reprojection_error_px < 0.5);
    }

    #[test]
    fn validate_rejects_low_track_count() {
        let mut obs = gen_synthetic_obs(
            3,
            800,
            600,
            &[-10.0, 10.0],
            LensParams::from_image_size_default(800, 600),
            LensParams::from_image_size_default(800, 600),
            0.0,
        );
        // Drop most observations.
        obs.observations.truncate(2);
        let e = validate_calibration_inputs(&obs, None, &CalibrationSolveOptions::default())
            .unwrap_err();
        assert!(matches!(
            e,
            CalibrationError::InsufficientObservations { .. }
        ));
    }

    #[test]
    fn validate_rejects_insufficient_coverage() {
        let w = 1000;
        let h = 800;
        let truth = LensParams::from_image_size_default(w, h);
        let initial = LensParams::from_image_size_default(w, h);
        let mut obs = gen_synthetic_obs(4, w, h, &[-5.0, 5.0, 15.0], truth, initial, 0.0);
        // Collapse all points near center.
        for o in &mut obs.observations {
            o.x_px = (w as f64 - 1.0) * 0.5 + 2.0;
            o.y_px = (h as f64 - 1.0) * 0.5 + 2.0;
        }
        let opts = CalibrationSolveOptions {
            min_tracks: 20,
            min_coverage: 0.25,
            ..Default::default()
        };
        let e = validate_calibration_inputs(&obs, None, &opts).unwrap_err();
        assert!(matches!(e, CalibrationError::InsufficientCoverage { .. }));
    }

    #[test]
    fn validate_rejects_inconsistent_exif_focal_length() {
        let exif = vec![
            Some(ExifSummary {
                has_exif: true,
                focal_length_mm: Some(20.0),
                ..Default::default()
            }),
            Some(ExifSummary {
                has_exif: true,
                focal_length_mm: Some(25.0),
                ..Default::default()
            }),
        ];
        let e = validate_exif_consistency(&exif, 0.02).unwrap_err();
        assert!(matches!(
            e,
            CalibrationError::InconsistentExifFocalLength { .. }
        ));
    }

    // ------------------------------------------------------------------
    // Calibration-objective stress: the
    // fixed-poses objective must not reward p-dependent sample shedding.
    // The guard prices a dropped sample at 100 px
    // (`objective_tracks_fixed_poses`); these tests pin the objective
    // ORDERING directly against a degenerate fold candidate and the truth
    // lens, independently of the optimizer.
    // ------------------------------------------------------------------

    /// Evaluate the fixed-poses objective for a candidate lens on `obs`
    /// (rotations fixed at the initial cameras, as in the fitter).
    fn objective_at(obs: &ObservationsV2, p: LensParams) -> f64 {
        let image_mask = vec![true; obs.image_sizes.len()];
        let rotations = rotations_from_cameras(&obs.initial_cameras);
        objective_tracks_fixed_poses(obs, &rotations, &image_mask, &p).expect("objective evaluates")
    }

    /// A lens that FOLDS part of the frame must not be preferred: with
    /// truth k1 = -0.45 / k2 = +0.15, the sign-flipped k2 = -0.2 candidate
    /// folds past r ~ 0.73 normalized (its invertible preimage covers about
    /// a third of the frame — the degenerate-solve shape) and must
    /// price strictly worse than the truth lens, which fits at noise level.
    #[test]
    fn objective_prefers_truth_over_folding_candidate() {
        let w = 1600;
        let h = 1200;
        let truth = LensParams {
            fx: 1100.0,
            fy: 1100.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: -0.45,
            k2: 0.15,
            ..LensParams::from_image_size_default(1, 1)
        };
        let initial = LensParams {
            fx: 935.0,
            fy: 935.0,
            cx: truth.cx,
            cy: truth.cy,
            k1: 0.0,
            k2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let yaws = [-45.0, -22.5, 0.0, 22.5, 45.0];
        let obs = gen_synthetic_obs(101, w, h, &yaws, truth, initial, 0.15);
        let obj_truth = objective_at(&obs, truth);

        // Degenerate fold candidates (k2 sign-flipped at increasing depth).
        // k2 = -0.2: monotone-domain fold at r ~ 0.73, distorted landing
        // ~0.51 normalized -> preimage ~1/3 of the frame.
        for k2_bad in [-0.2, -0.1, -0.05] {
            let degenerate = LensParams {
                k2: k2_bad,
                ..truth
            };
            let obj_deg = objective_at(&obs, degenerate);
            assert!(
                obj_deg > obj_truth,
                "objective must prefer truth over the folding candidate \
                 (k2={k2_bad}): obj(degenerate)={obj_deg:.4} <= obj(truth)={obj_truth:.4}"
            );
        }
        // The truth lens itself fits at noise level (sub-px objective mean).
        assert!(
            obj_truth < 1.0,
            "truth lens should fit near the noise floor, got {obj_truth:.4}"
        );
    }

    /// Zero-noise truth-identifiability: with exact observations the truth
    /// lens reaches a ~zero objective and ANY perturbation — including the
    /// folding candidates and the previous free-shed family — must price
    /// strictly higher. Pins that the objective has no plateau that rewards
    /// leaving the truth.
    #[test]
    fn objective_truth_is_unique_minimum_without_noise() {
        let w = 1600;
        let h = 1200;
        let truth = LensParams {
            fx: 1100.0,
            fy: 1100.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: -0.28,
            k2: 0.07,
            ..LensParams::from_image_size_default(1, 1)
        };
        let initial = LensParams {
            fx: 935.0,
            fy: 935.0,
            cx: truth.cx,
            cy: truth.cy,
            k1: 0.0,
            k2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        };
        let yaws = [-45.0, -22.5, 0.0, 22.5, 45.0];
        let obs = gen_synthetic_obs(202, w, h, &yaws, truth, initial, 0.0);
        let obj_truth = objective_at(&obs, truth);
        assert!(
            obj_truth < 1e-6,
            "exact observations must fit the truth lens to ~0, got {obj_truth:.6}"
        );
        for (dk1, dk2) in [
            (0.05, 0.0),
            (-0.05, 0.0),
            (0.0, 0.05),
            (0.0, -0.05),
            (-0.28, -0.07),
        ] {
            let perturbed = LensParams {
                k1: truth.k1 + dk1,
                k2: truth.k2 + dk2,
                ..truth
            };
            let obj = objective_at(&obs, perturbed);
            assert!(
                obj > obj_truth,
                "perturbed lens (dk1={dk1}, dk2={dk2}) must price above the exact \
                 truth: {obj:.6} <= {obj_truth:.6}"
            );
        }
    }

    /// Starting 15% short on focal length and without distortion, the fit must
    /// end at the lens the samples were made with. A search that moves focal
    /// length and curve in turn stopped far away on these four (for the first
    /// at fx 1067, k1 -0.17, k2 -0.025 and an objective of 39 against 0.09).
    #[test]
    fn fit_reaches_the_true_lens_from_a_short_focal_length() {
        let w = 1600;
        let h = 1200;
        type Fixture = (&'static str, f64, f64, f64, f64, Vec<f64>);
        let fixtures: [Fixture; 4] = [
            (
                "strength-k1-0.45",
                1100.0,
                -0.45,
                0.15,
                935.0,
                vec![-45.0, -22.5, 0.0, 22.5, 45.0],
            ),
            (
                "strength-k1-0.28",
                1100.0,
                -0.28,
                0.07,
                935.0,
                vec![-45.0, -22.5, 0.0, 22.5, 45.0],
            ),
            (
                "strength-k1+0.00",
                1100.0,
                0.0,
                0.0,
                935.0,
                vec![-45.0, -22.5, 0.0, 22.5, 45.0],
            ),
            (
                "crop-fx600",
                600.0,
                -0.12,
                0.03,
                510.0,
                vec![-50.0, -25.0, 0.0, 25.0, 50.0],
            ),
        ];
        for (name, fx, k1, k2, fx_initial, yaws) in fixtures {
            let truth = LensParams {
                fx,
                fy: fx,
                cx: (w as f64 - 1.0) * 0.5,
                cy: (h as f64 - 1.0) * 0.5,
                k1,
                k2,
                ..LensParams::from_image_size_default(1, 1)
            };
            let initial = LensParams {
                fx: fx_initial,
                fy: fx_initial,
                cx: truth.cx,
                cy: truth.cy,
                k1: 0.0,
                k2: 0.0,
                ..LensParams::from_image_size_default(1, 1)
            };
            let obs = gen_synthetic_obs(101, w, h, &yaws, truth, initial, 0.15);
            let cams = obs.initial_cameras.clone();
            let (p, analysis) =
                fit_lens_group_fixed_poses(&obs, &cams, "g0", CalibrationPreset::Accurate).unwrap();
            println!(
                "{name}: fx={:.2} k1={:.4} k2={:.4} mean={:.3}px",
                p.fx, p.k1, p.k2, analysis.metrics.mean_reprojection_error_px
            );
            // No worse than the true lens, which leaves only the noise.
            assert!(
                objective_at(&obs, p) <= objective_at(&obs, truth),
                "{name}: the fit stopped early at {p:?}"
            );
            assert!((p.fx / fx - 1.0).abs() < 0.003, "{name}: fx {}", p.fx);
            assert!((p.k1 - k1).abs() < 0.005, "{name}: k1 {}", p.k1);
            assert!((p.k2 - k2).abs() < 0.005, "{name}: k2 {}", p.k2);
            assert!(analysis.metrics.mean_reprojection_error_px < 0.5, "{name}");
        }
    }
}
