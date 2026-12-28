//! Joint lens+pose Levenberg-Marquardt polish (ADR-0010).
//!
//! The V2 coordinate-descent alternation scores lens candidates against stale
//! rotations (gauge coupling: the pose gauge absorbs lens error — the
//! documented mixed-focal divergence), and the per-candidate rotation refits
//! that fix the pure-focal case destabilize strong distortion (the V1 pinhole
//! refit produces garbage fits under distortion; the world-position refit keeps
//! focal/radial gauge coupling — see `optimize_lens_groups_v2`).
//!
//! This module implements the sanctioned fix: a Levenberg-Marquardt pass
//! over (focal scale, k1..k3, rotations) JOINTLY, with the lens
//! regularization terms folded in as residual rows so the lens step cannot
//! trade error into the pose gauge un-penalized.
//!
//! Deterministic by construction: fixed parameter order, fixed
//! numeric-difference steps, sequential evaluation, no parallelism, no
//! randomness.
//!
//! Residual model: the same per-pair bearings→world-dir→radtan projection
//! and the same Huber loss as `objective_tracks_v2`, with z-score
//! regularization rows against the ORIGINAL obs lens baseline as the gauge
//! anchor. The mirror is an approximation in three deliberate ways — the
//! rows are not normalized by the objective's weight sum, the shared focal
//! scale contributes one fx row where the objective adds fx and fy rows, and
//! lens priors are not mirrored — which only shapes the numeric Jacobian:
//! every accept/reject decision and the adoption gate read the REAL
//! objective (`real_cost`), so approximation drift can never adopt a state
//! the caller's metric rejects.
//!
//! Gauge fixing: the root image's rotation is held fixed (the global
//! rotation is unobservable), `optimize.fixed_images` rotations and those of
//! images in locked rig slots are excluded, all of them without
//! `optimize.optimize_poses`, and locked lens parameters (`LensLocks`) are not
//! parameterized. Rolling shutter and principal point stay at their input
//! values (RS estimation remains the coordinate-descent grid's job; cx/cy
//! are locked by default).
//!
//! Parameterization: rotation increments live in the tangent space
//! (R' = exp([ω]×)·R) and are folded into the base rotation on acceptance;
//! the focal is a relative scale over the group's current fx/fy. Folding on
//! acceptance keeps every linearization point small.

use nalgebra::{DMatrix, DVector, Matrix3, Vector3};
use std::collections::BTreeMap;

use crate::lens::{bearing_from_pixel_yup, bearing_to_pixel_yup};
use crate::observations::schema as obs_schema;

use super::pair_obs::{build_pair_obs_from_tracks_v1, observations_v2_to_v1, PairObs};
use super::reprojection::INVALID_REPROJECTION_ERROR_PX;
use super::v2_camera::{rs_apply_for_projection_v2, rs_correct_bearing_from_pixel_v2};
use super::v2_objective::{
    direction_via_plane_v2, objective_tracks_v2_with_pairs, viewpoint_plane_axis_v2,
};
use super::v2_pose::rig_grouping_for_obs_v2;

const HUBER_DELTA_PX: f64 = 3.0;

/// Cost of one invalid pair, exactly as the real objective computes it
/// (robust cost of the 1e6 px sentinel error) — so the polish's internal
/// cost and the adoption metric agree on degenerate geometry.
fn invalid_cost(w: f64, huber: bool) -> f64 {
    if huber {
        w * (2.0 * HUBER_DELTA_PX * INVALID_REPROJECTION_ERROR_PX - HUBER_DELTA_PX * HUBER_DELTA_PX)
    } else {
        w * INVALID_REPROJECTION_ERROR_PX * INVALID_REPROJECTION_ERROR_PX
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ParamKind {
    /// Rotation increment axis for `image` (3 consecutive params per image).
    Rotation { image: usize, axis: usize },
    /// Log focal-scale increment over the current fx/fy.
    FocalScale { group: usize },
    /// Additive k1/k2/k3 increment for the group (`which` 0..3).
    K { group: usize, which: usize },
}

/// Static problem data, built once per polish.
struct JointLmProblem {
    pairs: Vec<PairObs>,
    group_of_image: Vec<usize>,
    image_sizes: Vec<(u32, u32)>,
    params: Vec<ParamKind>,
    /// Regularization anchors: the ORIGINAL `obs.lens_groups`.
    baseline: Vec<crate::lens::LensGroup>,
    clamps: Vec<crate::lens::LensClamps>,
    k_sigma: f64,
    f_sigma: f64,
    huber: bool,
    /// Camera positions, held still by the polish, and the plane they are
    /// measured against (`None` without viewpoint correction).
    translations: Vec<Vector3<f64>>,
    plane_axis: Option<String>,
}

/// Current base state the increment vector acts on.
#[derive(Debug, Clone)]
struct LmState {
    rotations: Vec<Matrix3<f64>>,
    groups: Vec<crate::lens::LensGroup>,
}

fn exp_so3(w: &Vector3<f64>) -> Matrix3<f64> {
    let theta = w.norm();
    if theta < 1e-12 {
        return Matrix3::identity();
    }
    let axis = w / theta;
    let c = theta.cos();
    let s = theta.sin();
    let kx = Matrix3::new(
        0.0, -axis.z, axis.y, axis.z, 0.0, -axis.x, -axis.y, axis.x, 0.0,
    );
    Matrix3::identity() + s * kx + (1.0 - c) * kx * kx
}

impl JointLmProblem {
    fn build(
        obs: &obs_schema::ObservationsV2,
        translations: &[Vector3<f64>],
        groups: &[crate::lens::LensGroup],
        group_index_by_id: &BTreeMap<String, usize>,
        root: usize,
        allow_focal: bool,
        allow_dist: bool,
    ) -> Result<Self, crate::Error> {
        let pairs = build_pair_obs_from_tracks_v1(&observations_v2_to_v1(obs))?;
        // An image in a locked rig slot turns only with its station, which has
        // no parameter here.
        let (_, _, locked_slot, _) = rig_grouping_for_obs_v2(obs);
        let mut params = Vec::new();
        for i in 0..obs.image_sizes.len() {
            if !obs.optimize.optimize_poses
                || i == root
                || obs.optimize.fixed_images.contains(&(i as u32))
                || locked_slot.get(i).is_some_and(Option::is_some)
            {
                continue;
            }
            for axis in 0..3 {
                params.push(ParamKind::Rotation { image: i, axis });
            }
        }
        for (gi, g) in groups.iter().enumerate() {
            if allow_focal && !(g.locks.fx && g.locks.fy) {
                params.push(ParamKind::FocalScale { group: gi });
            }
            if allow_dist {
                for (which, locked) in [g.locks.k1, g.locks.k2, g.locks.k3].iter().enumerate() {
                    if !locked {
                        params.push(ParamKind::K { group: gi, which });
                    }
                }
            }
        }
        let clamps = groups
            .iter()
            .map(|group| {
                let (w, h) = obs
                    .image_lens_group_ids
                    .iter()
                    .zip(&obs.image_sizes)
                    .filter(|(id, _)| **id == group.id)
                    .fold((1, 1), |(w, h), (_, &(iw, ih))| (w.max(iw), h.max(ih)));
                crate::lens::LensClamps::from_image_size(w, h)
            })
            .collect();
        let reg = &obs.optimize.lens_regularization;
        Ok(Self {
            pairs,
            group_of_image: obs
                .image_lens_group_ids
                .iter()
                .map(|gid| group_index_by_id.get(gid).copied().unwrap_or(0))
                .collect(),
            image_sizes: obs.image_sizes.clone(),
            params,
            baseline: obs.lens_groups.clone(),
            clamps,
            k_sigma: reg.k_sigma.abs(),
            f_sigma: reg.f_sigma.abs(),
            huber: obs.optimize.robust_loss.eq_ignore_ascii_case("huber"),
            translations: translations.to_vec(),
            plane_axis: viewpoint_plane_axis_v2(obs).map(str::to_string),
        })
    }

    /// Direction from camera `j` to what camera `i` sees along `wdir`.
    fn seen_from(&self, i: usize, j: usize, wdir: Vector3<f64>) -> Vector3<f64> {
        let axis = self.plane_axis.as_deref();
        direction_via_plane_v2(axis, &self.translations, i, j, wdir).unwrap_or(wdir)
    }

    /// Trial groups for the increment vector `x`.
    fn trial_groups(&self, state: &LmState, x: &[f64]) -> Vec<crate::lens::LensGroup> {
        let mut groups = state.groups.clone();
        for (p, value) in self.params.iter().zip(x.iter()) {
            match p {
                ParamKind::Rotation { .. } => {}
                ParamKind::FocalScale { group } => {
                    let g = &mut groups[*group];
                    let base = state.groups[*group].params;
                    let clamps = self.clamps[*group];
                    if !g.locks.fx {
                        g.params.fx =
                            (base.fx * value.exp()).clamp(clamps.f_min_px, clamps.f_max_px);
                    }
                    if !g.locks.fy {
                        g.params.fy =
                            (base.fy * value.exp()).clamp(clamps.f_min_px, clamps.f_max_px);
                    }
                }
                ParamKind::K { group, which } => {
                    let g = &mut groups[*group];
                    let base = state.groups[*group].params;
                    let current = match which {
                        0 => base.k1,
                        1 => base.k2,
                        _ => base.k3,
                    };
                    let limit = self.clamps[*group].k_abs_max;
                    let v = (current + value).clamp(-limit, limit);
                    match which {
                        0 => g.params.k1 = v,
                        1 => g.params.k2 = v,
                        _ => g.params.k3 = v,
                    }
                }
            }
        }
        groups
    }

    fn trial_rotations(&self, state: &LmState, x: &[f64]) -> Vec<Matrix3<f64>> {
        let mut rotations = state.rotations.clone();
        for (p, value) in self.params.iter().zip(x.iter()) {
            if let ParamKind::Rotation { image, axis } = p {
                let mut w = Vector3::zeros();
                w[*axis] = *value;
                rotations[*image] = exp_so3(&w) * rotations[*image];
            }
        }
        rotations
    }

    /// Full residual vector: per-pair (dx, dy) rows (sqrt-weighted; invalid
    /// geometry contributes the sentinel cost and two zero rows) plus the
    /// regularization z-score rows. The returned cost approximates
    /// `objective_tracks_v2` (see the module doc for the deliberate gaps);
    /// decisions never read it — `real_cost` does.
    fn residuals(&self, state: &LmState, x: &[f64]) -> (Vec<f64>, f64, Vec<bool>) {
        let rotations = self.trial_rotations(state, x);
        let groups = self.trial_groups(state, x);
        let mut rows: Vec<f64> = Vec::with_capacity(self.pairs.len() * 2 + self.params.len());
        let mut cost = 0.0f64;
        let mut valid = Vec::with_capacity(self.pairs.len());

        for p in &self.pairs {
            let row = rows.len();
            rows.extend([0.0, 0.0]);
            valid.push(false);
            let i = p.image_i;
            let j = p.image_j;
            let params_for = |idx: usize| -> crate::lens::LensParams {
                groups
                    .get(self.group_of_image.get(idx).copied().unwrap_or(0))
                    .map(|g| g.params)
                    .unwrap_or_else(|| crate::lens::LensParams::from_image_size_default(1, 1))
            };
            let rs_for = |idx: usize| -> Option<&crate::lens::RollingShutterParamsV1> {
                groups
                    .get(self.group_of_image.get(idx).copied().unwrap_or(0))
                    .and_then(|g| g.rolling_shutter.as_ref())
                    .filter(|rs| !rs.is_effectively_disabled())
            };

            let p_i = params_for(i);
            let (_w_i, h_i) = self.image_sizes.get(i).copied().unwrap_or((1, 1));
            // ADR-0011 frame boundary: the rotations are solver-world y-up,
            // so the pixel→bearing and bearing→pixel conversions must cross
            // the y-up boundary exactly like `objective_tracks_v2` does. The
            // raw y-down lens helpers here built the numeric Jacobian of a
            // mirror-conjugated model (pitch/roll gradients inverted except
            // under pure yaw), stalling the polish against the real_cost
            // gate on any scene with non-trivial pitch/roll.
            let Some(bi_row) = bearing_from_pixel_yup(&p_i, p.point_i[0], p.point_i[1]) else {
                // Same sentinel the real objective assigns (cost_px2 of the
                // 1e6 px invalid error). Fixed zero rows keep pair identities stable.
                cost += invalid_cost(p.weight, self.huber);
                continue;
            };
            let bi = rs_correct_bearing_from_pixel_v2(rs_for(i), p.point_i[1], h_i, bi_row);
            let wdir = self.seen_from(i, j, rotations[i] * bi);

            let b_j_pred = rotations[j].transpose() * wdir;
            let (_w_j, h_j) = self.image_sizes.get(j).copied().unwrap_or((1, 1));
            let b_j_row = rs_apply_for_projection_v2(rs_for(j), p.point_j[1], h_j, b_j_pred);
            // The model-dispatching projection carries its own behind-camera
            // (radtan z <= 1e-9) / image-circle (fisheye θ > fov/2) culls, so
            // no extra pre-guard here: a >180° fisheye legitimately projects
            // bearings past z = 0.
            let projected = bearing_to_pixel_yup(&params_for(j), b_j_row);
            match projected {
                Some((u, v)) if u.is_finite() && v.is_finite() => {
                    let dx = u - p.point_j[0];
                    let dy = v - p.point_j[1];
                    let r = (dx * dx + dy * dy).sqrt();
                    let w = p.weight.max(1e-6);
                    // The Jacobian differentiates the rows including this
                    // scale, so their squared length has to be the cost
                    // itself. The usual frozen-weight scale (delta / r) would
                    // give outliers half the slope they have in the
                    // objective.
                    let (weighted_cost, sw) = if self.huber && r > HUBER_DELTA_PX {
                        let rho = 2.0 * HUBER_DELTA_PX * r - HUBER_DELTA_PX * HUBER_DELTA_PX;
                        (w * rho, (w * rho).sqrt() / r)
                    } else {
                        (w * r * r, w.sqrt())
                    };
                    cost += weighted_cost;
                    rows[row] = sw * dx;
                    rows[row + 1] = sw * dy;
                    *valid.last_mut().unwrap() = true;
                }
                _ => {
                    cost += invalid_cost(p.weight, self.huber);
                }
            }
        }

        // Regularization rows: z-scores of the trial lens values against the
        // ORIGINAL obs baseline — the gauge anchor for the lens step. A sigma
        // of zero turns the term off, as in the objective.
        for p in &self.params {
            let z = match p {
                ParamKind::Rotation { .. } => continue,
                ParamKind::FocalScale { .. } if self.f_sigma == 0.0 => continue,
                ParamKind::K { .. } if self.k_sigma == 0.0 => continue,
                ParamKind::FocalScale { group } => {
                    let base = state.groups[*group].params;
                    let fx = groups[*group].params.fx;
                    let baseline = self
                        .baseline
                        .get(*group)
                        .map(|g| g.params.fx)
                        .unwrap_or(base.fx);
                    let sigma = (baseline.abs() * self.f_sigma).max(1.0);
                    (fx - baseline) / sigma
                }
                ParamKind::K { group, which } => {
                    let base = state.groups[*group].params;
                    let trial = groups[*group].params;
                    let v = match which {
                        0 => trial.k1,
                        1 => trial.k2,
                        _ => trial.k3,
                    };
                    let baseline = self.baseline.get(*group).map(|g| g.params).unwrap_or(base);
                    let sigma = self.k_sigma.max(1e-9);
                    let baseline_k = match which {
                        0 => baseline.k1,
                        1 => baseline.k2,
                        _ => baseline.k3,
                    };
                    (v - baseline_k) / sigma
                }
            };
            cost += z * z;
            rows.push(z);
        }
        (rows, cost, valid)
    }

    /// The REAL objective (`objective_tracks_v2`) at the trial point — the
    /// descent target. The residual rows approximate its curvature for
    /// the Jacobian, but the accepted/rejected decision and the adoption
    /// gate both read this, so a Huber-approximation drift can never walk
    /// the polish away from the metric the caller trusts.
    ///
    /// Lends the pairs built once in [`Self::build`] (ADR-0029 addendum):
    /// pairs are a pure function of `obs`, so this is bit-identical to the
    /// pair-rebuilding `objective_tracks_v2` while avoiding a full
    /// observation-vec clone per trial point (tens of calls per polish).
    fn real_cost(
        &self,
        obs: &obs_schema::ObservationsV2,
        state: &LmState,
        x: &[f64],
        group_index_by_id: &std::collections::BTreeMap<String, usize>,
    ) -> Result<f64, crate::Error> {
        let rotations = self.trial_rotations(state, x);
        let groups = self.trial_groups(state, x);
        objective_tracks_v2_with_pairs(
            obs,
            &self.pairs,
            &rotations,
            &self.translations,
            &groups,
            group_index_by_id,
        )
    }

    /// Plain (non-robust) mean reprojection error over pairs, invalid pairs
    /// counted at the 1e6 sentinel — the calibration-quality metric the
    /// suites assert on.
    fn plain_mean_error(&self, state: &LmState) -> f64 {
        let rotations = &state.rotations;
        let groups = &state.groups;
        let params_for = |idx: usize| -> crate::lens::LensParams {
            groups
                .get(self.group_of_image.get(idx).copied().unwrap_or(0))
                .map(|g| g.params)
                .unwrap_or_else(|| crate::lens::LensParams::from_image_size_default(1, 1))
        };
        let rs_for = |idx: usize| -> Option<&crate::lens::RollingShutterParamsV1> {
            groups
                .get(self.group_of_image.get(idx).copied().unwrap_or(0))
                .and_then(|g| g.rolling_shutter.as_ref())
                .filter(|rs| !rs.is_effectively_disabled())
        };
        let mut sum = 0.0f64;
        for p in &self.pairs {
            let i = p.image_i;
            let j = p.image_j;
            let p_i = params_for(i);
            let (_w_i, h_i) = self.image_sizes.get(i).copied().unwrap_or((1, 1));
            // ADR-0011 y-up boundary — see the residuals() comment.
            let Some(bi_row) = bearing_from_pixel_yup(&p_i, p.point_i[0], p.point_i[1]) else {
                sum += INVALID_REPROJECTION_ERROR_PX;
                continue;
            };
            let bi = rs_correct_bearing_from_pixel_v2(rs_for(i), p.point_i[1], h_i, bi_row);
            let wdir = self.seen_from(i, j, rotations[i] * bi);
            let b_j_pred = rotations[j].transpose() * wdir;
            let (_w_j, h_j) = self.image_sizes.get(j).copied().unwrap_or((1, 1));
            let b_j_row = rs_apply_for_projection_v2(rs_for(j), p.point_j[1], h_j, b_j_pred);
            // See the cost() projection comment: the dispatching projection
            // owns the behind-camera / image-circle culls.
            let err = match bearing_to_pixel_yup(&params_for(j), b_j_row) {
                Some((u, v)) if u.is_finite() && v.is_finite() => {
                    ((u - p.point_j[0]).powi(2) + (v - p.point_j[1]).powi(2)).sqrt()
                }
                _ => INVALID_REPROJECTION_ERROR_PX,
            };
            sum += err;
        }
        sum / self.pairs.len().max(1) as f64
    }
}

/// One LM iteration: numeric Jacobian (central differences, 2·n residual
/// evaluations), damped normal equations, SVD solve.
fn lm_step(problem: &JointLmProblem, state: &LmState, x: &[f64], mu: f64) -> Option<Vec<f64>> {
    let n = x.len();
    let (r0, _, valid0) = problem.residuals(state, x);
    let m = r0.len();
    let mut j = DMatrix::zeros(m, n);
    for p in 0..n {
        let h = match problem.params[p] {
            ParamKind::Rotation { .. } | ParamKind::K { .. } => 1e-6,
            ParamKind::FocalScale { .. } => 1e-7,
        };
        let mut xp = x.to_vec();
        xp[p] += h;
        let (rp, _, validp) = problem.residuals(state, &xp);
        let mut xm = x.to_vec();
        xm[p] -= h;
        let (rm, _, validm) = problem.residuals(state, &xm);
        for k in 0..m {
            // Culling can change at a perturbation boundary. Do not
            // differentiate a different correspondence or the invalid sentinel.
            let pair = k / 2;
            if pair < valid0.len() && !(valid0[pair] && validp[pair] && validm[pair]) {
                continue;
            }
            j[(k, p)] = (rp[k] - rm[k]) / (2.0 * h);
        }
    }
    let jtj = j.transpose() * &j;
    let jtr = j.transpose() * DVector::from_vec(r0);
    let mut damped = jtj.clone();
    for i in 0..n {
        damped[(i, i)] += mu * jtj[(i, i)].abs().max(1e-8);
    }
    let svd = damped.svd(true, true);
    let rhs: DVector<f64> = -jtr;
    match svd.solve(&rhs, 1e-12) {
        Ok(delta) => {
            let mut new_x = x.to_vec();
            for (a, b) in new_x.iter_mut().zip(delta.iter()) {
                *a += *b;
            }
            Some(new_x)
        }
        Err(_) => None,
    }
}

/// Polish result: polished rotations + polished lens groups.
pub(super) type JointLmPolishResult = (Vec<Matrix3<f64>>, Vec<crate::lens::LensGroup>);

/// Run the joint LM polish. Returns `None` when there is nothing to
/// parameterize or the polish never lowers the objective — the caller keeps
/// its input unchanged in that case.
pub(super) fn joint_lm_polish(
    obs: &obs_schema::ObservationsV2,
    rotations: &[Matrix3<f64>],
    translations: &[Vector3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    root: usize,
    max_iters: u32,
) -> Result<Option<JointLmPolishResult>, crate::Error> {
    let problem = JointLmProblem::build(
        obs,
        translations,
        groups,
        group_index_by_id,
        root,
        /* allow_focal */ true,
        /* allow_dist */ true,
    )?;
    if problem.params.is_empty() || problem.pairs.is_empty() {
        return Ok(None);
    }
    let mut state = LmState {
        rotations: rotations.to_vec(),
        groups: groups.to_vec(),
    };
    // The increment vector starts at zero and stays small: accepted steps
    // fold into the base state and the vector re-zeroes.
    let mut x = vec![0.0f64; problem.params.len()];
    // Trial-group ids never change (clones of the input groups), so one
    // index map serves every real_cost call.
    let mut cost = problem.real_cost(obs, &state, &x, group_index_by_id)?;
    let initial_cost = cost;
    let mut mu = 1e-3f64;

    tracing::debug!(
        "[joint-lm] params={} pairs={} initial_cost={:.3}",
        problem.params.len(),
        problem.pairs.len(),
        initial_cost
    );
    for _ in 0..max_iters.max(1) {
        let Some(new_x) = lm_step(&problem, &state, &x, mu) else {
            tracing::debug!("[joint-lm] svd solve failed at mu={mu}");
            break;
        };
        let new_cost = problem.real_cost(obs, &state, &new_x, group_index_by_id)?;
        tracing::debug!("[joint-lm] iter cost={cost:.3} -> new_cost={new_cost:.3} mu={mu}");
        if new_cost < cost {
            let improvement = cost - new_cost;
            state = LmState {
                rotations: problem.trial_rotations(&state, &new_x),
                groups: problem.trial_groups(&state, &new_x),
            };
            x = vec![0.0f64; problem.params.len()];
            cost = new_cost;
            mu = (mu / 3.0).max(1e-12);
            if improvement <= 1e-10 * cost.max(1.0) {
                break;
            }
        } else {
            mu *= 5.0;
            if mu > 1e10 {
                break;
            }
        }
    }

    let proxy_adopted = cost < initial_cost - 1e-9 * initial_cost.abs().max(1.0);
    tracing::debug!(
        "[joint-lm] final cost={cost:.3} initial={initial_cost:.3} proxy_adopted={proxy_adopted}"
    );
    if cost >= initial_cost - 1e-9 * initial_cost.abs().max(1.0) {
        return Ok(None);
    }
    // Adoption gate: the plain mean reprojection error must improve too —
    // the robust objective alone can prefer states that trade a mean
    // regression for outlier saturation (observed on the strong-distortion
    // fixture during development).
    let group_index: BTreeMap<String, usize> = state
        .groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.clone(), i))
        .collect();
    // Same problem-owned pairs for both gate endpoints (pure function of
    // `obs`; see `real_cost`).
    let real_before = objective_tracks_v2_with_pairs(
        obs,
        &problem.pairs,
        rotations,
        translations,
        groups,
        group_index_by_id,
    )?;
    let real_after = objective_tracks_v2_with_pairs(
        obs,
        &problem.pairs,
        &state.rotations,
        translations,
        &state.groups,
        &group_index,
    )?;
    let mean_before = problem.plain_mean_error(&LmState {
        rotations: rotations.to_vec(),
        groups: groups.to_vec(),
    });
    let mean_after = problem.plain_mean_error(&state);
    if real_after < real_before && mean_after < mean_before {
        Ok(Some((state.rotations, state.groups)))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ba::v2_objective::objective_tracks_v2;

    #[test]
    fn invalid_cost_matches_the_real_objective_sentinel() {
        // The sentinel lesson (ADR-0010): a 1e6-constant proxy let the LM
        // walk the focal to its clamp while "reducing" cost. The polish's
        // internal sentinel must equal what objective_tracks_v2's cost_px2
        // assigns to the 1e6 px invalid error, for both losses.
        let w = 1.7f64;
        let none_loss = w * INVALID_REPROJECTION_ERROR_PX * INVALID_REPROJECTION_ERROR_PX;
        let huber_loss = w
            * (2.0 * HUBER_DELTA_PX * INVALID_REPROJECTION_ERROR_PX
                - HUBER_DELTA_PX * HUBER_DELTA_PX);
        assert_eq!(invalid_cost(w, false), none_loss);
        assert_eq!(invalid_cost(w, true), huber_loss);
    }

    /// Builds a two-image, single-pair observation whose pair projects
    /// behind image 1 (rotated 180° in yaw), so `objective_tracks_v2` must
    /// score it entirely at the invalid-pair sentinel.
    fn behind_camera_pair_obs(robust_loss: &str) -> crate::observations::schema::ObservationsV2 {
        use crate::euler::rotation_matrix_from_yaw_pitch_roll_deg;
        let mut obs = crate::observations::schema::ObservationsV2 {
            version: 2,
            observations: vec![
                crate::observations::schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 32.0,
                    y_px: 24.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                crate::observations::schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 32.0,
                    y_px: 24.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(64, 48), (64, 48)],
            initial_cameras: vec![
                crate::types::CameraPose {
                    rotation: rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0),
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                crate::types::CameraPose {
                    rotation: rotation_matrix_from_yaw_pitch_roll_deg(180.0, 0.0, 0.0),
                    focal_length_px: 100.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: crate::lens::LensParams::from_image_size_default(64, 48),
                locks: crate::lens::LensLocks::default(),
                priors: Default::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: Default::default(),
            viewpoint_images: Vec::new(),
            rig: None,
        };
        obs.optimize.robust_loss = robust_loss.to_string();
        obs
    }

    #[test]
    fn sentinel_cost_is_pinned_to_objective_tracks_v2_for_both_losses() {
        // The formula test above can only drift in step with a copy of
        // itself, so this pins invalid_cost against the REAL objective: a
        // single behind-camera pair must score exactly the sentinel for the
        // Huber and the plain loss.
        let mut index = std::collections::BTreeMap::new();
        index.insert("lg0".to_string(), 0usize);
        for (loss, huber) in [("huber", true), ("none", false)] {
            let obs = behind_camera_pair_obs(loss);
            let rotations = vec![
                nalgebra::Matrix3::from(crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                    0.0, 0.0, 0.0,
                )),
                nalgebra::Matrix3::from(crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                    180.0, 0.0, 0.0,
                )),
            ];
            let groups = obs.lens_groups.clone();
            let objective = objective_tracks_v2(&obs, &rotations, &groups, &index).unwrap();
            assert_eq!(objective, invalid_cost(1.0, huber), "loss={loss}");
        }
    }

    /// ADR-0029 addendum hoist: `real_cost` lends the problem's pairs instead
    /// of letting `objective_tracks_v2` rebuild them per trial point. Pairs
    /// are a pure function of `obs`, so the two must agree bit-for-bit on a
    /// real (projectable) and a degenerate (behind-camera) fixture. FocalScale
    /// increments are zero (identity), so the trial state equals the base.
    #[test]
    fn real_cost_matches_the_pair_rebuilding_objective() {
        let mut index = std::collections::BTreeMap::new();
        index.insert("lg0".to_string(), 0usize);
        for loss in ["huber", "none"] {
            let mut obs = behind_camera_pair_obs(loss);
            // Intrinsics appropriate to the actual 64x48 fixture.
            obs.lens_groups[0].params.fx = 100.0;
            obs.lens_groups[0].params.fy = 100.0;
            let rotations = vec![
                nalgebra::Matrix3::from(crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                    0.0, 0.0, 0.0,
                )),
                nalgebra::Matrix3::from(crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                    180.0, 0.0, 0.0,
                )),
            ];
            let groups = obs.lens_groups.clone();
            let problem = JointLmProblem::build(&obs, &[], &groups, &index, 0, true, true).unwrap();
            // Zero increments must preserve the current state.
            let x: Vec<f64> = problem
                .params
                .iter()
                .map(|kind| match kind {
                    ParamKind::FocalScale { .. } => 0.0,
                    _ => 0.0,
                })
                .collect();
            let state = LmState {
                rotations: rotations.clone(),
                groups: groups.clone(),
            };
            // Degenerate behind-camera pair: both read the sentinel.
            assert_eq!(
                problem.real_cost(&obs, &state, &x, &index).unwrap(),
                objective_tracks_v2(&obs, &rotations, &groups, &index).unwrap(),
                "loss={loss}"
            );
        }

        // A projectable pair with a perturbed trial state: same agreement.
        let mut obs = behind_camera_pair_obs("huber");
        obs.initial_cameras[1].rotation =
            crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0);
        obs.observations[1].x_px = 33.5;
        obs.lens_groups[0].params.fx = 100.0;
        obs.lens_groups[0].params.fy = 100.0;
        let rotations = vec![nalgebra::Matrix3::identity(), nalgebra::Matrix3::identity()];
        let groups = obs.lens_groups.clone();
        let problem = JointLmProblem::build(&obs, &[], &groups, &index, 0, true, true).unwrap();
        let state = LmState {
            rotations: rotations.clone(),
            groups: groups.clone(),
        };
        // Perturb the increments so the trial state differs from the base
        // (log focal scale stays near zero).
        let x: Vec<f64> = problem
            .params
            .iter()
            .enumerate()
            .map(|(p, kind)| match kind {
                ParamKind::Rotation { .. } => 1e-4 * (p as f64),
                ParamKind::FocalScale { .. } => 1e-4,
                ParamKind::K { .. } => 1e-5,
            })
            .collect();
        assert_eq!(
            problem.real_cost(&obs, &state, &x, &index).unwrap(),
            {
                let rots = problem.trial_rotations(&state, &x);
                let gs = problem.trial_groups(&state, &x);
                objective_tracks_v2(&obs, &rots, &gs, &index).unwrap()
            },
            "perturbed trial state"
        );
    }

    #[test]
    fn zero_increment_preserves_current_lens_at_small_and_full_resolution() {
        for (w, h, focal) in [(64, 48, 100.0), (6000, 4000, 12000.0)] {
            let mut obs = behind_camera_pair_obs("huber");
            obs.image_sizes = vec![(w, h); 2];
            obs.lens_groups[0].params.fx = focal;
            obs.lens_groups[0].params.fy = focal * 0.9;
            obs.lens_groups[0].params.k1 = -0.1;
            obs.lens_groups[0].params.k2 = 0.02;
            let groups = obs.lens_groups.clone();
            let index = BTreeMap::from([("lg0".into(), 0)]);
            let problem = JointLmProblem::build(&obs, &[], &groups, &index, 0, true, true).unwrap();
            let state = LmState {
                rotations: vec![Matrix3::identity(); 2],
                groups,
            };
            let trial = problem.trial_groups(&state, &vec![0.0; problem.params.len()]);
            assert_eq!(trial[0].params, state.groups[0].params);
        }
    }

    #[test]
    fn jacobian_keeps_pair_rows_stable_across_projection_culling() {
        let mut obs = behind_camera_pair_obs("none");
        // The predicted ray lies at the pinhole's z=1e-9 cull boundary;
        // central differences put it on opposite sides.
        obs.observations[0].x_px = obs.lens_groups[0].params.cx;
        obs.observations[0].y_px = obs.lens_groups[0].params.cy;
        let rotations = vec![
            Matrix3::identity(),
            Matrix3::from(crate::euler::rotation_matrix_from_yaw_pitch_roll_deg(
                90.0 - 1e-7,
                0.0,
                0.0,
            )),
        ];
        let groups = obs.lens_groups.clone();
        let index = BTreeMap::from([("lg0".into(), 0)]);
        let problem = JointLmProblem::build(&obs, &[], &groups, &index, 0, false, false).unwrap();
        let state = LmState { rotations, groups };
        let x = vec![0.0; problem.params.len()];
        let (r0, _, _) = problem.residuals(&state, &x);
        let mut xp = x.clone();
        xp[1] = 1e-6;
        let (rp, _, _) = problem.residuals(&state, &xp);
        assert_eq!(r0.len(), rp.len());
        assert!(lm_step(&problem, &state, &x, 1e-3).is_some());
    }

    /// The step follows the slope of the squared rows, so with an outlier it
    /// has to be the slope of the Huber cost, not a fraction of it.
    #[test]
    fn rows_have_the_slope_of_the_real_cost_with_outliers() {
        for dx in [0.3, 1.5, 12.0] {
            let mut obs = behind_camera_pair_obs("huber");
            obs.observations[1].x_px += dx;
            obs.optimize.lens_regularization.f_sigma = 0.0;
            obs.optimize.lens_regularization.k_sigma = 0.0;
            let groups = obs.lens_groups.clone();
            let index = BTreeMap::from([("lg0".into(), 0)]);
            let problem = JointLmProblem::build(&obs, &[], &groups, &index, 0, true, true).unwrap();
            let state = LmState {
                rotations: vec![Matrix3::identity(); 2],
                groups,
            };
            let real = |x: &[f64]| problem.real_cost(&obs, &state, x, &index).unwrap();
            let rows = |x: &[f64]| -> f64 {
                let (rows, _, _) = problem.residuals(&state, x);
                rows.iter().map(|r| r * r).sum()
            };
            // Off the starting lens, where a prior that is turned off would show.
            let x = vec![1e-3; problem.params.len()];
            assert!((rows(&x) - real(&x)).abs() < 1e-9 * real(&x), "dx {dx}");
            for p in 0..x.len() {
                let slope = |f: &dyn Fn(&[f64]) -> f64| {
                    let (mut lo, mut hi) = (x.clone(), x.clone());
                    lo[p] -= 1e-6;
                    hi[p] += 1e-6;
                    (f(&hi) - f(&lo)) / 2e-6
                };
                let (got, want) = (slope(&rows), slope(&real));
                assert!(
                    (got - want).abs() <= 1e-5 * (1.0 + want.abs()),
                    "dx {dx}, {:?}: slope {got}, cost {want}",
                    problem.params[p]
                );
            }
        }
    }

    #[test]
    fn fully_fixed_scene_has_nothing_to_parameterize() {
        // Two images with all rotations fixed (root + fixed_images) and all
        // lens parameters locked: the parameterization is empty → the polish
        // is a no-op, not an error.
        use crate::euler::rotation_matrix_from_yaw_pitch_roll_deg;
        let identity = rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0);
        let cam = || crate::types::CameraPose {
            rotation: identity,
            focal_length_px: 100.0,
            lens: None,
            ca: None,
            translation: None,
        };
        let mut obs = crate::observations::schema::ObservationsV2 {
            version: 2,
            observations: vec![
                crate::observations::schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 32.0,
                    y_px: 24.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                crate::observations::schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 34.0,
                    y_px: 24.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(64, 48), (64, 48)],
            initial_cameras: vec![cam(), cam()],
            lens_groups: Vec::new(),
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: Default::default(),
            viewpoint_images: Vec::new(),
            rig: None,
        };
        obs.optimize.fixed_images = vec![1];
        obs.lens_groups = vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: crate::lens::LensParams::from_image_size_default(64, 48),
            locks: crate::lens::LensLocks {
                fx: true,
                fy: true,
                cx: true,
                cy: true,
                k1: true,
                k2: true,
                k3: true,
                p1: true,
                p2: true,
            },
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }];
        let rotations = vec![nalgebra::Matrix3::identity(), nalgebra::Matrix3::identity()];
        let groups = obs.lens_groups.clone();
        let mut index = std::collections::BTreeMap::new();
        index.insert("lg0".to_string(), 0usize);
        let result = joint_lm_polish(&obs, &rotations, &[], &groups, &index, 0, 5).unwrap();
        assert!(result.is_none());
    }
    /// Frame regression (ADR-0011): `plain_mean_error` and the residual rows
    /// must evaluate the SAME model as the real objective — solver-world
    /// y-up rotations crossing the y-negation at the lens boundary. The
    /// fixtures above use identity/180°-yaw rotations with centre-row points,
    /// where the y-down lens helpers happen to agree; a pitched pair with an
    /// off-centre-row point separates the two frames.
    #[test]
    fn plain_mean_error_matches_the_yup_objective_frame() {
        use crate::euler::rotation_matrix_from_yaw_pitch_roll_deg;
        let mut obs = behind_camera_pair_obs("huber");
        obs.initial_cameras[1].rotation = rotation_matrix_from_yaw_pitch_roll_deg(0.0, 8.0, 0.0);
        obs.observations[1].x_px = 33.5;
        // Off the horizontal centre line: the y frame only matters away from
        // y = h/2 (the negation is a no-op there).
        obs.observations[1].y_px = 10.0;
        obs.lens_groups[0].params.fx = 100.0;
        obs.lens_groups[0].params.fy = 100.0;

        let rotations = vec![
            nalgebra::Matrix3::from(rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0)),
            nalgebra::Matrix3::from(rotation_matrix_from_yaw_pitch_roll_deg(0.0, 8.0, 0.0)),
        ];
        let groups = obs.lens_groups.clone();
        let mut index = std::collections::BTreeMap::new();
        index.insert("lg0".to_string(), 0usize);
        let problem = JointLmProblem::build(&obs, &[], &groups, &index, 0, true, true).unwrap();
        let state = LmState {
            rotations: rotations.clone(),
            groups: groups.clone(),
        };

        // Independent oracle: recompute every pair's error with the
        // ADR-0011 boundary helpers (the real objective's frame). Under the
        // old y-down lens helpers the pitched pair's error differs
        // materially, so this pins the frame, not the implementation.
        let params = &groups[0].params;
        let mut sum = 0.0f64;
        for p in &problem.pairs {
            let err = match bearing_from_pixel_yup(params, p.point_i[0], p.point_i[1]) {
                Some(b_i) => {
                    let w = state.rotations[p.image_i] * b_i;
                    let b_pred = state.rotations[p.image_j].transpose() * w;
                    match bearing_to_pixel_yup(params, b_pred) {
                        Some((u, v)) if u.is_finite() && v.is_finite() => {
                            ((u - p.point_j[0]).powi(2) + (v - p.point_j[1]).powi(2)).sqrt()
                        }
                        _ => INVALID_REPROJECTION_ERROR_PX,
                    }
                }
                None => INVALID_REPROJECTION_ERROR_PX,
            };
            sum += err;
        }
        let expected = sum / problem.pairs.len().max(1) as f64;
        assert!(
            expected < 1e6,
            "at least the pitched pair must project in the oracle: {expected}"
        );
        assert_eq!(
            problem.plain_mean_error(&state),
            expected,
            "plain_mean_error must evaluate the y-up objective frame"
        );
    }
}
