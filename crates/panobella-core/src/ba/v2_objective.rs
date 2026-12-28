//! Objective of the V2 solver: robust reprojection error plus lens regularization,
//! with the viewpoint-correction plane.

use nalgebra::{Matrix3, Vector3};

use crate::lens::{bearing_from_pixel_yup, bearing_to_pixel_yup};
use crate::observations::schema as obs_schema;

#[cfg(test)]
use super::pair_obs::build_pair_obs_from_tracks_v2;
use super::pair_obs::PairObs;
use super::reprojection::{behind_camera_invalid, INVALID_REPROJECTION_ERROR_PX};
use super::v2_camera::{
    lens_params_for_image_v2, rolling_shutter_for_image_v2, rs_apply_for_projection_v2,
    rs_correct_bearing_from_pixel_v2,
};

pub(super) fn reprojection_error_px_for_schema_v2(
    obs: &obs_schema::ObservationsV2,
    rotations: &[Matrix3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    ref_image_idx: usize,
    world_dir: Vector3<f64>,
    o: &obs_schema::ObservationV1,
) -> Result<f64, crate::Error> {
    let j = o.image_idx as usize;
    if j == ref_image_idx {
        return Ok(0.0);
    }
    if j >= rotations.len() {
        return Ok(INVALID_REPROJECTION_ERROR_PX);
    }
    let b_j_pred = rotations[j].transpose() * world_dir;
    let lens_j = lens_params_for_image_v2(obs, j, groups, group_index_by_id);
    if behind_camera_invalid(Some(&lens_j), b_j_pred.z) {
        return Ok(INVALID_REPROJECTION_ERROR_PX);
    }

    let (_w_j, h_j) = obs.image_sizes.get(j).copied().unwrap_or((1, 1));
    let rs_j = rolling_shutter_for_image_v2(obs, j, groups, group_index_by_id);
    let b_j_row = rs_apply_for_projection_v2(rs_j, o.y_px, h_j, b_j_pred);
    if behind_camera_invalid(Some(&lens_j), b_j_row.z) {
        return Ok(INVALID_REPROJECTION_ERROR_PX);
    }

    let Some((u, v)) = bearing_to_pixel_yup(&lens_j, b_j_row) else {
        return Ok(INVALID_REPROJECTION_ERROR_PX);
    };
    let dx = u - o.x_px;
    let dy = v - o.y_px;
    let err = (dx * dx + dy * dy).sqrt();
    Ok(if err.is_finite() {
        err
    } else {
        INVALID_REPROJECTION_ERROR_PX
    })
}

/// Pair-rebuilding convenience wrapper: builds pairs fresh per call. Only the
/// equivalence tests use it since the ADR-0029 addendum hoisted every
/// production caller onto problem-owned pairs
/// (`objective_tracks_v2_with_pairs`); gated `cfg(test)` so the non-test
/// build stays dead-code clean.
#[cfg(test)]
pub(super) fn objective_tracks_v2(
    obs: &obs_schema::ObservationsV2,
    rotations: &[Matrix3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
) -> Result<f64, crate::Error> {
    let pairs = build_pair_obs_from_tracks_v2(obs)?;
    objective_tracks_v2_with_pairs(obs, &pairs, rotations, &[], groups, group_index_by_id)
}

/// Axis of the plane viewpoint correction assumes, or `None` for a scene
/// without viewpoint images.
pub(super) fn viewpoint_plane_axis_v2(obs: &obs_schema::ObservationsV2) -> Option<&str> {
    (!obs.viewpoint_images.is_empty()).then_some(obs.optimize.viewpoint_plane_axis.as_str())
}

/// Direction, in the world frame, from camera `j` to the point camera `i`
/// sees along `wdir`. Viewpoint correction places that point on the plane at
/// +1 along `plane_axis`, so both camera positions count. `None` without a
/// plane or when the ray misses it: the point is then infinitely far away and
/// `wdir` itself is the direction.
pub(super) fn direction_via_plane_v2(
    plane_axis: Option<&str>,
    translations: &[Vector3<f64>],
    i: usize,
    j: usize,
    wdir: Vector3<f64>,
) -> Option<Vector3<f64>> {
    let axis = plane_axis?;
    let position = |idx: usize| {
        translations
            .get(idx)
            .copied()
            .unwrap_or_else(Vector3::zeros)
    };
    let t_i = position(i);
    let (axis_val, t_val) = match axis {
        "x" => (wdir.x, t_i.x),
        "y" => (wdir.y, t_i.y),
        _ => (wdir.z, t_i.z),
    };
    if axis_val.abs() <= 1e-3 {
        return None;
    }
    let d = (1.0 - t_val) / axis_val;
    (d > 0.0).then(|| t_i + wdir * d - position(j))
}

pub(super) fn objective_tracks_v2_with_pairs(
    obs: &obs_schema::ObservationsV2,
    pairs: &[PairObs],
    rotations: &[Matrix3<f64>],
    translations: &[Vector3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
) -> Result<f64, crate::Error> {
    #[derive(Debug, Clone, Copy)]
    enum RobustLoss {
        None,
        Huber { delta_px: f64 },
    }

    impl RobustLoss {
        fn from_str(s: &str) -> Result<Self, crate::Error> {
            // eq_ignore_ascii_case instead of to_ascii_lowercase(): this runs
            // on every objective evaluation, and the lowercase path allocated
            // a String per call. Semantics are identical.
            if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("off") {
                Ok(Self::None)
            } else if s.eq_ignore_ascii_case("huber") {
                Ok(Self::Huber { delta_px: 3.0 })
            } else {
                // Match the adapters.json principle: invalid config is an error,
                // never a silent fallback to a different estimator.
                Err(crate::Error::InvalidControlPoints {
                    message: format!(
                        "unknown optimize.robust_loss '{s}' (supported: none|off|huber)"
                    ),
                })
            }
        }

        // Returns a cost in "px^2-ish" units, scaled so that for small residuals it matches r^2.
        fn cost_px2(self, r_px: f64) -> f64 {
            if !(r_px.is_finite() && r_px >= 0.0) {
                return 1.0e12;
            }
            match self {
                RobustLoss::None => r_px * r_px,
                RobustLoss::Huber { delta_px } => {
                    let d = delta_px.abs().max(1e-6);
                    if r_px <= d {
                        r_px * r_px
                    } else {
                        2.0 * d * r_px - d * d
                    }
                }
            }
        }
    }

    let robust = RobustLoss::from_str(obs.optimize.robust_loss.as_str())?;
    let plane_axis = viewpoint_plane_axis_v2(obs);
    let mut sum = 0.0f64;
    let mut wsum = 0.0f64;
    for p in pairs {
        let i = p.image_i;
        let j = p.image_j;
        let p_i = lens_params_for_image_v2(obs, i, groups, group_index_by_id);

        let (_w_i, h_i) = obs.image_sizes.get(i).copied().unwrap_or((1, 1));
        let rs_i = rolling_shutter_for_image_v2(obs, i, groups, group_index_by_id);
        // A pixel with no invertible preimage (radtan valid-domain guard:
        // fold / dead zone) scores the ADR-0010 invalid sentinel exactly
        // like the LM objective's `invalid_cost` — a folded candidate must
        // be priced out of the coordinate descent, never abort the scoring
        // run with an error.
        let Some(bi_row) = bearing_from_pixel_yup(&p_i, p.point_i[0], p.point_i[1]) else {
            let w = p.weight.max(1e-6);
            sum += w * robust.cost_px2(INVALID_REPROJECTION_ERROR_PX);
            wsum += w;
            continue;
        };
        let bi = rs_correct_bearing_from_pixel_v2(rs_i, p.point_i[1], h_i, bi_row);
        let wdir = rotations[i] * bi;
        let wdir = direction_via_plane_v2(plane_axis, translations, i, j, wdir).unwrap_or(wdir);

        let oi = obs_schema::ObservationV1 {
            image_idx: j as u32,
            point_idx: 0,
            x_px: p.point_j[0],
            y_px: p.point_j[1],
            weight: p.weight,
            enabled: true,
            source: "auto".to_string(),
            user_id: None,
        };
        let err = reprojection_error_px_for_schema_v2(
            obs,
            rotations,
            groups,
            group_index_by_id,
            i,
            wdir,
            &oi,
        )?;
        let w = p.weight.max(1e-6);
        sum += w * robust.cost_px2(err);
        wsum += w;
    }

    let baseline_by_id: std::collections::BTreeMap<&str, crate::lens::LensParams> = obs
        .lens_groups
        .iter()
        .map(|g| (g.id.as_str(), g.params))
        .collect();

    let reg = &obs.optimize.lens_regularization;
    let k_sigma = reg.k_sigma.abs();
    let pp_sigma = reg.pp_sigma_px.abs();
    let f_rel = reg.f_sigma.abs();

    for g in groups {
        if let Some(pr) = g.priors.fx {
            sum += pr.penalty(g.params.fx);
        } else if f_rel > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = (base.fx.abs() * f_rel).max(1.0);
                let z = (g.params.fx - base.fx) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.fy {
            sum += pr.penalty(g.params.fy);
        } else if f_rel > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = (base.fy.abs() * f_rel).max(1.0);
                let z = (g.params.fy - base.fy) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.cx {
            sum += pr.penalty(g.params.cx);
        } else if pp_sigma > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = pp_sigma.max(1e-6);
                let z = (g.params.cx - base.cx) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.cy {
            sum += pr.penalty(g.params.cy);
        } else if pp_sigma > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = pp_sigma.max(1e-6);
                let z = (g.params.cy - base.cy) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.k1 {
            sum += pr.penalty(g.params.k1);
        } else if k_sigma > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = k_sigma.max(1e-9);
                let z = (g.params.k1 - base.k1) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.k2 {
            sum += pr.penalty(g.params.k2);
        } else if k_sigma > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = k_sigma.max(1e-9);
                let z = (g.params.k2 - base.k2) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.k3 {
            sum += pr.penalty(g.params.k3);
        } else if k_sigma > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = k_sigma.max(1e-9);
                let z = (g.params.k3 - base.k3) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.p1 {
            sum += pr.penalty(g.params.p1);
        } else if k_sigma > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = k_sigma.max(1e-9);
                let z = (g.params.p1 - base.p1) / s;
                sum += z * z;
            }
        }
        if let Some(pr) = g.priors.p2 {
            sum += pr.penalty(g.params.p2);
        } else if k_sigma > 0.0 {
            if let Some(base) = baseline_by_id.get(g.id.as_str()).copied() {
                let s = k_sigma.max(1e-9);
                let z = (g.params.p2 - base.p2) / s;
                sum += z * z;
            }
        }
    }

    Ok(if wsum > 0.0 { sum / wsum } else { sum })
}
