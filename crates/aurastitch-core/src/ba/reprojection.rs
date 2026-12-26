//! Reprojection error of the rotation-only (V1) model, and the sentinel both
//! metrics give a point that cannot be projected.

use nalgebra::{Matrix3, Vector3};

use crate::lens::bearing_to_pixel_yup;
use crate::observations::schema as obs_schema;
use crate::types::{Observation, ObservationsV1};

use super::geometry::{bearing_to_pixel_pinhole_yup, camera_bearing};

/// Sentinel error (px) for observations that cannot be projected: behind the
/// camera, out of lens range, or non-finite. Shared by the V1 and V2 metrics so
/// behind-camera points can never *reduce* a mean by being scored 0.0.
pub(crate) const INVALID_REPROJECTION_ERROR_PX: f64 = 1.0e6;

/// Threshold at or above which an error is treated as the invalid sentinel
/// when counting degenerate observations for warning stats.
pub(super) const INVALID_REPROJECTION_THRESHOLD_PX: f64 = 1.0e5;

/// The behind-camera pre-guard applies only to projections that are not
/// defined past z = 0: the pinhole helpers divide blindly, and the radtan
/// model's own cull uses the same threshold (so the guard is equivalent
/// there). The equidistant fisheye model legitimately projects bearings
/// past z = 0 up to theta_max (a 210° lens sees behind the camera), so
/// guarding it scored valid peripheral observations at the invalid
/// sentinel — `lm` already documents dropping the guard for that reason.
pub(super) fn behind_camera_invalid(lens: Option<&crate::lens::LensParams>, z: f64) -> bool {
    let fisheye = lens.is_some_and(|p| p.kind == crate::lens::LensModelKind::FisheyeEquidistant);
    !fisheye && z <= 1e-9
}

pub(super) fn reprojection_error_px(
    obs: &ObservationsV1,
    rotations: &[Matrix3<f64>],
    o: &Observation,
) -> Result<f64, crate::Error> {
    let i = o.image_i as usize;
    let j = o.image_j as usize;
    if i == j {
        return Ok(0.0);
    }

    let b_i = camera_bearing(obs, i, o.point_i)?;
    let w = rotations[i] * b_i;
    let b_j_pred = rotations[j].transpose() * w;
    let cam_j = &obs.initial_cameras[j];
    if behind_camera_invalid(cam_j.lens.as_ref(), b_j_pred.z) {
        // Score like the V2 metric: a point behind the camera is a hard
        // contradiction, not a perfect fit (0.0 let geometries that hide
        // points game the focal sweep / refit scoring downward).
        return Ok(INVALID_REPROJECTION_ERROR_PX);
    }

    // Project through the lens model when one is set: `camera_bearing`
    // unprojects through it above, so a plain pinhole here would measure the
    // distortion twice over (the schema-v1 variant below already does this).
    let (u, v) = if let Some(p) = cam_j.lens.as_ref() {
        let Some((u, v)) = bearing_to_pixel_yup(p, b_j_pred) else {
            return Ok(INVALID_REPROJECTION_ERROR_PX);
        };
        (u, v)
    } else {
        let (w_j, h_j) = obs.image_sizes[j];
        let f = cam_j.focal_length_px;
        bearing_to_pixel_pinhole_yup(w_j, h_j, f, b_j_pred)
    };

    let dx = u - o.point_j[0];
    let dy = v - o.point_j[1];
    Ok((dx * dx + dy * dy).sqrt())
}

/// Per-observation reprojection residuals (px) under the given solved
/// rotations. Observations that cannot be projected score the invalid
/// sentinel, matching the metric's convention.
pub(crate) fn observation_residuals_v1(
    obs: &ObservationsV1,
    rotations: &[Matrix3<f64>],
) -> Vec<f64> {
    obs.observations
        .iter()
        .map(|o| reprojection_error_px(obs, rotations, o).unwrap_or(INVALID_REPROJECTION_ERROR_PX))
        .collect()
}

pub(crate) fn reprojection_error_px_for_schema_v1(
    obs: &obs_schema::ObservationsV1,
    rotations: &[Matrix3<f64>],
    ref_image_idx: usize,
    world_dir: Vector3<f64>,
    o: &obs_schema::ObservationV1,
) -> Result<f64, crate::Error> {
    let j = o.image_idx as usize;
    if j == ref_image_idx {
        return Ok(0.0);
    }

    let b_j_pred = rotations[j].transpose() * world_dir;
    let cam_j = &obs.initial_cameras[j];
    if behind_camera_invalid(cam_j.lens.as_ref(), b_j_pred.z) {
        // Mirror the V2 metric: behind-camera points are invalid, not free.
        return Ok(INVALID_REPROJECTION_ERROR_PX);
    }

    let (w_j, h_j) = obs.image_sizes[j];
    let (u, v) = if let Some(p) = cam_j.lens.as_ref() {
        // A projection rejected by the radtan valid-domain guard (radial /
        // tangential fold, past the practical frame — see
        // `lens::project_bearing_to_pixel_radtan`) is invalid exactly like a
        // behind-camera point: score the sentinel instead of aborting the
        // scoring run (ADR-0010; matches the V1 metric's convention above).
        match bearing_to_pixel_yup(p, b_j_pred) {
            Some(uv) => uv,
            None => return Ok(INVALID_REPROJECTION_ERROR_PX),
        }
    } else {
        let f = cam_j.focal_length_px;
        bearing_to_pixel_pinhole_yup(w_j, h_j, f, b_j_pred)
    };

    let dx = u - o.x_px;
    let dy = v - o.y_px;
    Ok((dx * dx + dy * dy).sqrt())
}

pub(crate) fn reprojected_px_for_schema_v1(
    obs: &obs_schema::ObservationsV1,
    rotations: &[Matrix3<f64>],
    world_dir: Vector3<f64>,
    image_idx: usize,
) -> Result<Option<[f64; 2]>, crate::Error> {
    if image_idx >= obs.image_sizes.len().min(obs.initial_cameras.len()) {
        return Ok(None);
    }
    let b_pred = rotations[image_idx].transpose() * world_dir;
    let cam = &obs.initial_cameras[image_idx];
    if behind_camera_invalid(cam.lens.as_ref(), b_pred.z) {
        return Ok(None);
    }

    let (w, h) = obs.image_sizes[image_idx];
    if w == 0 || h == 0 {
        return Ok(None);
    }
    if let Some(p) = cam.lens.as_ref() {
        let Some((u, v)) = bearing_to_pixel_yup(p, b_pred) else {
            return Ok(None);
        };
        Ok(Some([u, v]))
    } else {
        let f = cam.focal_length_px;
        if !f.is_finite() || f <= 0.0 {
            return Ok(None);
        }
        Ok(Some(bearing_to_pixel_pinhole_yup(w, h, f, b_pred).into()))
    }
}
