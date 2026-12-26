//! Reprojection error per track and observation of a solved set.

use nalgebra::{Matrix3, Vector3};

use crate::lens::bearing_to_pixel_yup;
use crate::metrics::{ObservationError, TrackDiagnostics};
use crate::observations::schema as obs_schema;
use crate::types::CameraPose;

use super::geometry::{
    bearing_to_pixel_pinhole_yup, camera_bearing_from_inputs, rotation_array_to_matrix,
};
use super::pair_obs::observations_v2_to_v1;
use super::reprojection::{behind_camera_invalid, INVALID_REPROJECTION_ERROR_PX};

pub fn compute_track_diagnostics_v2(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
) -> Result<Vec<TrackDiagnostics>, crate::Error> {
    let v1 = observations_v2_to_v1(obs);
    compute_track_diagnostics(&v1, cameras, &obs.optimize.viewpoint_plane_axis)
}

pub fn compute_track_diagnostics(
    obs: &obs_schema::ObservationsV1,
    cameras: &[CameraPose],
    plane_axis: &str,
) -> Result<Vec<TrackDiagnostics>, crate::Error> {
    obs.validate_basic()?;
    if cameras.len() != obs.initial_cameras.len() {
        return Err(crate::Error::InvalidControlPoints {
            message: "camera count mismatch in diagnostics".to_string(),
        });
    }

    let rotations: Vec<Matrix3<f64>> = cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect();

    let translations: Vec<Vector3<f64>> = cameras
        .iter()
        .map(|c| {
            if let Some(t) = c.translation {
                Vector3::new(t[0], t[1], t[2])
            } else {
                Vector3::zeros()
            }
        })
        .collect();

    let by_track = obs.group_by_track();
    let mut results = Vec::new();

    for (track_id, track_obs) in by_track {
        if track_obs.is_empty() {
            continue;
        }

        // Estimate world position.
        // If any camera has translation, we assume flat floor at Z=1.
        let has_translation = translations.iter().any(|t| t.norm() > 1e-6);

        let mut sum_pos = Vector3::zeros();
        let mut count = 0.0;

        for o in &track_obs {
            if !o.enabled {
                continue;
            }
            if let Ok(b) = camera_bearing_from_inputs(
                &obs.image_sizes,
                cameras,
                o.image_idx as usize,
                [o.x_px, o.y_px],
            ) {
                let r = rotations[o.image_idx as usize];
                let t = translations[o.image_idx as usize];
                let w = r * b;

                if has_translation {
                    // Project to Z=1 plane (or configured axis).
                    let (axis_val, t_val) = match plane_axis {
                        "x" => (w.x, t.x),
                        "y" => (w.y, t.y),
                        _ => (w.z, t.z),
                    };

                    if axis_val.abs() > 1e-3 {
                        let d = (1.0 - t_val) / axis_val;
                        if d > 0.0 {
                            sum_pos += (t + w * d) * o.weight;
                            count += o.weight;
                        }
                    }
                } else {
                    sum_pos += w * o.weight;
                    count += o.weight;
                }
            }
        }

        if count == 0.0 || sum_pos.norm() < 1e-6 {
            results.push(TrackDiagnostics {
                track_id,
                mean_error_px: 0.0,
                max_error_px: 0.0,
                points: 0,
                observation_errors: Vec::new(),
            });
            continue;
        }

        let world_pos = if has_translation {
            sum_pos / count
        } else {
            sum_pos.normalize()
        };

        let mut errors = Vec::new();
        let mut total_err = 0.0f64;
        let mut max_err = 0.0f64;
        let mut err_count = 0;

        for o in &track_obs {
            let j = o.image_idx as usize;
            // Like the solver's own metric: a point that cannot be projected
            // contradicts the solution, it does not fit perfectly.
            let mut err_px = INVALID_REPROJECTION_ERROR_PX;
            let mut reprojected = [0.0, 0.0];

            if j < rotations.len() {
                let t = translations[j];
                let b_pred = if has_translation {
                    rotations[j].transpose() * (world_pos - t)
                } else {
                    rotations[j].transpose() * world_pos
                };

                let cam_j = &cameras[j];
                if !behind_camera_invalid(cam_j.lens.as_ref(), b_pred.z) {
                    let (w_j, h_j) = obs.image_sizes[j];
                    let proj = if let Some(p) = cam_j.lens.as_ref() {
                        bearing_to_pixel_yup(p, b_pred)
                    } else {
                        let f = cam_j.focal_length_px;
                        Some(bearing_to_pixel_pinhole_yup(w_j, h_j, f, b_pred))
                    };

                    if let Some((u, v)) = proj {
                        reprojected = [u, v];
                        let dx = u - o.x_px;
                        let dy = v - o.y_px;
                        err_px = (dx * dx + dy * dy).sqrt();
                    }
                }
            }

            errors.push(ObservationError {
                image_id: o.image_idx,
                observed_px: [o.x_px, o.y_px],
                reprojected_px: reprojected,
                error_px: err_px,
            });

            if o.enabled {
                total_err += err_px;
                max_err = max_err.max(err_px);
                err_count += 1;
            }
        }

        results.push(TrackDiagnostics {
            track_id,
            mean_error_px: if err_count > 0 {
                total_err / (err_count as f64)
            } else {
                0.0
            },
            max_error_px: max_err,
            points: err_count as u32,
            observation_errors: errors,
        });
    }

    Ok(results)
}
