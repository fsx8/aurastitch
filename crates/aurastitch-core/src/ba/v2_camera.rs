//! Camera model of the V2 solver: the lens and rolling shutter an image takes from
//! its lens group, and solved groups as camera poses.

use nalgebra::{Matrix3, Vector3};

use crate::observations::schema as obs_schema;
use crate::types::CameraPose;

pub(super) fn lens_params_for_image_v2(
    obs: &obs_schema::ObservationsV2,
    image_idx: usize,
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
) -> crate::lens::LensParams {
    // Borrow the group id (this runs a few times per pair per objective
    // evaluation); BTreeMap<String, _> lookups accept &str via Borrow<str>.
    let gid = obs
        .image_lens_group_ids
        .get(image_idx)
        .map(String::as_str)
        .unwrap_or("lg0");
    let gidx = group_index_by_id.get(gid).copied().unwrap_or(0);
    groups
        .get(gidx)
        .map(|g| g.params)
        .unwrap_or_else(|| crate::lens::LensParams::from_image_size_default(1, 1))
}

pub(super) fn rolling_shutter_for_image_v2<'a>(
    obs: &obs_schema::ObservationsV2,
    image_idx: usize,
    groups: &'a [crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
) -> Option<&'a crate::lens::RollingShutterParamsV1> {
    let gid = obs
        .image_lens_group_ids
        .get(image_idx)
        .map(String::as_str)
        .unwrap_or("lg0");
    let gidx = group_index_by_id.get(gid).copied().unwrap_or(0);
    let g = groups.get(gidx)?;
    let rs = g.rolling_shutter.as_ref()?;
    if rs.is_effectively_disabled() {
        None
    } else {
        Some(rs)
    }
}

fn rs_delta_rotation_for_row(
    rs: &crate::lens::RollingShutterParamsV1,
    y_px: f64,
    h: u32,
) -> Matrix3<f64> {
    if h <= 1 {
        return Matrix3::identity();
    }
    if rs.is_effectively_disabled() {
        return Matrix3::identity();
    }

    let cy = (h as f64 - 1.0) * 0.5;
    let denom = (h as f64 - 1.0).max(1.0);
    let mut t = (y_px - cy) / denom; // ~[-0.5, 0.5]
    if matches!(
        rs.scan_direction,
        crate::lens::RollingShutterScanDirectionV1::BottomToTop
    ) {
        t = -t;
    }

    let yaw = rs.yaw_rad * t;
    let pitch = rs.pitch_rad * t;
    let roll = rs.roll_rad * t;

    // R = Ry(yaw) * Rx(pitch) * Rz(roll)
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (sr, cr) = roll.sin_cos();

    let ry = Matrix3::new(cy, 0.0, sy, 0.0, 1.0, 0.0, -sy, 0.0, cy);
    let rx = Matrix3::new(1.0, 0.0, 0.0, 0.0, cp, -sp, 0.0, sp, cp);
    let rz = Matrix3::new(cr, -sr, 0.0, sr, cr, 0.0, 0.0, 0.0, 1.0);
    ry * rx * rz
}

pub(super) fn rs_correct_bearing_from_pixel_v2(
    rs: Option<&crate::lens::RollingShutterParamsV1>,
    y_px: f64,
    h: u32,
    bearing_row_cam: Vector3<f64>,
) -> Vector3<f64> {
    if let Some(rs) = rs {
        let d = rs_delta_rotation_for_row(rs, y_px, h);
        (d * bearing_row_cam).normalize()
    } else {
        bearing_row_cam
    }
}

pub(super) fn rs_apply_for_projection_v2(
    rs: Option<&crate::lens::RollingShutterParamsV1>,
    y_px: f64,
    h: u32,
    bearing_ref_cam: Vector3<f64>,
) -> Vector3<f64> {
    if let Some(rs) = rs {
        let d = rs_delta_rotation_for_row(rs, y_px, h);
        (d.transpose() * bearing_ref_cam).normalize()
    } else {
        bearing_ref_cam
    }
}

pub(super) fn apply_groups_to_cameras(
    obs: &obs_schema::ObservationsV2,
    rotations: &[Matrix3<f64>],
    translations: &[Vector3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
) -> Vec<CameraPose> {
    let n_images = obs.image_sizes.len().min(rotations.len());
    let mut cameras = Vec::with_capacity(n_images);
    for (idx, r) in rotations.iter().take(n_images).enumerate() {
        let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
        let t = translations
            .get(idx)
            .copied()
            .unwrap_or_else(Vector3::zeros);
        // Treat translations as viewpoint-correction parameters.
        // In rig mode, slots may define physical baselines; those should not implicitly
        // activate the planar viewpoint model unless the project explicitly enabled
        // viewpoint correction for that image.
        let vp_enabled = obs.viewpoint_images.contains(&(idx as u32));
        let translation = if vp_enabled {
            Some([t.x, t.y, t.z])
        } else {
            None
        };
        cameras.push(CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: p.fx.max(1.0),
            lens: Some(p),
            ca: None,
            translation,
        });
    }
    cameras
}
