//! Initial placement + optimizer preset.
//!
//! Provides initial camera pose estimation and bundle adjustment
//! with "fast" vs "accurate" presets.

use crate::alignment::matching::ControlPointMatch;
use crate::alignment::metadata_placement::{
    apply_auto_level, apply_priors_to_cameras, auto_level_plan, connected_components,
    AutoLevelPlan, MetadataPlacementConfig,
};
use crate::alignment::pairs::ImagePair;
use crate::types::{CameraPose, Observation, ObservationsV1};
use nalgebra::Matrix3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Default focal-length prior for an image of the given max dimension,
/// assuming a ~50 degree horizontal FOV (`max_dim / (2 * tan(25deg))`).
///
/// Extracted from [`InitialPlacement`]'s estimator so other stages (pipeline
/// BA seeding, lens-group defaults) can share one definition of the prior
/// instead of drifting apart.
pub fn heuristic_focal_px(max_dim: f64) -> f64 {
    if max_dim > 0.0 {
        max_dim / (2.0 * (25.0f64.to_radians()).tan())
    } else {
        800.0
    }
}

/// Initial placement configuration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct InitialPlacementConfig {
    /// Optimizer preset to use.
    pub preset: OptimizerPreset,
    /// Initial focal length in pixels (estimated from image size if 0).
    pub initial_focal_length_px: f64,
    /// Use spherical initialization for 360 panoramas.
    pub spherical_init: bool,
    /// Maximum iterations for optimization.
    pub max_iterations: u32,
    /// Convergence threshold.
    pub convergence_threshold: f64,
    /// Joint robust refinement of every rotation, the shared focal and the
    /// radial distortion after the focal sweep (`alignment::refine`).
    #[serde(default = "default_global_refine")]
    pub global_refine: bool,
}

fn default_global_refine() -> bool {
    true
}

impl Default for InitialPlacementConfig {
    fn default() -> Self {
        Self {
            preset: OptimizerPreset::Balanced,
            initial_focal_length_px: 0.0, // Auto-estimate
            spherical_init: true,
            max_iterations: 100,
            convergence_threshold: 1e-6,
            global_refine: true,
        }
    }
}

impl InitialPlacementConfig {
    /// Fast preset for quick alignment.
    pub fn fast() -> Self {
        Self {
            preset: OptimizerPreset::Fast,
            initial_focal_length_px: 0.0,
            spherical_init: false,
            max_iterations: 20,
            convergence_threshold: 1e-4,
            global_refine: true,
        }
    }

    /// Accurate preset for high-quality alignment.
    pub fn accurate() -> Self {
        Self {
            preset: OptimizerPreset::Accurate,
            initial_focal_length_px: 0.0,
            spherical_init: true,
            max_iterations: 200,
            convergence_threshold: 1e-8,
            global_refine: true,
        }
    }
}

/// Optimizer preset selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizerPreset {
    /// Fast: minimal iterations, coarse convergence.
    Fast,
    /// Balanced: good quality with reasonable speed.
    Balanced,
    /// Accurate: thorough optimization, tight convergence.
    Accurate,
}

/// Result of initial placement.
#[derive(Debug, Clone)]
pub struct InitialPlacementResult {
    /// Estimated camera poses.
    pub cameras: Vec<CameraPose>,
    /// Initial focal length used.
    pub focal_length_px: f64,
    /// Whether spherical initialization was used.
    pub used_spherical_init: bool,
    /// Mean reprojection error after placement.
    pub mean_reprojection_error: f64,
    /// Number of optimization iterations performed.
    pub iterations: u32,
    /// Whether optimization converged.
    pub converged: bool,
    /// Bundle adjustment output (if available).
    pub ba_result: Option<crate::types::BundleResultV1>,
    /// Number of metadata pose priors applied to the initial camera seed.
    pub metadata_priors_applied: u32,
    /// Gravity-consistent auto-level plan derived from the metadata priors
    /// and applied to the final cameras (no-op without complete priors).
    pub auto_level: AutoLevelPlan,
}

/// Initial placement engine.
pub struct InitialPlacement {
    config: InitialPlacementConfig,
}

impl InitialPlacement {
    /// Create a new initial placement engine.
    pub fn new(config: InitialPlacementConfig) -> Self {
        Self { config }
    }

    /// Compute initial camera poses from control point matches.
    pub fn compute(
        &self,
        image_sizes: &[(u32, u32)],
        matches: &[ControlPointMatch],
        metadata: Option<&MetadataPlacementConfig>,
    ) -> crate::alignment::Result<InitialPlacementResult> {
        let num_images = image_sizes.len();

        if num_images < 2 {
            return Err(crate::alignment::AlignmentError::InsufficientImages(
                num_images,
            ));
        }

        // Estimate initial focal length
        let focal_length = if self.config.initial_focal_length_px > 0.0 {
            self.config.initial_focal_length_px
        } else {
            self.estimate_focal_length(image_sizes)
        };

        // Choose initialization strategy
        let mut cameras = if self.config.spherical_init {
            self.spherical_initialization(num_images, focal_length, image_sizes)
        } else {
            self.chain_initialization(num_images, focal_length, image_sizes, matches)
        };
        let metadata_priors_applied = apply_priors_to_cameras(&mut cameras, focal_length, metadata);

        // Build observations for BA
        let observations = self.matches_to_observations(matches, image_sizes);

        // Run bundle adjustment (real `ba` Kabsch solver + focal sweep).
        let (ba_result, iterations, converged) =
            self.run_bundle_adjustment(&cameras, &observations, focal_length);

        // Reprojection error: trust the bundle-adjustment solver's own metric
        // (computed against the full rotation model + focal used for bearings).
        // Do NOT recompute via the yaw-only approximation -- that metric is
        // meaningless for a real rotation solution and previously masked a
        // working stitch behind a garbage error number.
        let mean_error = ba_result
            .as_ref()
            .map(|r| r.mean_reprojection_error)
            .unwrap_or(0.0);

        // The Kabsch solver derives rotations from observations and ignores the
        // initial-camera rotations (including metadata-prior-seeded ones). Cameras
        // without solid multi-point support fall back to heuristic per-pair
        // rotations (pixel-translation / identity), which are not trustworthy --
        // restore the metadata-prior rotation for those so EXIF/drone pose priors
        // still influence the result. Richly-constrained cameras (any adjacent
        // pair with >= 2 shared points, which produces a real Kabsch rotation)
        // keep their observation-derived rotation, even when it is small.
        //
        // Sniffing the solved rotation for near-identity (e.g. trace > 2.999)
        // cannot do this: it also swallows genuinely solved small rotations and
        // replaces them with the spherical/metadata seed, destroying the solve.
        let mut edge_point_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for m in matches {
            let (a, b) = if m.image_i <= m.image_j {
                (m.image_i as usize, m.image_j as usize)
            } else {
                (m.image_j as usize, m.image_i as usize)
            };
            *edge_point_counts.entry((a, b)).or_insert(0) += 1;
        }
        // Image 0 is the fixed BA root: its rotation is pinned to identity no
        // matter how well it is connected, so its seed always qualifies for
        // restoration (kept for parity with the previous behavior).
        let mut well_constrained = vec![false; num_images];
        well_constrained[0] = false;
        for ((a, b), count) in &edge_point_counts {
            if *count >= 2 {
                if *a < num_images {
                    well_constrained[*a] = true;
                }
                if *b < num_images {
                    well_constrained[*b] = true;
                }
            }
        }
        let is_identity = |r: &[[f64; 3]; 3]| {
            (r[0][0] + r[1][1] + r[2][2] - 3.0).abs() < 1e-9
                && (r[0][1] * r[0][1] + r[0][2] * r[0][2] + r[1][2] * r[1][2]) < 1e-18
        };

        // Gravity-consistent auto-level ("level horizon"): when roll/pitch
        // priors exist for every image, rotate the solved world so the up
        // direction they measured is world up. Relative geometry is unchanged
        // by a shared world rotation. The prior seeds restored below are
        // already in a gravity frame, so they come after it.
        let solved = ba_result.as_ref().map(|r| r.cameras.clone());
        let mut final_cameras = solved.unwrap_or_else(|| cameras.clone());
        let auto_level = auto_level_plan(&final_cameras, metadata);
        apply_auto_level(&mut final_cameras, &auto_level);
        for (i, (out, seed)) in final_cameras.iter_mut().zip(&cameras).enumerate() {
            if !well_constrained[i] && !is_identity(&seed.rotation) {
                out.rotation = seed.rotation;
            }
        }

        Ok(InitialPlacementResult {
            cameras: final_cameras,
            focal_length_px: focal_length,
            used_spherical_init: self.config.spherical_init,
            mean_reprojection_error: mean_error,
            iterations,
            converged,
            ba_result,
            metadata_priors_applied,
            auto_level,
        })
    }

    /// Estimate focal length from image sizes (assumes ~50deg FOV).
    fn estimate_focal_length(&self, image_sizes: &[(u32, u32)]) -> f64 {
        let mut sum_focal = 0.0;
        let mut count = 0;

        for (w, h) in image_sizes {
            let max_dim = (*w).max(*h) as f64;
            if max_dim > 0.0 {
                sum_focal += heuristic_focal_px(max_dim);
                count += 1;
            }
        }

        if count > 0 {
            sum_focal / count as f64
        } else {
            800.0 // Default fallback
        }
    }

    /// Spherical initialization: distribute cameras on a sphere.
    fn spherical_initialization(
        &self,
        num_images: usize,
        focal_length: f64,
        _image_sizes: &[(u32, u32)],
    ) -> Vec<CameraPose> {
        let mut cameras = Vec::with_capacity(num_images);

        // Place cameras evenly around the equator
        for i in 0..num_images {
            let angle = 2.0 * std::f64::consts::PI * (i as f64) / (num_images as f64);

            // Rotation: camera looks outward from sphere center
            // Start with identity, rotate around Y axis
            let yaw = angle; // Rotation around Y
            let pitch = 0.0; // No pitch
            let roll = 0.0; // No roll

            let rotation = euler_to_rotation_matrix(yaw, pitch, roll);

            cameras.push(CameraPose {
                rotation: [
                    [rotation[(0, 0)], rotation[(0, 1)], rotation[(0, 2)]],
                    [rotation[(1, 0)], rotation[(1, 1)], rotation[(1, 2)]],
                    [rotation[(2, 0)], rotation[(2, 1)], rotation[(2, 2)]],
                ],
                focal_length_px: focal_length,
                lens: None,
                ca: None,
                translation: None,
            });
        }

        cameras
    }

    /// Chain initialization: sequential alignment.
    fn chain_initialization(
        &self,
        num_images: usize,
        focal_length: f64,
        _image_sizes: &[(u32, u32)],
        matches: &[ControlPointMatch],
    ) -> Vec<CameraPose> {
        let mut cameras = Vec::with_capacity(num_images);

        // First camera at origin
        cameras.push(CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: focal_length,
            lens: None,
            ca: None,
            translation: None,
        });

        // Place subsequent cameras based on matches
        for i in 1..num_images {
            // Find matches between this image and previous ones
            let img_matches: Vec<_> = matches
                .iter()
                .filter(|m| m.image_i == i as u32 || m.image_j == i as u32)
                .collect();

            if img_matches.is_empty() {
                // No matches, place at default offset
                let angle = 0.1 * (i as f64); // Small incremental rotation
                let rotation = euler_to_rotation_matrix(angle, 0.0, 0.0);
                cameras.push(CameraPose {
                    rotation: [
                        [rotation[(0, 0)], rotation[(0, 1)], rotation[(0, 2)]],
                        [rotation[(1, 0)], rotation[(1, 1)], rotation[(1, 2)]],
                        [rotation[(2, 0)], rotation[(2, 1)], rotation[(2, 2)]],
                    ],
                    focal_length_px: focal_length,
                    lens: None,
                    ca: None,
                    translation: None,
                });
            } else {
                // Estimate pose from matches (simplified: use average offset)
                let mut dx_sum = 0.0;
                let mut count = 0;

                for m in &img_matches {
                    let (from_idx, from_x, _from_y, to_x, _to_y) = if m.image_i == i as u32 {
                        (m.image_j, m.x_j, m.y_j, m.x_i, m.y_i)
                    } else {
                        (m.image_i, m.x_i, m.y_i, m.x_j, m.y_j)
                    };

                    if from_idx < i as u32 {
                        // Convert pixel offsets to angle estimates
                        // If features move left (to_x < from_x), camera rotated right (positive yaw)
                        // So angle = -(displacement) / f
                        let dx = -((to_x - from_x) as f64) / focal_length;
                        dx_sum += dx;
                        count += 1;
                    }
                }

                let avg_dx = if count > 0 {
                    dx_sum / count as f64
                } else {
                    0.0
                };
                let rotation = euler_to_rotation_matrix(avg_dx, 0.0, 0.0);

                cameras.push(CameraPose {
                    rotation: [
                        [rotation[(0, 0)], rotation[(0, 1)], rotation[(0, 2)]],
                        [rotation[(1, 0)], rotation[(1, 1)], rotation[(1, 2)]],
                        [rotation[(2, 0)], rotation[(2, 1)], rotation[(2, 2)]],
                    ],
                    focal_length_px: focal_length,
                    lens: None,
                    ca: None,
                    translation: None,
                });
            }
        }

        cameras
    }

    /// Convert matches to observations format.
    fn matches_to_observations(
        &self,
        matches: &[ControlPointMatch],
        image_sizes: &[(u32, u32)],
    ) -> ObservationsV1 {
        let observations: Vec<Observation> = matches
            .iter()
            .map(|m| Observation {
                image_i: m.image_i,
                image_j: m.image_j,
                point_i: [m.x_i as f64, m.y_i as f64],
                point_j: [m.x_j as f64, m.y_j as f64],
            })
            .collect();

        let initial_cameras = image_sizes
            .iter()
            .map(|_| CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 800.0,
                lens: None,
                ca: None,
                translation: None,
            })
            .collect();

        ObservationsV1 {
            version: 1,
            observations,
            image_sizes: image_sizes.to_vec(),
            initial_cameras,
        }
    }

    /// Global camera estimation + bundle adjustment.
    ///
    /// Delegates to the real `ba` solver (`solve_observations_v1`), which
    /// estimates pairwise relative rotations via the Kabsch SVD algorithm over
    /// camera-space bearing vectors and chains them across a maximum spanning
    /// tree (rotation averaging). This replaces a prior 1-DOF yaw-only mock that
    /// discarded almost all pairwise geometry (see ADR-0001/ADR-0002: it produced
    /// 1135px global reprojection error despite sub-pixel pairwise residuals).
    ///
    /// The solver recomputes all rotations from the observations, so the
    /// `initial_cameras` yaw estimate from `chain_initialization` is not used
    /// for the rotation solution; only the focal length feeds the bearing
    /// computation.
    fn run_bundle_adjustment(
        &self,
        initial_cameras: &[CameraPose],
        observations: &ObservationsV1,
        focal_length: f64,
    ) -> (Option<crate::types::BundleResultV1>, u32, bool) {
        let _ = initial_cameras;

        // The v1 solver is rotation-only with focal fixed at the initial-camera
        // value; Kabsch bearings are focal-sensitive, so sweep the shared focal
        // length to minimize reprojection error. This is a poor-man's
        // self-calibration of the single shared focal around the real solver,
        // cheaper than wiring the full ObservationsV2 joint optimizer.
        let lo = (focal_length * 0.4).max(100.0);
        let hi = focal_length * 2.5;

        let solve_at = |observations: &ObservationsV1, f: f64| {
            let mut obs = observations.clone();
            for cam in &mut obs.initial_cameras {
                cam.focal_length_px = f;
            }
            crate::ba::solve_observations_v1(&obs, crate::ba::BaOptions { root: 0 }).ok()
        };

        // Heuristic-focal reference solve (ADR-0012 sweep guard): the sweep
        // search can land in a local minimum that is WORSE than solving
        // directly at the heuristic focal — observed on a sparse 2-frame dusk
        // set (malaga) where `--preset accurate` swept to f=2296 at 17.15px
        // while the heuristic f=4357 solved to ~3px. The swept result is only
        // kept when it actually beats this reference.
        let heuristic_solve = solve_at(observations, focal_length);

        // Coarse grid + fine pass around the coarse optimum.
        fn sweep(
            observations: &ObservationsV1,
            lo: f64,
            hi: f64,
            solve_at: &dyn Fn(&ObservationsV1, f64) -> Option<crate::types::BundleResultV1>,
        ) -> Option<(crate::types::BundleResultV1, f64)> {
            let mut best: Option<crate::types::BundleResultV1> = None;
            let mut best_err = f64::INFINITY;
            let mut best_focal = lo;

            let coarse = 14;
            for i in 0..coarse {
                let f = lo + (hi - lo) * (i as f64) / ((coarse - 1) as f64);
                if let Some(r) = solve_at(observations, f) {
                    tracing::debug!(
                        "sweep coarse f={:.1} err={:.3}",
                        f,
                        r.mean_reprojection_error
                    );
                    if r.mean_reprojection_error < best_err {
                        best_err = r.mean_reprojection_error;
                        best_focal = f;
                        best = Some(r);
                    }
                }
            }

            let span = (hi - lo) / coarse as f64;
            let flo = (best_focal - span).max(lo);
            let fhi = (best_focal + span).min(hi);
            let fine = 14;
            for i in 0..fine {
                let f = flo + (fhi - flo) * (i as f64) / ((fine - 1) as f64);
                if let Some(r) = solve_at(observations, f) {
                    if r.mean_reprojection_error < best_err {
                        best_err = r.mean_reprojection_error;
                        best_focal = f;
                        best = Some(r);
                    }
                }
            }
            best.map(|r| (r, best_focal))
        }

        let (mut best, mut best_focal) = match sweep(observations, lo, hi, &solve_at) {
            Some(found) => found,
            None => {
                // The sweep found no usable solution at any candidate focal;
                // a direct solve at the heuristic focal is still better than
                // giving up (it is the pre-sweep historical behavior).
                if let Some(h) = heuristic_solve.clone() {
                    let (iterations, converged) = (h.iterations, h.converged);
                    tracing::info!(
                        "focal sweep: no solution at any candidate focal; \
                         keeping heuristic-focal solve at {:.1}px ({:.3}px)",
                        focal_length,
                        h.mean_reprojection_error
                    );
                    return (Some(h), iterations, converged);
                }
                tracing::info!(
                    "focal sweep: no solution at any candidate focal (heuristic {:.1}px)",
                    focal_length
                );
                return (None, 0, false);
            }
        };

        // Robust rescue pass (degenerate far-pair observations). A false pair
        // between non-overlapping images (repetitive texture that survives
        // per-pair verification) poisons the global least-squares solve: the
        // sweep escapes to the search-range boundary chasing an impossible
        // constraint. Engaged ONLY when both degeneracy signals are present —
        // the optimum pinned at a sweep boundary AND a pathological error —
        // so healthy solves are untouched. Per-observation residuals of the
        // boundary solution identify the offending observations; they are
        // dropped and the sweep re-run on the cleaned set.
        let mut rescued: Option<ObservationsV1> = None;
        let pinned_low = (best_focal - lo).abs() <= 1e-6 * lo;
        let pinned_high = (hi - best_focal).abs() <= 1e-6 * hi;
        if (pinned_low || pinned_high) && best.mean_reprojection_error > 10.0 {
            if let Some(cleaned) =
                Self::drop_inconsistent_observations(observations, &best, best_focal)
            {
                if let Some((clean_best, clean_focal)) = sweep(&cleaned, lo, hi, &solve_at) {
                    tracing::info!(
                        "robust BA rescue: focal sweep re-run on cleaned observations: \
                         {:.1}px -> {:.3}px",
                        best.mean_reprojection_error,
                        clean_best.mean_reprojection_error
                    );
                    best = clean_best;
                    best_focal = clean_focal;
                    rescued = Some(cleaned);
                }
            }
        }

        // ADR-0012 sweep guard (applied after the rescue so a rescued solve
        // still gets its chance): the swept result is only kept when it beats
        // the direct heuristic-focal solve. On sparse/low-texture pairs the
        // residual landscape has false minima and the sweep can lose to the
        // heuristic — previously it won unconditionally by construction.
        if let Some(h) = heuristic_solve.as_ref() {
            if h.mean_reprojection_error < best.mean_reprojection_error {
                tracing::info!(
                    "focal sweep rejected: heuristic-focal solve at {:.1}px is better \
                     ({:.3}px vs swept {:.3}px at f={:.1}); keeping the heuristic focal",
                    focal_length,
                    h.mean_reprojection_error,
                    best.mean_reprojection_error,
                    best_focal
                );
                best = h.clone();
                best_focal = focal_length;
                rescued = None;
            }
        }

        tracing::info!(
            "focal sweep: best focal {:.1}px (heuristic {:.1}px), reprojection {:.3}px",
            best_focal,
            focal_length,
            best.mean_reprojection_error
        );

        if self.config.global_refine {
            // On the observations `best` was solved on: with the dropped ones
            // back in, its error could never beat the cleaned one.
            self.refine_globally(
                &mut best,
                best_focal,
                rescued.as_ref().unwrap_or(observations),
            );
        }

        let iterations = best.iterations;
        let converged = best.converged;
        (Some(best), iterations, converged)
    }

    /// Joint robust refinement after the sweep (`alignment::refine`): the
    /// V1 solver chains per-pair rotations along a spanning tree, so loop
    /// closures and the redundant pairs never enter the solution and the
    /// focal stays on the sweep's grid. The refinement solves every rotation,
    /// the shared focal and as many radial terms as the data supports
    /// ([`crate::alignment::refine::radial_terms_for`]) against all
    /// observations at once. The result is kept only when its mean transfer
    /// error (the metric the success gate reads) does not grow by more than
    /// 10%: Huber IRLS may trade a little mean error for a better inlier fit,
    /// but must never push a set across the gate.
    fn refine_globally(
        &self,
        best: &mut crate::types::BundleResultV1,
        _focal: f64,
        observations: &ObservationsV1,
    ) {
        crate::alignment::refine::refine_solution(
            &observations.image_sizes,
            &observations.observations,
            &mut best.cameras,
            &mut best.mean_reprojection_error,
            2,
        );
    }

    /// Robustness pass for degenerate far-pair observations: score every
    /// observation against the given (boundary) solution and drop gross
    /// outliers (> 20x the median residual). Returns None when nothing is
    /// dropped (the common, healthy case), and when the rest no longer connects
    /// images that were connected: the solve would put those at the identity
    /// and leave them out of the error it reports.
    fn drop_inconsistent_observations(
        observations: &ObservationsV1,
        solution: &crate::types::BundleResultV1,
        focal: f64,
    ) -> Option<ObservationsV1> {
        let mut scored_obs = observations.clone();
        for cam in &mut scored_obs.initial_cameras {
            cam.focal_length_px = focal;
        }
        let rotations: Vec<_> = solution
            .cameras
            .iter()
            .map(|c| crate::ba::rotation_array_to_matrix(&c.rotation))
            .collect();
        let residuals = crate::ba::observation_residuals_v1(&scored_obs, &rotations);
        let mut sorted = residuals.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median = sorted[sorted.len() / 2];
        if median <= 1e-9 {
            return None;
        }
        let threshold = 20.0 * median;
        let kept: usize = residuals.iter().filter(|r| **r <= threshold).count();
        if kept == residuals.len() {
            return None;
        }
        let mut cleaned = observations.clone();
        cleaned.observations = observations
            .observations
            .iter()
            .zip(residuals.iter())
            .filter(|(_, r)| **r <= threshold)
            .map(|(o, _)| o.clone())
            .collect();
        let components = |obs: &ObservationsV1| {
            let pairs = obs
                .observations
                .iter()
                .map(|o| ImagePair::new(o.image_i, o.image_j))
                .collect();
            connected_components(obs.image_sizes.len() as u32, &pairs).len()
        };
        if components(&cleaned) > components(observations) {
            tracing::info!("robust BA rescue: skipped, dropping outliers would strand an image");
            return None;
        }
        tracing::info!(
            "robust BA rescue: dropped {}/{} outlier observations (median {:.2}px, threshold {:.2}px)",
            residuals.len() - kept,
            residuals.len(),
            median,
            threshold
        );
        Some(cleaned)
    }

    /// Compute mean reprojection error using the legacy 1D yaw approximation.
    ///
    /// This is no longer the production error metric (BA now reports the real
    /// solver's reprojection error against the full rotation model). Retained
    /// for the `reprojection_error_computation` unit test, which documents the
    /// historical yaw-approximation behavior.
    #[cfg(test)]
    fn compute_reprojection_error(
        &self,
        cameras: &[CameraPose],
        observations: &ObservationsV1,
    ) -> f64 {
        let mut total_error = 0.0;
        let mut count = 0;

        // Use the first camera's focal length as reference if possible, or fallback
        let focal_length = cameras.first().map(|c| c.focal_length_px).unwrap_or(800.0);

        for obs in &observations.observations {
            let i = obs.image_i as usize;
            let j = obs.image_j as usize;

            if i >= cameras.len() || j >= cameras.len() {
                continue;
            }

            // Approximate yaw from rotation matrix
            let yaw_i = cameras[i].rotation[0][2].asin();
            let yaw_j = cameras[j].rotation[0][2].asin();

            // Reproject x coordinate
            // x_j_proj ≈ x_i - (yaw_j - yaw_i) * f
            let expected_shift_x = (yaw_j - yaw_i) * focal_length;
            let residual_x = obs.point_j[0] - obs.point_i[0] + expected_shift_x;

            // Use raw Y difference for Y error (mock assumes no pitch/roll)
            let residual_y = obs.point_j[1] - obs.point_i[1];

            let err = (residual_x * residual_x + residual_y * residual_y).sqrt();

            total_error += err;
            count += 1;
        }

        if count > 0 {
            total_error / count as f64
        } else {
            0.0
        }
    }
}

/// Convert Euler angles (yaw, pitch, roll in radians) to rotation matrix.
fn euler_to_rotation_matrix(yaw: f64, pitch: f64, roll: f64) -> Matrix3<f64> {
    // ZYX rotation order: yaw (Y), pitch (X), roll (Z)
    let cy = yaw.cos();
    let sy = yaw.sin();
    let cp = pitch.cos();
    let sp = pitch.sin();
    let cr = roll.cos();
    let sr = roll.sin();

    Matrix3::new(
        cy * cr + sy * sp * sr,
        -cy * sr + sy * sp * cr,
        sy * cp,
        cp * sr,
        cp * cr,
        -sp,
        -sy * cr + cy * sp * sr,
        sy * sr + cy * sp * cr,
        cy * cp,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_placement_config_presets() {
        let fast = InitialPlacementConfig::fast();
        assert_eq!(fast.preset, OptimizerPreset::Fast);
        assert_eq!(fast.max_iterations, 20);

        let accurate = InitialPlacementConfig::accurate();
        assert_eq!(accurate.preset, OptimizerPreset::Accurate);
        assert_eq!(accurate.max_iterations, 200);
    }

    #[test]
    fn focal_length_estimation() {
        let config = InitialPlacementConfig::default();
        let placement = InitialPlacement::new(config);

        let sizes = vec![(1920, 1080), (2048, 1536)];
        let focal = placement.estimate_focal_length(&sizes);

        // Should be around 2000-2200 for typical image sizes
        assert!(focal > 1000.0 && focal < 5000.0);
    }

    #[test]
    fn spherical_initialization_produces_correct_count() {
        let config = InitialPlacementConfig::default();
        let placement = InitialPlacement::new(config);

        let sizes = vec![(100, 100); 5];
        let cameras = placement.spherical_initialization(5, 800.0, &sizes);

        assert_eq!(cameras.len(), 5);

        // All should have same focal length
        for cam in &cameras {
            assert_eq!(cam.focal_length_px, 800.0);
        }
    }

    #[test]
    fn euler_rotation_matrix() {
        // Identity at zero angles
        let r = euler_to_rotation_matrix(0.0, 0.0, 0.0);
        assert!((r[(0, 0)] - 1.0).abs() < 1e-10);
        assert!((r[(1, 1)] - 1.0).abs() < 1e-10);
        assert!((r[(2, 2)] - 1.0).abs() < 1e-10);

        // 90 degree yaw
        let r90 = euler_to_rotation_matrix(std::f64::consts::PI / 2.0, 0.0, 0.0);
        assert!(r90[(0, 2)].abs() > 0.99); // sin(90) in appropriate position
    }

    #[test]
    fn initial_placement_computes_poses() {
        let config = InitialPlacementConfig::fast();
        let _placement = InitialPlacement::new(config);
        let sizes = vec![(640, 480), (640, 480), (640, 480)];
        let matches = vec![
            ControlPointMatch {
                image_i: 0,
                image_j: 1,
                x_i: 100.0,
                y_i: 100.0,
                x_j: 110.0,
                y_j: 100.0,
                residual_px: 0.0,
            },
            ControlPointMatch {
                image_i: 1,
                image_j: 2,
                x_i: 100.0,
                y_i: 100.0,
                x_j: 110.0,
                y_j: 100.0,
                residual_px: 0.0,
            },
        ];

        let config = InitialPlacementConfig::fast();
        let placement = InitialPlacement::new(config);
        let result = placement.compute(&sizes, &matches, None).unwrap();

        assert_eq!(result.cameras.len(), 3);
        assert!(result.iterations > 0);
    }

    #[test]
    fn reprojection_error_computation() {
        let config = InitialPlacementConfig::fast();
        let placement = InitialPlacement::new(config);
        let cameras = vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 800.0,
                lens: None,
                ca: None,
                translation: None,
            };
            2
        ];

        let observations = ObservationsV1 {
            version: 1,
            observations: vec![Observation {
                image_i: 0,
                image_j: 1,
                point_i: [100.0, 100.0],
                point_j: [110.0, 100.0],
            }],
            image_sizes: vec![(640, 480), (640, 480)],
            initial_cameras: cameras.clone(),
        };

        let error = placement.compute_reprojection_error(&cameras, &observations);
        assert!(error > 0.0); // Should have some error
    }

    #[test]
    fn robust_rescue_drops_inconsistent_far_pair_observations() {
        // Healthy majority: 0-1 and 1-2 pairs consistent with ~10 deg yaw
        // steps at f=800 on 640x480. False minority: 0-2 observations with
        // large scattered offsets (repetitive-texture-style false pair).
        let f = 800.0_f64;
        let (w, h) = (640.0_f64, 480.0_f64);
        let cx = (w - 1.0) / 2.0;
        let cy = (h - 1.0) / 2.0;

        // Exact pure-yaw reprojection: unproject (x,y) to a bearing, rotate
        // by theta about the vertical axis, reproject.
        let yaw_pair = |i: u32, j: u32, theta: f64| -> Vec<Observation> {
            (0..30)
                .map(|k| {
                    let x = 40.0 + ((k * 53) % 500) as f64;
                    let y = 30.0 + ((k * 97) % 380) as f64;
                    let bx = (x - cx) / f;
                    let by = (y - cy) / f;
                    let (sin_t, cos_t) = theta.sin_cos();
                    let xp = bx * cos_t + sin_t;
                    let zp = -bx * sin_t + cos_t;
                    Observation {
                        image_i: i,
                        image_j: j,
                        point_i: [x, y],
                        point_j: [cx + f * xp / zp, cy + f * by / zp],
                    }
                })
                .collect()
        };

        let theta = 10.0_f64.to_radians();
        let mut observations = yaw_pair(0, 1, theta);
        observations.extend(yaw_pair(1, 2, theta));
        // False 0-2 pair: scattered correspondences inconsistent with the
        // true 20 deg separation.
        for k in 0..6 {
            observations.push(Observation {
                image_i: 0,
                image_j: 2,
                point_i: [100.0 + 60.0 * k as f64, 100.0 + 40.0 * k as f64],
                point_j: [500.0 - 70.0 * k as f64, 300.0 + 20.0 * k as f64],
            });
        }

        let obs = ObservationsV1 {
            version: 1,
            observations,
            image_sizes: vec![(640, 480), (640, 480), (640, 480)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: f,
                    lens: None,
                    ca: None,
                    translation: None,
                };
                3
            ],
        };

        // Solve with the false pair biases the result; the sweep landscape
        // goes degenerate. Build the boundary solution the same way the sweep
        // would (upper boundary focal), then confirm the rescue recovers a
        // clean set and a small error.
        let hi = f * 2.5;
        let mut boundary_obs = obs.clone();
        for cam in &mut boundary_obs.initial_cameras {
            cam.focal_length_px = hi;
        }
        let boundary =
            crate::ba::solve_observations_v1(&boundary_obs, crate::ba::BaOptions { root: 0 })
                .unwrap();
        assert!(
            boundary.mean_reprojection_error > 10.0,
            "fixture must be pathological, got {}",
            boundary.mean_reprojection_error
        );

        let cleaned = InitialPlacement::drop_inconsistent_observations(&obs, &boundary, hi)
            .expect("rescue must drop the false 0-2 observations");
        assert_eq!(cleaned.observations.len(), 60);

        // With the false pair as image 2's only connection, dropping it would
        // leave that image at the identity without a word.
        let mut stranded = obs.clone();
        stranded
            .observations
            .retain(|o| (o.image_i, o.image_j) != (1, 2));
        let mut near = cleaned.clone();
        for cam in &mut near.initial_cameras {
            cam.focal_length_px = f * 1.01;
        }
        let near = crate::ba::solve_observations_v1(&near, Default::default()).unwrap();
        assert!(
            InitialPlacement::drop_inconsistent_observations(&stranded, &near, f * 1.01).is_none()
        );

        // The cleaned set solves to a small error at the healthy focal, and
        // the contaminated set cannot match it at any focal.
        let lo = f * 0.4;
        let (contaminated, _) = sweep_focal_for_test(&obs, lo, hi).expect("sweep must succeed");
        let (cleaned_res, cleaned_focal) =
            sweep_focal_for_test(&cleaned, lo, hi).expect("cleaned sweep must succeed");
        assert!(
            cleaned_res.mean_reprojection_error < 1.0,
            "cleaned solve should be accurate, got {}",
            cleaned_res.mean_reprojection_error
        );
        assert!(
            contaminated.mean_reprojection_error > cleaned_res.mean_reprojection_error,
            "contaminated ({}) should not beat cleaned ({})",
            contaminated.mean_reprojection_error,
            cleaned_res.mean_reprojection_error
        );
        assert!(
            (cleaned_focal - f).abs() < 0.2 * f,
            "cleaned focal should sit near the true 800px, got {}",
            cleaned_focal
        );

        // End to end: a hint whose search range stops just short of the true
        // focal pins the sweep at its boundary and triggers the rescue. The
        // global refinement must then run on the cleaned set, or the false
        // pair makes it lose against the cleaned sweep and the focal stays at
        // the boundary.
        let hint = 310.0;
        let place = InitialPlacement::new(InitialPlacementConfig::accurate());
        let (result, _, _) = place.run_bundle_adjustment(&[], &obs, hint);
        let result = result.unwrap();
        let focal = result.cameras[0].focal_length_px;
        assert!(
            focal > hint * 2.5 + 1.0 && result.mean_reprojection_error < 0.15,
            "focal {focal} at {}px (range end {})",
            result.mean_reprojection_error,
            hint * 2.5
        );
    }

    /// ADR-0012 focal-sweep guard, regressing the malaga `--preset accurate`
    /// failure (2 dusk frames, sparse low-texture features: the sweep landed
    /// at f=2296 with 17.15px while the heuristic f=4357 solved to 3.03px).
    /// Sparse noisy observations over a 3-frame row give the sweep landscape a
    /// shallow basin away from the true focal: the coarse grid's best point
    /// (f=4558, ~96px here) is materially worse than a direct solve at the
    /// heuristic focal (~57px). The guard must keep the heuristic result —
    /// the pipeline's outcome is never worse than the heuristic-focal solve,
    /// and on this fixture it is materially better than the sweep's coarse
    /// best.
    #[test]
    fn sparse_frame_sweep_guard_keeps_heuristic_when_better() {
        let f = 4357.0_f64;
        let (w, h) = (4064.0_f64, 3044.0_f64);
        let cx = (w - 1.0) / 2.0;
        let cy = (h - 1.0) / 2.0;
        let mut rng_state: u64 = 0x243F6A8885A308D3;
        let mut rnd = move || {
            rng_state ^= rng_state << 13;
            rng_state ^= rng_state >> 7;
            rng_state ^= rng_state << 17;
            (rng_state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut observations = Vec::new();
        // Pure-yaw pair generator with additive pixel noise (dusk-noise
        // correspondences).
        let yaw_pair =
            |i: u32, j: u32, theta: f64, noise: f64, n: usize, rnd: &mut dyn FnMut() -> f64| {
                (0..n)
                    .map(|_| {
                        let x = 300.0 + rnd() * (w - 600.0);
                        let y = 300.0 + rnd() * (h - 600.0);
                        let bx = (x - cx) / f;
                        let by = (y - cy) / f;
                        let (sin_t, cos_t) = theta.sin_cos();
                        let xp = bx * cos_t + sin_t;
                        let zp = -bx * sin_t + cos_t;
                        let jx = cx + f * xp / zp + (rnd() - 0.5) * noise;
                        let jy = cy + f * by / zp + (rnd() - 0.5) * noise;
                        Observation {
                            image_i: i,
                            image_j: j,
                            point_i: [x, y],
                            point_j: [jx, jy],
                        }
                    })
                    .collect::<Vec<_>>()
            };
        observations.extend(yaw_pair(0, 1, 25.0f64.to_radians(), 30.0, 6, &mut rnd));
        observations.extend(yaw_pair(1, 2, 25.0f64.to_radians(), 30.0, 6, &mut rnd));
        // Far pair with much larger noise (rolling-shutter/parallax-style
        // corruption) — the shallow basin that draws the sweep away.
        observations.extend(yaw_pair(0, 2, 50.0f64.to_radians(), 220.0, 8, &mut rnd));
        let obs = ObservationsV1 {
            version: 1,
            observations,
            image_sizes: vec![(w as u32, h as u32); 3],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: f,
                    lens: None,
                    ca: None,
                    translation: None,
                };
                3
            ],
        };

        // Reference points on the landscape (coarse grid mirrors the sweep).
        let solve_at = |focal: f64| {
            let mut o = obs.clone();
            for c in &mut o.initial_cameras {
                c.focal_length_px = focal;
            }
            crate::ba::solve_observations_v1(&o, crate::ba::BaOptions { root: 0 }).unwrap()
        };
        let lo = f * 0.4;
        let hi = f * 2.5;
        let mut coarse_best = f64::INFINITY;
        for i in 0..14 {
            let ff = lo + (hi - lo) * (i as f64) / 13.0;
            coarse_best = coarse_best.min(solve_at(ff).mean_reprojection_error);
        }
        let heuristic_err = solve_at(f).mean_reprojection_error;

        let place = InitialPlacement::new(InitialPlacementConfig::accurate());
        let (result, _, _) = place.run_bundle_adjustment(&[], &obs, f);
        let result = result.expect("pipeline must produce a solution");
        assert!(
            result.mean_reprojection_error <= heuristic_err + 1e-6,
            "pipeline outcome ({:.3}px) must never be worse than the heuristic-focal \
             solve ({:.3}px) — the ADR-0012 guard regressed",
            result.mean_reprojection_error,
            heuristic_err
        );
        assert!(
            result.mean_reprojection_error < 0.7 * coarse_best,
            "bounded outcome expected on the sparse fixture: got {:.3}px vs coarse-best \
             {:.3}px (heuristic {:.3}px)",
            result.mean_reprojection_error,
            coarse_best,
            heuristic_err
        );
    }

    /// Test seam mirroring run_bundle_adjustment's sweep (coarse+fine).
    fn sweep_focal_for_test(
        observations: &ObservationsV1,
        lo: f64,
        hi: f64,
    ) -> Option<(crate::types::BundleResultV1, f64)> {
        let solve_at = |observations: &ObservationsV1, focal: f64| {
            let mut obs = observations.clone();
            for cam in &mut obs.initial_cameras {
                cam.focal_length_px = focal;
            }
            crate::ba::solve_observations_v1(&obs, crate::ba::BaOptions { root: 0 }).ok()
        };
        let mut best_err = f64::INFINITY;
        let mut best_focal = lo;
        let mut best = None;
        let coarse = 14;
        for i in 0..coarse {
            let focal = lo + (hi - lo) * (i as f64) / ((coarse - 1) as f64);
            if let Some(r) = solve_at(observations, focal) {
                if r.mean_reprojection_error < best_err {
                    best_err = r.mean_reprojection_error;
                    best_focal = focal;
                    best = Some(r);
                }
            }
        }
        let span = (hi - lo) / coarse as f64;
        let flo = (best_focal - span).max(lo);
        let fhi = (best_focal + span).min(hi);
        for i in 0..14 {
            let focal = flo + (fhi - flo) * (i as f64) / 13.0;
            if let Some(r) = solve_at(observations, focal) {
                if r.mean_reprojection_error < best_err {
                    best_err = r.mean_reprojection_error;
                    best_focal = focal;
                    best = Some(r);
                }
            }
        }
        best.map(|r| (r, best_focal))
    }

    #[test]
    fn metadata_priors_override_initial_seed_rotation() {
        let config = InitialPlacementConfig::fast();
        let placement = InitialPlacement::new(config);
        let sizes = vec![(640, 480), (640, 480)];
        let matches = vec![ControlPointMatch {
            image_i: 0,
            image_j: 1,
            x_i: 100.0,
            y_i: 100.0,
            x_j: 95.0,
            y_j: 100.0,
            residual_px: 0.0,
        }];
        let metadata = MetadataPlacementConfig {
            priors: vec![
                crate::alignment::metadata_placement::MetadataPlacementPrior {
                    image_idx: 1,
                    yaw_deg: Some(30.0),
                    pitch_deg: Some(-5.0),
                    roll_deg: Some(2.0),
                    confidence: 0.95,
                    source_kind: crate::exif::CapturePoseSourceKind::Drone,
                    tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
                },
            ],
            ..Default::default()
        };

        let result = placement
            .compute(&sizes, &matches, Some(&metadata))
            .unwrap();
        assert_eq!(result.metadata_priors_applied, 1);
        assert!(result.cameras[1].rotation[0][2].abs() > 0.01);
    }
}
