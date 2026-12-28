//! Pixel-to-bearing geometry of the solver: lens-free pinhole cameras, bearings of
//! observed points and rotation matrices.

use nalgebra::{Matrix3, Vector3};

use crate::lens::bearing_from_pixel_yup;
use crate::observations::schema as obs_schema;
use crate::types::{CameraPose, ObservationsV1};

/// Pinhole counterpart of [`bearing_from_pixel_yup`] for lens-free cameras.
fn bearing_from_pixel_pinhole_yup(w: u32, h: u32, f: f64, px: f64, py: f64) -> Vector3<f64> {
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let v = Vector3::new((px - cx) / f, (cy - py) / f, 1.0);
    let n = v.norm();
    if n.is_finite() && n > 0.0 {
        v / n
    } else {
        v
    }
}

/// Pinhole counterpart of [`crate::lens::bearing_to_pixel_yup`] for lens-free cameras.
pub(super) fn bearing_to_pixel_pinhole_yup(w: u32, h: u32, f: f64, b: Vector3<f64>) -> (f64, f64) {
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    (cx + f * (b.x / b.z), cy - f * (b.y / b.z))
}

/// Convert a row-major `[[f64; 3]; 3]` rotation (as stored in `CameraPose.rotation`)
/// into a nalgebra matrix. Shared by every site that used to inline the nine-element
/// `Matrix3::new(...)` expansion.
pub(crate) fn rotation_array_to_matrix(r: &[[f64; 3]; 3]) -> Matrix3<f64> {
    Matrix3::new(
        r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2],
    )
}

pub(super) fn camera_bearing(
    obs: &ObservationsV1,
    image_idx: usize,
    point: [f64; 2],
) -> Result<Vector3<f64>, crate::Error> {
    camera_bearing_from_inputs(&obs.image_sizes, &obs.initial_cameras, image_idx, point)
}

pub(crate) fn camera_bearing_for_schema_v1(
    obs: &obs_schema::ObservationsV1,
    image_idx: usize,
    point: [f64; 2],
) -> Result<Vector3<f64>, crate::Error> {
    camera_bearing_from_inputs(&obs.image_sizes, &obs.initial_cameras, image_idx, point)
}

/// Shared bearing computation for the legacy and schema observation types
/// (both hold `image_sizes: Vec<(u32, u32)>` + `initial_cameras: Vec<CameraPose>`).
pub(super) fn camera_bearing_from_inputs(
    image_sizes: &[(u32, u32)],
    initial_cameras: &[CameraPose],
    image_idx: usize,
    point: [f64; 2],
) -> Result<Vector3<f64>, crate::Error> {
    let (w, h) =
        image_sizes
            .get(image_idx)
            .copied()
            .ok_or_else(|| crate::Error::InvalidControlPoints {
                message: format!("missing image size for index {image_idx}"),
            })?;
    let cam = initial_cameras
        .get(image_idx)
        .ok_or_else(|| crate::Error::InvalidControlPoints {
            message: format!("missing initial camera for index {image_idx}"),
        })?;
    if let Some(p) = cam.lens.as_ref() {
        bearing_from_pixel_yup(p, point[0], point[1]).ok_or_else(|| {
            crate::Error::InvalidControlPoints {
                message: "invalid lens-bearing".to_string(),
            }
        })
    } else {
        let f = cam.focal_length_px;
        if !f.is_finite() || f <= 0.0 {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("invalid focal length for camera {image_idx}: {f}"),
            });
        }

        Ok(bearing_from_pixel_pinhole_yup(w, h, f, point[0], point[1]))
    }
}
