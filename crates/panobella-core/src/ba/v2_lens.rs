//! Lens step of the V2 solver: coordinate descent over the lens groups, scored on
//! refitted rotations where the scene allows it.

use nalgebra::{Matrix3, Vector3};

use crate::observations::schema as obs_schema;

use super::geometry::rotation_array_to_matrix;
use super::pair_obs::{build_pair_obs_from_tracks_v2, observations_v2_to_v1};
use super::v1_solver::{solve_observations_tracks_v1, BaOptions};
use super::v2_objective::objective_tracks_v2_with_pairs;

/// Closed-form rotation refit for rotation-only scenes: run the V1 pair-Kabsch
/// solver at the CURRENT per-group lens. The world-position-based alternation
/// converges only approximately (~0.7 deg residual on synthetic yaw scenes),
/// while this estimator is exact for the rotation-only model.
pub(super) fn v1_refit_rotations(
    obs: &obs_schema::ObservationsV2,
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    root: usize,
) -> Result<Vec<Matrix3<f64>>, crate::Error> {
    let mut schema_v1 = observations_v2_to_v1(obs);
    v1_refit_rotations_with_schema(obs, &mut schema_v1, groups, group_index_by_id, root)
}

/// [`v1_refit_rotations`] against a reusable V1 schema: the schema is a pure
/// function of `obs`, so hot loops (per-candidate refit scoring) build it once
/// and only the small camera-lens patch is redone per candidate, instead of
/// re-cloning every observation (one heap String each) on every evaluation.
fn v1_refit_rotations_with_schema(
    obs: &obs_schema::ObservationsV2,
    schema_v1: &mut obs_schema::ObservationsV1,
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    root: usize,
) -> Result<Vec<Matrix3<f64>>, crate::Error> {
    // The V1 bearing path reads lens.fx when a lens is attached, so the
    // schema cameras must carry the CURRENT trial lens before solving. Reset
    // to the baseline camera first so the result is a pure function of
    // (obs, groups) even if some group id is missing from the index.
    for (idx, cam) in schema_v1.initial_cameras.iter_mut().enumerate() {
        if let Some(base) = obs.initial_cameras.get(idx) {
            cam.lens = base.lens;
            cam.focal_length_px = base.focal_length_px;
        }
        if let Some(gid) = obs.image_lens_group_ids.get(idx) {
            if let Some(gi2) = group_index_by_id.get(gid) {
                if let Some(g) = groups.get(*gi2) {
                    cam.lens = Some(g.params);
                    cam.focal_length_px = g.params.fx;
                }
            }
        }
    }
    let refit = solve_observations_tracks_v1(schema_v1, BaOptions { root })?;
    Ok(refit
        .cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect())
}

pub(super) fn optimize_lens_groups_v2(
    obs: &obs_schema::ObservationsV2,
    rotations: &[Matrix3<f64>],
    translations: &[Vector3<f64>],
    groups: &mut [crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    opts: BaOptions,
    refit_scoring: bool,
) -> Result<bool, crate::Error> {
    // Pure functions of `obs`, invariant across every candidate evaluation in
    // the coordinate descent: build the pair observations and the V1 refit
    // schema ONCE instead of re-cloning the observation vec (one heap String
    // per observation) ~O(candidates) times.
    let pairs = build_pair_obs_from_tracks_v2(obs)?;
    let mut schema_v1 = observations_v2_to_v1(obs);
    let mut score = |groups: &mut [crate::lens::LensGroup],
                     rotations: &[Matrix3<f64>],
                     group_index_by_id: &std::collections::BTreeMap<String, usize>|
     -> Result<f64, crate::Error> {
        if refit_scoring {
            // Pure-focal scenes: score each candidate with rotations refit at
            // the TRIAL lens (closed-form V1 Kabsch). Scoring against stale
            // rotations let the pose/gauge absorb error and the focal walk
            // diverge. (Distortion scenes tried two refit variants — V1 pinhole
            // and world-position — and both destabilized the strongly distorted
            // descent: folded bearings and focal/radial gauge coupling. They
            // stay on the legacy scoring; see `improvement_backlog.md`.)
            let refit_rots = v1_refit_rotations_with_schema(
                obs,
                &mut schema_v1,
                groups,
                group_index_by_id,
                opts.root,
            )?;
            objective_tracks_v2_with_pairs(
                obs,
                &pairs,
                &refit_rots,
                translations,
                groups,
                group_index_by_id,
            )
        } else {
            objective_tracks_v2_with_pairs(
                obs,
                &pairs,
                rotations,
                translations,
                groups,
                group_index_by_id,
            )
        }
    };
    let mut changed = false;
    let self_calib = obs.optimize.self_calib.as_str();
    let allow_focal =
        obs.optimize.optimize_lens || matches!(self_calib, "focal" | "focal+dist" | "full");
    let allow_dist =
        obs.optimize.optimize_distortion || matches!(self_calib, "focal+dist" | "full");
    let allow_pp = obs.optimize.optimize_principal_point || matches!(self_calib, "full");

    let mut size_by_group: std::collections::BTreeMap<String, (u32, u32)> =
        std::collections::BTreeMap::new();
    for (idx, gid) in obs.image_lens_group_ids.iter().enumerate() {
        if let Some(sz) = obs.image_sizes.get(idx).copied() {
            size_by_group.entry(gid.clone()).or_insert(sz);
        }
    }

    for gi in 0..groups.len() {
        let group_id = groups[gi].id.clone();
        let (gw, gh) = size_by_group
            .get(&group_id)
            .copied()
            .unwrap_or_else(|| obs.image_sizes.first().copied().unwrap_or((1, 1)));
        let clamps = crate::lens::LensClamps::from_image_size(gw, gh);
        let locks = groups[gi].locks;
        let original = groups[gi].params;
        let original_rs = groups[gi].rolling_shutter;
        let mut best = original;
        let mut best_rs = original_rs;
        // Ensure objective corresponds to `best`.
        groups[gi].params = best;
        groups[gi].rolling_shutter = best_rs;
        let mut best_obj = score(groups, rotations, group_index_by_id)?;

        if allow_focal && !(locks.fx && locks.fy) {
            let base = best.fx.max(1.0);
            // The sweep is isotropic; preserve any existing fx:fy anisotropy
            // (anamorphic start) instead of overwriting fy with an
            // fx-derived square focal. Ratio is 1.0 for the common square
            // case, so existing solves are unchanged.
            let fy_ratio = if best.fx.abs() > 1e-9 {
                best.fy / best.fx
            } else {
                1.0
            };
            let candidates = [0.75, 0.85, 0.95, 1.0, 1.05, 1.15, 1.25].map(|s| base * s);
            // NOTE: no fine-step polish here. With per-candidate rotation
            // refits the rotations can absorb focal scale, so even small
            // accepted steps keep "improving" away from the truth (a fine
            // pass walked a 650px initial focal to 853px past its 750px
            // truth). Focal precision beyond the coarse grid is the sweep's
            // job (closed-form, gauge-free); a joint lens+pose optimizer is
            // the real fix for sub-grid precision (`improvement_backlog.md`).
            for f in candidates {
                let mut trial = best;
                if !locks.fx {
                    trial.fx = f;
                }
                if !locks.fy {
                    trial.fy = f * fy_ratio;
                }
                trial = crate::lens::clamp_lens_params(trial, clamps);
                groups[gi].params = trial;
                let obj = score(groups, rotations, group_index_by_id)?;
                if obj < best_obj {
                    best_obj = obj;
                    best = trial;
                }
            }
            groups[gi].params = best;
        }

        if allow_dist && !(locks.k1 && locks.k2 && locks.k3) {
            let base_k1 = best.k1;
            let base_k2 = best.k2;
            let k1_deltas = [-0.6, -0.4, -0.2, -0.1, 0.0, 0.1, 0.2, 0.4, 0.6];
            let k2_deltas = [-0.3, -0.15, -0.1, 0.0, 0.1, 0.15, 0.3];
            for dk1 in k1_deltas {
                for dk2 in k2_deltas {
                    let k1 = base_k1 + dk1;
                    let k2 = base_k2 + dk2;
                    let mut trial = best;
                    if !locks.k1 {
                        trial.k1 = k1;
                    }
                    if !locks.k2 {
                        trial.k2 = k2;
                    }
                    trial = crate::lens::clamp_lens_params(trial, clamps);
                    groups[gi].params = trial;
                    let obj = score(groups, rotations, group_index_by_id)?;
                    if obj < best_obj {
                        best_obj = obj;
                        best = trial;
                    }
                }
            }
            groups[gi].params = best;
        }

        if allow_pp && !(locks.cx && locks.cy) {
            let base_cx = best.cx;
            let base_cy = best.cy;
            let deltas = [-32.0, -16.0, 0.0, 16.0, 32.0];
            for dx in deltas {
                for dy in deltas {
                    let mut trial = best;
                    if !locks.cx {
                        trial.cx = base_cx + dx;
                    }
                    if !locks.cy {
                        trial.cy = base_cy + dy;
                    }
                    trial = crate::lens::clamp_lens_params(trial, clamps);
                    groups[gi].params = trial;
                    let obj = score(groups, rotations, group_index_by_id)?;
                    if obj < best_obj {
                        best_obj = obj;
                        best = trial;
                    }
                }
            }
            groups[gi].params = best;
        }

        if obs.optimize.optimize_rolling_shutter {
            if let Some(rs0) = best_rs {
                if rs0.enabled {
                    let clamp = |x: f64| x.clamp(-0.5, 0.5);
                    let mut current_best = rs0;

                    // Optimize each axis independently with a small deterministic grid search.
                    for (axis, deltas) in [
                        (
                            "yaw",
                            [-0.15, -0.10, -0.05, -0.02, 0.0, 0.02, 0.05, 0.10, 0.15],
                        ),
                        (
                            "pitch",
                            [-0.15, -0.10, -0.05, -0.02, 0.0, 0.02, 0.05, 0.10, 0.15],
                        ),
                        (
                            "roll",
                            [-0.15, -0.10, -0.05, -0.02, 0.0, 0.02, 0.05, 0.10, 0.15],
                        ),
                    ] {
                        let base = current_best;
                        for d in deltas {
                            let mut trial = base;
                            match axis {
                                "yaw" => trial.yaw_rad = clamp(base.yaw_rad + d),
                                "pitch" => trial.pitch_rad = clamp(base.pitch_rad + d),
                                _ => trial.roll_rad = clamp(base.roll_rad + d),
                            }
                            // Skip non-finite trials (should not happen with clamp).
                            if !(trial.yaw_rad.is_finite()
                                && trial.pitch_rad.is_finite()
                                && trial.roll_rad.is_finite())
                            {
                                continue;
                            }
                            groups[gi].rolling_shutter = Some(trial);
                            let obj = objective_tracks_v2_with_pairs(
                                obs,
                                &pairs,
                                rotations,
                                translations,
                                groups,
                                group_index_by_id,
                            )?;
                            if obj < best_obj {
                                best_obj = obj;
                                best_rs = Some(trial);
                                current_best = trial;
                            }
                        }
                        // Keep the group state consistent with the best so far.
                        groups[gi].rolling_shutter = Some(current_best);
                    }
                }
            }
        }

        if best != original || best_rs != original_rs {
            groups[gi].params = best;
            groups[gi].rolling_shutter = best_rs;
            changed = true;
        } else {
            groups[gi].params = original;
            groups[gi].rolling_shutter = original_rs;
        }
    }
    Ok(changed)
}
