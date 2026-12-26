use nalgebra::{Matrix3, Vector3};
use std::collections::BTreeMap;

use crate::types::{
    BundleResultV1, BundleResultV2, CameraPose, Observation, ObservationsV1, StraightenConstraint,
};

use crate::metrics::{ObservationError, TrackDiagnostics};
use crate::observations::schema as obs_schema;

/// Sentinel error (px) for observations that cannot be projected: behind the
/// camera, out of lens range, or non-finite. Shared by the V1 and V2 metrics so
/// behind-camera points can never *reduce* a mean by being scored 0.0.
pub(crate) const INVALID_REPROJECTION_ERROR_PX: f64 = 1.0e6;
/// Threshold at or above which an error is treated as the invalid sentinel
/// when counting degenerate observations for warning stats.
const INVALID_REPROJECTION_THRESHOLD_PX: f64 = 1.0e5;

/// Source-image pixel → camera bearing in the solver world frame.
///
/// The solver world is **y-up** (matching the panorama render world: canvas
/// row 0 is +90° latitude). Source images are y-down, and the lens model
/// (`lens::bearing_from_pixel`, dispatching on `LensParams.kind` between the
/// pinhole+radtan and equidistant-fisheye mappings) is standard CV in that
/// y-down pixel frame — distortion coefficients are only defined there — so
/// the camera-y axis is negated exactly at this boundary. Before the
/// negation existed the solver world inherited the root camera's y-down
/// convention and every rendered panorama came out vertically flipped while
/// all internal reprojection metrics stayed self-consistent (the flip only
/// becomes visible where solver rotations meet the render canvas).
pub(crate) fn bearing_from_pixel_yup(
    p: &crate::lens::LensParams,
    x_px: f64,
    y_px: f64,
) -> Option<Vector3<f64>> {
    let v = crate::lens::bearing_from_pixel(p, x_px, y_px)?;
    Some(Vector3::new(v.x, -v.y, v.z))
}

/// Camera bearing (solver world, y-up) → source-image pixel. Counterpart of
/// [`bearing_from_pixel_yup`]; the y negation happens before the lens model
/// so distortion keeps its native y-down frame.
pub(crate) fn bearing_to_pixel_yup(
    p: &crate::lens::LensParams,
    b: Vector3<f64>,
) -> Option<(f64, f64)> {
    crate::lens::project_bearing_to_pixel(p, Vector3::new(b.x, -b.y, b.z))
}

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

/// Pinhole counterpart of [`bearing_to_pixel_yup`] for lens-free cameras.
fn bearing_to_pixel_pinhole_yup(w: u32, h: u32, f: f64, b: Vector3<f64>) -> (f64, f64) {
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

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BaOptions {
    /// Root image index whose rotation is fixed to identity.
    pub root: usize,
}

#[derive(Debug, Clone)]
struct PairAccum {
    a: usize,
    b: usize,
    weight: u32,
    rot_a_to_b: Matrix3<f64>,
}

fn camera_bearing(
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
fn camera_bearing_from_inputs(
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

pub(crate) fn kabsch_rotation(
    from: &[Vector3<f64>],
    to: &[Vector3<f64>],
) -> Result<Matrix3<f64>, crate::Error> {
    if from.len() != to.len() {
        return Err(crate::Error::InvalidControlPoints {
            message: "kabsch input length mismatch".to_string(),
        });
    }
    if from.len() < 2 {
        return Err(crate::Error::InvalidControlPoints {
            message: "need at least 2 correspondences to estimate rotation".to_string(),
        });
    }

    let mut h = Matrix3::<f64>::zeros();
    for (a, b) in from.iter().zip(to.iter()) {
        h += b * a.transpose();
    }

    let svd = h.svd(true, true);
    let (Some(u), Some(vt)) = (svd.u, svd.v_t) else {
        return Err(crate::Error::InvalidControlPoints {
            message: "SVD failed".to_string(),
        });
    };

    let mut r = u * vt;
    if r.determinant() < 0.0 {
        // Enforce a proper rotation (det=+1) by flipping the last column of U.
        let mut u_fix = u;
        u_fix[(0, 2)] *= -1.0;
        u_fix[(1, 2)] *= -1.0;
        u_fix[(2, 2)] *= -1.0;
        r = u_fix * vt;
    }
    Ok(r)
}

fn kabsch_rotation_weighted(
    from: &[Vector3<f64>],
    to: &[Vector3<f64>],
    w: &[f64],
) -> Result<Matrix3<f64>, crate::Error> {
    if from.len() != to.len() || from.len() != w.len() {
        return Err(crate::Error::InvalidControlPoints {
            message: "weighted kabsch input length mismatch".to_string(),
        });
    }
    if from.len() < 2 {
        return Err(crate::Error::InvalidControlPoints {
            message: "need at least 2 correspondences to estimate rotation".to_string(),
        });
    }

    let mut h = Matrix3::<f64>::zeros();
    for ((a, b), w) in from.iter().zip(to.iter()).zip(w.iter()) {
        let ww = if w.is_finite() { *w } else { 0.0 };
        h += (b * a.transpose()) * ww;
    }

    let svd = h.svd(true, true);
    let (Some(u), Some(vt)) = (svd.u, svd.v_t) else {
        return Err(crate::Error::InvalidControlPoints {
            message: "SVD failed".to_string(),
        });
    };

    let mut r = u * vt;
    if r.determinant() < 0.0 {
        let mut u_fix = u;
        u_fix[(0, 2)] *= -1.0;
        u_fix[(1, 2)] *= -1.0;
        u_fix[(2, 2)] *= -1.0;
        r = u_fix * vt;
    }
    Ok(r)
}

fn fallback_rotation_from_pixel_translation(
    obs: &ObservationsV1,
    image_a: usize,
    _image_b: usize,
    points_a: &[[f64; 2]],
    points_b: &[[f64; 2]],
) -> Result<Matrix3<f64>, crate::Error> {
    // When we cannot estimate a full rotation from bearings (not enough points),
    // approximate by converting the average pixel translation into a small yaw/pitch.
    if points_a.len() != points_b.len() || points_a.is_empty() {
        return Ok(Matrix3::identity());
    }

    let (_w, _h) = obs.image_sizes.get(image_a).copied().ok_or_else(|| {
        crate::Error::InvalidControlPoints {
            message: format!("missing image size for index {image_a}"),
        }
    })?;
    let ca =
        obs.initial_cameras
            .get(image_a)
            .ok_or_else(|| crate::Error::InvalidControlPoints {
                message: format!("missing initial camera for index {image_a}"),
            })?;

    let f = ca.focal_length_px.max(1.0);
    let mut sum_dx = 0.0;
    let mut sum_dy = 0.0;
    for (pa, pb) in points_a.iter().zip(points_b.iter()) {
        sum_dx += pb[0] - pa[0];
        sum_dy += pb[1] - pa[1];
    }
    let n = points_a.len() as f64;
    let dx = sum_dx / n;
    let dy = sum_dy / n;

    // Small-angle approximation: pixel shift ~ f * angle. A point lower in the
    // second image (dy > 0) needs a bearing with a smaller y (y up), and
    // Rx(pitch) takes the view axis to y = -sin(pitch).
    let yaw = dx / f;
    let pitch = dy / f;

    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();

    // Ry(yaw) * Rx(pitch)
    Ok(Matrix3::new(
        cy,
        sy * sp,
        sy * cp,
        0.0,
        cp,
        -sp,
        -sy,
        cy * sp,
        cy * cp,
    ))
}

fn build_pair_rotations(obs: &ObservationsV1) -> Result<Vec<PairAccum>, crate::Error> {
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    if n_images < 2 {
        return Err(crate::Error::InvalidControlPoints {
            message: "need at least 2 images".to_string(),
        });
    }

    // Stable aggregation key: (min, max).
    let mut by_pair: std::collections::BTreeMap<(usize, usize), Vec<&Observation>> =
        std::collections::BTreeMap::new();
    for o in &obs.observations {
        let i = o.image_i as usize;
        let j = o.image_j as usize;
        if i >= n_images || j >= n_images {
            return Err(crate::Error::InvalidControlPoints {
                message: format!("observation references out-of-range image index ({i},{j})"),
            });
        }
        if i == j {
            continue;
        }
        let (a, b) = if i < j { (i, j) } else { (j, i) };
        by_pair.entry((a, b)).or_default().push(o);
    }

    let mut out = Vec::new();
    for ((a, b), obs_list) in by_pair {
        let mut from_a = Vec::new();
        let mut to_b = Vec::new();
        let mut pts_a = Vec::new();
        let mut pts_b = Vec::new();

        for o in obs_list {
            let (pa, pb) = if (o.image_i as usize) == a {
                (o.point_i, o.point_j)
            } else {
                // Observation is stored as (b,a) - swap.
                (o.point_j, o.point_i)
            };
            pts_a.push(pa);
            pts_b.push(pb);

            if let (Ok(va), Ok(vb)) = (camera_bearing(obs, a, pa), camera_bearing(obs, b, pb)) {
                from_a.push(va);
                to_b.push(vb);
            }
        }

        let rot_a_to_b = match kabsch_rotation(&from_a, &to_b) {
            Ok(r) => r,
            Err(_) => fallback_rotation_from_pixel_translation(obs, a, b, &pts_a, &pts_b)?,
        };

        out.push(PairAccum {
            a,
            b,
            // Only points with a bearing measured the rotation.
            weight: from_a.len() as u32,
            rot_a_to_b,
        });
    }
    Ok(out)
}

fn max_spanning_tree(
    n_images: usize,
    root: usize,
    edges: &[PairAccum],
) -> Vec<(usize, usize, Matrix3<f64>)> {
    if n_images == 0 {
        return Vec::new();
    }
    let root = root.min(n_images - 1);

    let mut in_tree = vec![false; n_images];
    in_tree[root] = true;
    let mut tree = Vec::new();
    let mut identity_anchored: Vec<usize> = Vec::new();

    while tree.len() + 1 < n_images {
        let mut best: Option<(u32, usize, usize, Matrix3<f64>)> = None;
        for e in edges {
            let a = e.a;
            let b = e.b;
            let a_in = in_tree[a];
            let b_in = in_tree[b];
            if a_in == b_in {
                continue;
            }
            let (parent, child, rot_parent_to_child) = if a_in {
                (a, b, e.rot_a_to_b)
            } else {
                (b, a, e.rot_a_to_b.transpose())
            };
            let cand = (e.weight, parent, child, rot_parent_to_child);
            if best.is_none() {
                best = Some(cand);
                continue;
            }
            let (bw, bp, bc, _) = best.as_ref().unwrap();
            if cand.0 > *bw || (cand.0 == *bw && (cand.1, cand.2) < (*bp, *bc)) {
                best = Some(cand);
            }
        }

        if let Some((_w, parent, child, rot_parent_to_child)) = best {
            in_tree[child] = true;
            tree.push((parent, child, rot_parent_to_child));
            continue;
        }

        // Disconnected: attach the smallest missing index with identity.
        if let Some(child) = in_tree.iter().position(|v| !*v) {
            let parent = root;
            in_tree[child] = true;
            identity_anchored.push(child);
            tree.push((parent, child, Matrix3::identity()));
        } else {
            break;
        }
    }

    if !identity_anchored.is_empty() {
        tracing::warn!(
            "bundle graph disconnected: {} component(s) unreachable from root image {}, anchored with identity rotation at image(s) {:?}",
            identity_anchored.len(),
            root,
            identity_anchored
        );
    }

    tree
}

/// The behind-camera pre-guard applies only to projections that are not
/// defined past z = 0: the pinhole helpers divide blindly, and the radtan
/// model's own cull uses the same threshold (so the guard is equivalent
/// there). The equidistant fisheye model legitimately projects bearings
/// past z = 0 up to theta_max (a 210° lens sees behind the camera), so
/// guarding it scored valid peripheral observations at the invalid
/// sentinel — `ba_lm` already documents dropping the guard for that reason.
fn behind_camera_invalid(lens: Option<&crate::lens::LensParams>, z: f64) -> bool {
    let fisheye = lens.is_some_and(|p| p.kind == crate::lens::LensModelKind::FisheyeEquidistant);
    !fisheye && z <= 1e-9
}

fn reprojection_error_px(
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

/// Project a schema V2 observations struct onto the V1 shape used by the
/// rotation/focal solvers (clones the observation payload once).
pub(crate) fn observations_v2_to_v1(
    obs: &obs_schema::ObservationsV2,
) -> obs_schema::ObservationsV1 {
    obs_schema::ObservationsV1 {
        version: 1,
        observations: obs.observations.clone(),
        image_sizes: obs.image_sizes.clone(),
        initial_cameras: obs.initial_cameras.clone(),
    }
}

pub fn compute_track_diagnostics_v2(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
) -> Result<Vec<TrackDiagnostics>, crate::Error> {
    let v1 = observations_v2_to_v1(obs);
    compute_track_diagnostics(&v1, cameras, &obs.optimize.viewpoint_plane_axis)
}

pub fn compute_straightening_rotation_angles_v2(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<(f64, f64), crate::Error> {
    let v1 = observations_v2_to_v1(obs);
    compute_straightening_rotation_angles(&v1, cameras, constraints)
}

pub fn solve_observations_v1(
    obs: &ObservationsV1,
    opts: BaOptions,
) -> Result<BundleResultV1, crate::Error> {
    if obs.version != 1 {
        return Err(crate::Error::InvalidControlPoints {
            message: format!("unsupported observations version {}", obs.version),
        });
    }
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    if n_images < 2 {
        return Err(crate::Error::InvalidControlPoints {
            message: "need at least 2 images".to_string(),
        });
    }

    let edges = build_pair_rotations(obs)?;
    let tree = max_spanning_tree(n_images, opts.root, &edges);

    let mut rotations = vec![Matrix3::<f64>::identity(); n_images];
    rotations[opts.root.min(n_images - 1)] = Matrix3::identity();
    let mut children: Vec<Vec<(usize, Matrix3<f64>)>> = vec![Vec::new(); n_images];
    for (p, c, rot_p_to_c) in tree {
        children[p].push((c, rot_p_to_c));
    }

    let mut stack = vec![opts.root.min(n_images - 1)];
    while let Some(p) = stack.pop() {
        let r_p = rotations[p];
        for (c, rot_p_to_c) in children[p].clone() {
            // R_c = R_p * inv(rot_p_to_c) = R_p * rot_p_to_c^T
            rotations[c] = r_p * rot_p_to_c.transpose();
            stack.push(c);
        }
    }

    let mut sum = 0.0f64;
    let mut n = 0u32;
    for o in &obs.observations {
        let i = o.image_i as usize;
        let j = o.image_j as usize;
        if i >= n_images || j >= n_images || i == j {
            continue;
        }
        sum += reprojection_error_px(obs, &rotations, o)?;
        n += 1;
    }
    let mean = if n > 0 { sum / (n as f64) } else { 0.0 };

    let mut cameras = Vec::with_capacity(n_images);
    for (idx, cam) in obs.initial_cameras.iter().take(n_images).enumerate() {
        let r = rotations[idx];
        cameras.push(CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: cam.focal_length_px,
            lens: cam.lens,
            ca: cam.ca,
            translation: None,
        });
    }

    Ok(BundleResultV1 {
        version: 1,
        cameras,
        mean_reprojection_error: mean,
        iterations: 1,
        converged: true,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct PairObs {
    pub(crate) image_i: usize,
    pub(crate) image_j: usize,
    pub(crate) point_i: [f64; 2],
    pub(crate) point_j: [f64; 2],
    pub(crate) weight: f64,
}

/// Keep-existing: the locked prefix keeps its seeded cameras exactly, and
/// the other images follow in the prefix's frame. The pinned Kabsch solve
/// re-derives the prefix from its control points, which reproduces the seeds
/// only when they were themselves Kabsch rotations at that focal; a refined
/// solution (ADR-0049) is not, so the solve's frame is rotated onto the
/// seeds (least squares over the prefix) and the prefix cameras restored.
pub fn anchor_to_fixed_prefix(cameras: &mut [CameraPose], seeds: &[CameraPose], prefix_len: usize) {
    let k = prefix_len.min(seeds.len()).min(cameras.len());
    let m = |r: &[[f64; 3]; 3]| Matrix3::from_fn(|i, j| r[i][j]);
    let Some(g) = rotation_between_frames(
        cameras
            .iter()
            .zip(seeds)
            .take(k)
            .map(|(solved, seed)| (m(&solved.rotation), m(&seed.rotation))),
    ) else {
        return;
    };
    for (idx, cam) in cameras.iter_mut().enumerate() {
        if idx < k {
            *cam = seeds[idx].clone();
        } else {
            let r = g * m(&cam.rotation);
            cam.rotation = std::array::from_fn(|i| std::array::from_fn(|j| r[(i, j)]));
        }
    }
}

/// The world rotation that carries one solution onto another, by least
/// squares over the `(from, to)` rotations of the images they share. `None`
/// without images.
fn rotation_between_frames(
    images: impl Iterator<Item = (Matrix3<f64>, Matrix3<f64>)>,
) -> Option<Matrix3<f64>> {
    let mut cross = Matrix3::zeros();
    let mut count = 0;
    for (from, to) in images {
        cross += to * from.transpose();
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let svd = cross.svd(true, true);
    let (u, v_t) = (svd.u?, svd.v_t?);
    let mut d = Matrix3::identity();
    d[(2, 2)] = (u * v_t).determinant().signum();
    Some(u * d * v_t)
}

/// Every enabled track's observations as pairwise correspondences, in the
/// order the V1 track solver reads them (`alignment::refine::refine_solution`
/// on the project pipeline's re-solve, ADR-0049).
pub fn pair_observations_from_tracks_v1(
    obs: &obs_schema::ObservationsV1,
) -> Result<Vec<Observation>, crate::Error> {
    Ok(build_pair_obs_from_tracks_v1(obs)?
        .into_iter()
        .map(|p| Observation {
            image_i: p.image_i as u32,
            image_j: p.image_j as u32,
            point_i: p.point_i,
            point_j: p.point_j,
        })
        .collect())
}

pub(crate) fn build_pair_obs_from_tracks_v1(
    obs: &obs_schema::ObservationsV1,
) -> Result<Vec<PairObs>, crate::Error> {
    obs.validate_basic()?;
    let by_track = obs.group_by_track();
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());

    let mut pairs = Vec::new();
    for (_track_id, v) in by_track {
        // Only enabled observations participate.
        let enabled: Vec<_> = v.into_iter().filter(|o| o.enabled).collect();
        for a in 0..enabled.len() {
            for b in (a + 1)..enabled.len() {
                let oa = enabled[a];
                let ob = enabled[b];
                let i = oa.image_idx as usize;
                let j = ob.image_idx as usize;
                if i >= n_images || j >= n_images || i == j {
                    continue;
                }
                let w = (oa.weight * ob.weight).sqrt();
                pairs.push(PairObs {
                    image_i: i,
                    image_j: j,
                    point_i: [oa.x_px, oa.y_px],
                    point_j: [ob.x_px, ob.y_px],
                    weight: w,
                });
            }
        }
    }
    Ok(pairs)
}

pub fn solve_observations_tracks_v1(
    obs: &obs_schema::ObservationsV1,
    opts: BaOptions,
) -> Result<BundleResultV1, crate::Error> {
    obs.validate_basic()?;

    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    // Built once; consumed first for rotation aggregation, then reused for the
    // mean-reprojection stats below.
    let pairs = build_pair_obs_from_tracks_v1(obs)?;

    // Stable aggregation key: (min, max).
    let mut by_pair: std::collections::BTreeMap<(usize, usize), Vec<PairObs>> =
        std::collections::BTreeMap::new();
    for p in &pairs {
        let (i, j) = (p.image_i, p.image_j);
        let (a, b, swapped) = if i < j { (i, j, false) } else { (j, i, true) };
        let mut q = p.clone();
        if swapped {
            // Ensure point_i is in image a, point_j is in image b.
            std::mem::swap(&mut q.point_i, &mut q.point_j);
            q.image_i = a;
            q.image_j = b;
        }
        by_pair.entry((a, b)).or_default().push(q);
    }

    let mut edges: Vec<PairAccum> = Vec::new();
    let mut sparse_identity_pairs: Vec<(usize, usize)> = Vec::new();
    let mut usable_pairs = 0usize;
    for ((a, b), v) in by_pair {
        let mut from = Vec::new();
        let mut to = Vec::new();
        let mut w = Vec::new();
        for p in &v {
            // A pixel with no invertible preimage (outside the fisheye
            // circle / past the radtan valid-domain guard) must not abort the
            // whole rotation-only solve: the focal sweep calls this solver
            // per candidate focal, so one bad CP used to fail every focal and
            // surface as "no solution / degenerate geometry". Skip the pair's
            // residual contribution instead, mirroring the V2 objective's
            // invalid-sentinel convention (ADR-0010).
            let (Ok(ba), Ok(bb)) = (
                camera_bearing_for_schema_v1(obs, a, p.point_i),
                camera_bearing_for_schema_v1(obs, b, p.point_j),
            ) else {
                continue;
            };
            from.push(ba);
            to.push(bb);
            w.push(p.weight.max(1e-6));
        }
        usable_pairs += from.len();

        let rot_a_to_b = if from.len() >= 2 {
            kabsch_rotation_weighted(&from, &to, &w)?
        } else {
            sparse_identity_pairs.push((a, b));
            Matrix3::identity()
        };

        // Only points with a bearing measured the rotation: counting the raw
        // observations let a pair without any outrank a measured one.
        let weight = from.len().min(u32::MAX as usize) as u32;
        edges.push(PairAccum {
            a,
            b,
            weight,
            rot_a_to_b,
        });
    }

    if !sparse_identity_pairs.is_empty() {
        tracing::warn!(
            "{} of {} image-pair rotations approximated with identity because fewer than 2 shared tracks are available: {:?}",
            sparse_identity_pairs.len(),
            edges.len(),
            sparse_identity_pairs
        );
    }

    // Individual unprojectable pairs are skipped above, but if EVERY pair is
    // unprojectable there is no usable geometry at all: surface the existing
    // degenerate-geometry error instead of returning an identity "solution"
    // with a zero mean error (the focal sweep then reports no usable best).
    if usable_pairs == 0 && !pairs.is_empty() {
        return Err(crate::Error::InvalidControlPoints {
            message:
                "no usable control-point pairs: every tracked pair failed to unproject (outside the lens valid domain); control-point geometry may be degenerate"
                    .to_string(),
        });
    }

    let tree = max_spanning_tree(n_images, opts.root, &edges);

    let mut rotations = vec![Matrix3::<f64>::identity(); n_images];
    rotations[opts.root.min(n_images - 1)] = Matrix3::identity();
    let mut children: Vec<Vec<(usize, Matrix3<f64>)>> = vec![Vec::new(); n_images];
    for (p, c, rot_p_to_c) in tree {
        children[p].push((c, rot_p_to_c));
    }

    let mut stack = vec![opts.root.min(n_images - 1)];
    while let Some(p) = stack.pop() {
        let r_p = rotations[p];
        for (c, rot_p_to_c) in children[p].clone() {
            rotations[c] = r_p * rot_p_to_c.transpose();
            stack.push(c);
        }
    }

    // Compute a simple mean reprojection error over all pairwise obs we derived.
    let mut sum = 0.0f64;
    let mut n = 0u32;
    for p in &pairs {
        let i = p.image_i;
        let j = p.image_j;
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
        // Mirror `observation_residuals_v1`: an unprojectable pixel scores
        // the invalid sentinel instead of aborting the stats run.
        let Ok(b_i) = camera_bearing_for_schema_v1(obs, i, p.point_i) else {
            sum += INVALID_REPROJECTION_ERROR_PX;
            n += 1;
            continue;
        };
        let wdir = rotations[i] * b_i;
        sum += reprojection_error_px_for_schema_v1(obs, &rotations, i, wdir, &oi)?;
        n += 1;
    }
    let mean = if n > 0 { sum / (n as f64) } else { 0.0 };

    let mut cameras = Vec::with_capacity(n_images);
    for (idx, cam) in obs.initial_cameras.iter().take(n_images).enumerate() {
        let r = rotations[idx];
        cameras.push(CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: cam.focal_length_px,
            lens: cam.lens,
            ca: cam.ca,
            translation: None,
        });
    }

    Ok(BundleResultV1 {
        version: 1,
        cameras,
        mean_reprojection_error: mean,
        iterations: 1,
        converged: true,
    })
}

pub(crate) fn lens_params_for_image_v2(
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

pub(crate) fn rolling_shutter_for_image_v2<'a>(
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

pub(crate) fn rs_correct_bearing_from_pixel_v2(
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

pub(crate) fn rs_apply_for_projection_v2(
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

fn reprojection_error_px_for_schema_v2(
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

fn apply_groups_to_cameras(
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

/// Pair observations for a V2 schema: pure function of `obs`, so callers in
/// a hot loop (the lens-group coordinate descent) build this ONCE per solve
/// step and lend it to `objective_tracks_v2_with_pairs` instead of re-cloning
/// the whole observation vec on every candidate evaluation.
pub(crate) fn build_pair_obs_from_tracks_v2(
    obs: &obs_schema::ObservationsV2,
) -> Result<Vec<PairObs>, crate::Error> {
    build_pair_obs_from_tracks_v1(&observations_v2_to_v1(obs))
}

/// Pair-rebuilding convenience wrapper: builds pairs fresh per call. Only the
/// equivalence tests use it since the ADR-0029 addendum hoisted every
/// production caller onto problem-owned pairs
/// (`objective_tracks_v2_with_pairs`); gated `cfg(test)` so the non-test
/// build stays dead-code clean.
#[cfg(test)]
pub(crate) fn objective_tracks_v2(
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
pub(crate) fn viewpoint_plane_axis_v2(obs: &obs_schema::ObservationsV2) -> Option<&str> {
    (!obs.viewpoint_images.is_empty()).then_some(obs.optimize.viewpoint_plane_axis.as_str())
}

/// Direction, in the world frame, from camera `j` to the point camera `i`
/// sees along `wdir`. Viewpoint correction places that point on the plane at
/// +1 along `plane_axis`, so both camera positions count. `None` without a
/// plane or when the ray misses it: the point is then infinitely far away and
/// `wdir` itself is the direction.
pub(crate) fn direction_via_plane_v2(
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

pub(crate) fn objective_tracks_v2_with_pairs(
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

fn translations_from_tracks_v2(
    obs: &obs_schema::ObservationsV2,
    rotations: &[Matrix3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
) -> Result<Vec<Vector3<f64>>, crate::Error> {
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    let mut translations = vec![Vector3::zeros(); n_images];

    if obs.viewpoint_images.is_empty() {
        return Ok(translations);
    }

    let by_track = obs.group_by_track();
    let mut track_world_pos: std::collections::BTreeMap<u32, Vector3<f64>> =
        std::collections::BTreeMap::new();

    for (track_id, track_obs) in &by_track {
        let mut sum_pos = Vector3::zeros();
        let mut count = 0.0;

        for o in track_obs {
            if !o.enabled {
                continue;
            }
            let idx = o.image_idx as usize;
            if idx >= n_images {
                continue;
            }
            // Skip viewpoint images when estimating the floor plane points.
            if obs.viewpoint_images.contains(&o.image_idx) {
                continue;
            }

            let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
            if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                let w = rotations[idx] * b;

                // Project to configured plane.
                // We assume the plane is at +1 along the selected axis; observations whose
                // bearing points away from the plane are ignored.
                let denom = match obs.optimize.viewpoint_plane_axis.as_str() {
                    "x" => w.x,
                    "y" => w.y,
                    _ => w.z,
                };

                if denom > 1e-3 {
                    let pos = w / denom;
                    sum_pos += pos * o.weight;
                    count += o.weight;
                }
            }
        }

        if count > 0.0 {
            let pos = sum_pos / count;
            track_world_pos.insert(*track_id, pos);
        }
    }

    // Now for each viewpoint image, estimate its translation.
    for &img_idx in &obs.viewpoint_images {
        let idx = img_idx as usize;
        if idx >= n_images {
            continue;
        }

        let mut a_mat = nalgebra::Matrix3::<f64>::zeros();
        let mut b_vec = nalgebra::Vector3::<f64>::zeros();

        for o in obs
            .observations
            .iter()
            .filter(|o| o.image_idx == img_idx && o.enabled)
        {
            if let Some(&world_pos) = track_world_pos.get(&o.point_idx) {
                let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
                if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                    let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                    let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                    let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                    let w = rotations[idx] * b;
                    let wx = nalgebra::Matrix3::new(0.0, -w.z, w.y, w.z, 0.0, -w.x, -w.y, w.x, 0.0);
                    let rhs = w.cross(&world_pos);

                    let weight = o.weight.max(1e-6);
                    a_mat += (wx.transpose() * wx) * weight;
                    b_vec += (wx.transpose() * rhs) * weight;
                }
            }
        }

        // Add a small regularization to keep t near zero if underdetermined.
        a_mat += nalgebra::Matrix3::identity() * 1e-9;

        if let Some(t) = a_mat.qr().solve(&b_vec) {
            translations[idx] = t;
        }
    }

    Ok(translations)
}

fn rotations_from_tracks_v2(
    obs: &obs_schema::ObservationsV2,
    translations: &[Vector3<f64>],
    current_rotations: &[Matrix3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    opts: BaOptions,
) -> Result<Vec<Matrix3<f64>>, crate::Error> {
    obs.validate_basic()?;

    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    let by_track = obs.group_by_track();

    // Estimate world positions for each track assuming flat floor.
    let mut track_world_pos: std::collections::BTreeMap<u32, Vector3<f64>> =
        std::collections::BTreeMap::new();

    for (track_id, track_obs) in &by_track {
        let mut sum_pos = Vector3::zeros();
        let mut count = 0.0;

        for o in track_obs {
            if !o.enabled {
                continue;
            }
            let idx = o.image_idx as usize;
            if idx >= n_images {
                continue;
            }

            let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
            if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                // Approximate world direction using the CURRENT camera
                // rotation: the alternating fit only converges when the world
                // positions improve with the rotations. Using the initial
                // (often identity) rotations here froze the world estimate at
                // garbage for non-identity scenes and made every derived
                // rotation land ~one frame-step off.
                let fallback_r = obs.initial_cameras.get(idx).map(|c| {
                    let r0 = &c.rotation;
                    rotation_array_to_matrix(r0)
                });
                let identity = Matrix3::identity();
                let source_r: &Matrix3<f64> = match current_rotations.get(idx) {
                    Some(r) => r,
                    None => fallback_r.as_ref().unwrap_or(&identity),
                };
                let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                let w = source_r * b;
                let t = translations
                    .get(idx)
                    .copied()
                    .unwrap_or_else(Vector3::zeros);

                if obs.viewpoint_images.is_empty() {
                    // Rotation-only scene (no viewpoint correction): the plane
                    // at +1 on the axis is meaningless with t = 0, and the
                    // intersection discards every direction at/below the plane
                    // (w.z <= 1e-3) — i.e. the entire rear hemisphere. A
                    // rear-facing image whose observations all fall there would
                    // keep zero tracks and fall back to its stale pose every
                    // iteration. The final metric already special-cases this
                    // scene (normalized mean world direction); mirror it here.
                    let weight = o.weight;
                    sum_pos += w * weight;
                    count += weight;
                } else {
                    let (axis_val, t_val) = match obs.optimize.viewpoint_plane_axis.as_str() {
                        "x" => (w.x, t.x),
                        "y" => (w.y, t.y),
                        _ => (w.z, t.z),
                    };

                    if axis_val.abs() > 1e-3 {
                        let d = (1.0 - t_val) / axis_val;
                        if d > 0.0 {
                            let pos = t + w * d;
                            let weight = if obs.viewpoint_images.contains(&o.image_idx) {
                                0.1
                            } else {
                                1.0
                            } * o.weight;
                            sum_pos += pos * weight;
                            count += weight;
                        }
                    }
                }
            }
        }

        if count > 0.0 {
            let pos = sum_pos / count;
            let pos = if obs.viewpoint_images.is_empty() {
                // Equal-weight mirrored bearings can cancel the weighted sum
                // to exactly zero; normalize() on the zero vector returns NaN,
                // which used to flow through the Kabsch refit into the output
                // poses with no finite check. Skip the degenerate track like
                // any other unusable track (a count <= 0 track is likewise
                // never inserted).
                pos.normalize()
            } else {
                pos
            };
            if !pos.iter().all(|v| v.is_finite()) {
                continue;
            }
            track_world_pos.insert(*track_id, pos);
        }
    }

    let mut rotations = vec![Matrix3::<f64>::identity(); n_images];
    // The world positions above are in the frame of the current rotations,
    // and so is every rotation fitted to them. Pinned images define that
    // frame, and the viewpoint plane belongs to it, so it is kept; otherwise
    // the root image holds still and the result is turned to put it at the
    // identity.
    let has_pinned = pinned_images_with_points(obs).contains(&true);

    // For each image, find rotation that aligns bearings with world directions.
    for (idx, rotations_idx) in rotations.iter_mut().enumerate().take(n_images) {
        let is_root = idx == opts.root;
        if is_root && !has_pinned {
            if let Some(r) = current_rotations.get(idx) {
                *rotations_idx = *r;
            }
            continue;
        }

        let mut from = Vec::new();
        let mut to = Vec::new();
        let mut w_list = Vec::new();

        let t = translations
            .get(idx)
            .copied()
            .unwrap_or_else(Vector3::zeros);
        let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);

        for o in obs
            .observations
            .iter()
            .filter(|o| o.image_idx == idx as u32 && o.enabled)
        {
            if let (Some(b), Some(&world_pos)) = (
                {
                    let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                    let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                    bearing_from_pixel_yup(&p, o.x_px, o.y_px)
                        .map(|b_row| rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row))
                },
                track_world_pos.get(&o.point_idx),
            ) {
                // A track whose world position coincides with this camera's
                // center (or went non-finite) has no well-defined direction;
                // normalizing the zero difference returns NaN, so skip the
                // observation instead of feeding NaN into the Kabsch fit.
                let delta = world_pos - t;
                let delta_norm = delta.norm();
                if !delta_norm.is_finite() || delta_norm <= f64::EPSILON {
                    continue;
                }
                let world_dir = delta.normalize();
                from.push(b);
                to.push(world_dir);
                w_list.push(o.weight.max(1e-6));
            }
        }

        if from.len() >= 2 {
            *rotations_idx = kabsch_rotation_weighted(&from, &to, &w_list)?;
        } else {
            // Fallback when this image has fewer than 2 usable tracks: keep
            // the SOLVE-ENTRY pose rather than the initial camera — resetting
            // to the pre-solve rotation discarded every iteration's progress
            // for images the track pass could not refit (e.g. rear-facing
            // images in a viewpoint-enabled scene).
            match current_rotations.get(idx) {
                Some(r) => *rotations_idx = *r,
                None => {
                    let r = &obs.initial_cameras[idx].rotation;
                    *rotations_idx = rotation_array_to_matrix(r);
                }
            }
        }
    }

    if has_pinned || !obs.viewpoint_images.is_empty() {
        return Ok(rotations);
    }

    // Ensure root is identity. Clamp like every other opts.root consumer:
    // BaOptions.root is a public field and an out-of-range value must not panic.
    let root = opts.root.min(rotations.len().saturating_sub(1));
    let r_root_inv = rotations[root].transpose();
    for r in &mut rotations {
        *r = r_root_inv * *r;
    }

    Ok(rotations)
}

/// (group_for_image, group_members, camera_for_group, group_is_rig) partitions.
type RigGroupingV2 = (Vec<usize>, Vec<Vec<usize>>, Vec<Option<usize>>, Vec<bool>);

fn rig_grouping_for_obs_v2(obs: &obs_schema::ObservationsV2) -> RigGroupingV2 {
    // Returns:
    // - group_for_image: len=n_images, maps image -> group index
    // - images_in_group: groups -> images
    // - slot_index_for_image: Some(slot_idx) if image is part of rig, else None
    // - group_is_fixed: group -> bool (true if any member image is fixed)
    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    let mut group_for_image = vec![0usize; n_images];
    let mut slot_index_for_image = vec![None; n_images];
    let mut images_in_group: Vec<Vec<usize>> = Vec::new();

    let mut key_to_group: std::collections::BTreeMap<(u32, u32), usize> =
        std::collections::BTreeMap::new();
    // Key: (kind, id). kind=0 => singleton image (id=image idx), kind=1 => rig instance (id=inst idx)

    let rig = obs.rig.as_ref();
    for img_idx in 0..n_images {
        let (kind, id) = if let Some(rig) = rig {
            let inst = rig.image_instance.get(img_idx).and_then(|x| *x);
            let slot = rig.image_slot.get(img_idx).and_then(|x| *x);
            if let (Some(inst), Some(slot)) = (inst, slot) {
                let slot_idx = slot as usize;
                let lock_rot = rig
                    .slots
                    .get(slot_idx)
                    .map(|s| s.lock_rotation)
                    .unwrap_or(false);
                if lock_rot {
                    slot_index_for_image[img_idx] = Some(slot_idx);
                    (1u32, inst)
                } else {
                    // Unlocked rotation slots do not participate in rig rotation grouping.
                    (0u32, img_idx as u32)
                }
            } else {
                (0u32, img_idx as u32)
            }
        } else {
            (0u32, img_idx as u32)
        };

        let key = (kind, id);
        let gidx = if let Some(&g) = key_to_group.get(&key) {
            g
        } else {
            let g = images_in_group.len();
            images_in_group.push(Vec::new());
            key_to_group.insert(key, g);
            g
        };
        group_for_image[img_idx] = gidx;
        images_in_group[gidx].push(img_idx);
    }

    // Fixed groups: if any member image is fixed, lock the whole group.
    let mut group_is_fixed = vec![false; images_in_group.len()];
    for &fixed in &obs.optimize.fixed_images {
        let i = fixed as usize;
        if i < n_images {
            let g = group_for_image[i];
            if g < group_is_fixed.len() {
                group_is_fixed[g] = true;
            }
        }
    }

    (
        group_for_image,
        images_in_group,
        slot_index_for_image,
        group_is_fixed,
    )
}

/// (per-image rotations, optional per-image translations) for a rig solve.
type RigRotationsV2 = (Vec<Matrix3<f64>>, Vec<Option<Vector3<f64>>>);

fn rotations_from_tracks_v2_with_rig(
    obs: &obs_schema::ObservationsV2,
    translations: &[Vector3<f64>],
    groups: &[crate::lens::LensGroup],
    group_index_by_id: &std::collections::BTreeMap<String, usize>,
    opts: BaOptions,
) -> Result<RigRotationsV2, crate::Error> {
    obs.validate_basic()?;
    let Some(rig) = obs.rig.as_ref() else {
        return Err(crate::Error::InvalidControlPoints {
            message: "internal: rotations_from_tracks_v2_with_rig called without rig".to_string(),
        });
    };

    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());
    // Fixed groups are solved like the others: the caller turns the result
    // onto their pinned poses.
    let (group_for_image, images_in_group, slot_index_for_image, _) = rig_grouping_for_obs_v2(obs);

    // Slot transforms.
    let mut slot_rot: Vec<Matrix3<f64>> = Vec::with_capacity(rig.slots.len());
    let mut slot_trans: Vec<Option<Vector3<f64>>> = Vec::with_capacity(rig.slots.len());
    let mut slot_lock_rot: Vec<bool> = Vec::with_capacity(rig.slots.len());
    let mut slot_lock_trans: Vec<bool> = Vec::with_capacity(rig.slots.len());
    for s in &rig.slots {
        let r = s.rotation_rig_from_cam;
        slot_rot.push(rotation_array_to_matrix(&r));
        slot_trans.push(s.translation_rig.map(|t| Vector3::new(t[0], t[1], t[2])));
        slot_lock_rot.push(s.lock_rotation);
        slot_lock_trans.push(s.lock_translation);
    }

    // Iterative alternating solve: estimate track positions then group rotations.
    let mut group_rot = vec![Matrix3::<f64>::identity(); images_in_group.len()];
    let iters = 3u32;

    // Precompute by_track once (stable order).
    let by_track = obs.group_by_track();

    for _iter in 0..iters {
        // Effective rotations/translations per image.
        let mut eff_rot = vec![Matrix3::<f64>::identity(); n_images];
        let mut eff_trans = vec![Vector3::<f64>::zeros(); n_images];

        for i in 0..n_images {
            let g = group_for_image[i];
            let mut r = group_rot[g];
            if let Some(slot_idx) = slot_index_for_image[i] {
                if slot_lock_rot.get(slot_idx).copied().unwrap_or(true) {
                    r *= slot_rot[slot_idx];
                }
                let vp_enabled = obs.viewpoint_images.contains(&(i as u32));
                let lock_trans = vp_enabled
                    && slot_lock_trans.get(slot_idx).copied().unwrap_or(true)
                    && slot_lock_rot.get(slot_idx).copied().unwrap_or(true);
                eff_trans[i] = if lock_trans {
                    slot_trans[slot_idx]
                        .map(|t_rig| group_rot[g] * t_rig)
                        .unwrap_or_else(|| {
                            translations.get(i).copied().unwrap_or_else(Vector3::zeros)
                        })
                } else {
                    translations.get(i).copied().unwrap_or_else(Vector3::zeros)
                };
            } else {
                eff_trans[i] = translations.get(i).copied().unwrap_or_else(Vector3::zeros);
            }
            eff_rot[i] = r;
        }

        // Estimate world positions for each track assuming the configured plane.
        let mut track_world_pos: std::collections::BTreeMap<u32, Vector3<f64>> =
            std::collections::BTreeMap::new();
        for (track_id, track_obs) in &by_track {
            let mut sum_pos = Vector3::zeros();
            let mut count = 0.0;
            for o in track_obs {
                if !o.enabled {
                    continue;
                }
                let idx = o.image_idx as usize;
                if idx >= n_images {
                    continue;
                }
                let p = lens_params_for_image_v2(obs, idx, groups, group_index_by_id);
                if let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) {
                    let (_w, h) = obs.image_sizes.get(idx).copied().unwrap_or((1, 1));
                    let rs = rolling_shutter_for_image_v2(obs, idx, groups, group_index_by_id);
                    let b = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);
                    let w = eff_rot[idx] * b;
                    let t = eff_trans[idx];
                    if obs.viewpoint_images.is_empty() {
                        // Rotation-only scene: the plane intersection would
                        // discard the rear hemisphere (see the matching
                        // comment in rotations_from_tracks_v2). Use the
                        // normalized mean world direction, as the final
                        // metric does.
                        sum_pos += w * o.weight;
                        count += o.weight;
                    } else {
                        let (axis_val, t_val) = match obs.optimize.viewpoint_plane_axis.as_str() {
                            "x" => (w.x, t.x),
                            "y" => (w.y, t.y),
                            _ => (w.z, t.z),
                        };
                        if axis_val.abs() > 1e-3 {
                            let d = (1.0 - t_val) / axis_val;
                            if d > 0.0 {
                                let pos = t + w * d;
                                sum_pos += pos * o.weight;
                                count += o.weight;
                            }
                        }
                    }
                }
            }
            if count > 0.0 {
                let pos = sum_pos / count;
                let pos = if obs.viewpoint_images.is_empty() {
                    // Equal-weight mirrored bearings can cancel the weighted
                    // sum to exactly zero; normalize() on the zero vector
                    // returns NaN, which used to flow through the Kabsch refit
                    // into the output poses with no finite check. Skip the
                    // degenerate track like any other unusable track.
                    pos.normalize()
                } else {
                    pos
                };
                if !pos.iter().all(|v| v.is_finite()) {
                    continue;
                }
                track_world_pos.insert(*track_id, pos);
            }
        }

        // Update group rotations via weighted Kabsch.
        for (gidx, imgs) in images_in_group.iter().enumerate() {
            let mut from = Vec::new();
            let mut to = Vec::new();
            let mut w_list = Vec::new();

            for &img_idx in imgs {
                let p = lens_params_for_image_v2(obs, img_idx, groups, group_index_by_id);
                let t = eff_trans[img_idx];

                for o in obs
                    .observations
                    .iter()
                    .filter(|o| o.enabled && o.image_idx == img_idx as u32)
                {
                    let Some(&world_pos) = track_world_pos.get(&o.point_idx) else {
                        continue;
                    };
                    let Some(b_row) = bearing_from_pixel_yup(&p, o.x_px, o.y_px) else {
                        continue;
                    };
                    let (_w, h) = obs.image_sizes.get(img_idx).copied().unwrap_or((1, 1));
                    let rs = rolling_shutter_for_image_v2(obs, img_idx, groups, group_index_by_id);
                    let b_cam = rs_correct_bearing_from_pixel_v2(rs, o.y_px, h, b_row);

                    // Map bearing into rig/group frame using slot transform when locked.
                    let b_from = if let Some(slot_idx) = slot_index_for_image[img_idx] {
                        if slot_lock_rot.get(slot_idx).copied().unwrap_or(true) {
                            slot_rot[slot_idx] * b_cam
                        } else {
                            b_cam
                        }
                    } else {
                        b_cam
                    };
                    // A track whose world position coincides with this
                    // camera's center (or went non-finite) has no
                    // well-defined direction; normalizing the zero difference
                    // returns NaN, so skip the observation instead of feeding
                    // NaN into the Kabsch fit.
                    let delta = world_pos - t;
                    let delta_norm = delta.norm();
                    if !delta_norm.is_finite() || delta_norm <= f64::EPSILON {
                        continue;
                    }
                    let world_dir = delta.normalize();
                    from.push(b_from);
                    to.push(world_dir);
                    w_list.push(o.weight.max(1e-6));
                }
            }

            if from.len() >= 2 {
                group_rot[gidx] = kabsch_rotation_weighted(&from, &to, &w_list)?;
            }
        }

        // Normalize gauge so root image rotation is identity.
        let root = opts.root.min(n_images.saturating_sub(1));
        let root_group = group_for_image[root];
        let root_slot_rot = slot_index_for_image[root]
            .and_then(|s| slot_lock_rot.get(s).copied().map(|lock| (s, lock)))
            .and_then(|(s, lock)| if lock { Some(slot_rot[s]) } else { None })
            .unwrap_or_else(Matrix3::identity);
        let root_img_rot = group_rot[root_group] * root_slot_rot;
        let inv = root_img_rot.transpose();
        for r in &mut group_rot {
            *r = inv * *r;
        }
    }

    // Expand per-image rotations and derived translations.
    let mut rotations = vec![Matrix3::<f64>::identity(); n_images];
    let mut derived_translations: Vec<Option<Vector3<f64>>> = vec![None; n_images];

    for i in 0..n_images {
        let g = group_for_image[i];
        let mut r = group_rot[g];
        if let Some(slot_idx) = slot_index_for_image[i] {
            if slot_lock_rot.get(slot_idx).copied().unwrap_or(true) {
                r *= slot_rot[slot_idx];
            }
            let vp_enabled = obs.viewpoint_images.contains(&(i as u32));
            let lock_trans = vp_enabled
                && slot_lock_trans.get(slot_idx).copied().unwrap_or(true)
                && slot_lock_rot.get(slot_idx).copied().unwrap_or(true);
            if lock_trans {
                if let Some(t_rig) = slot_trans[slot_idx] {
                    derived_translations[i] = Some(group_rot[g] * t_rig);
                }
            }
        }
        rotations[i] = r;
    }

    Ok((rotations, derived_translations))
}

/// Closed-form rotation refit for rotation-only scenes: run the V1 pair-Kabsch
/// solver at the CURRENT per-group lens. The world-position-based alternation
/// converges only approximately (~0.7 deg residual on synthetic yaw scenes),
/// while this estimator is exact for the rotation-only model.
fn v1_refit_rotations(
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

fn optimize_lens_groups_v2(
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

/// Which pinned images take part in the solve. One without points (excluded
/// photos are pinned too) comes back wherever it started and says nothing
/// about the frame.
fn pinned_images_with_points(obs: &obs_schema::ObservationsV2) -> Vec<bool> {
    let mut pinned = vec![false; obs.initial_cameras.len()];
    for o in obs.observations.iter().filter(|o| o.enabled) {
        if let Some(pinned) = pinned.get_mut(o.image_idx as usize) {
            *pinned = obs.optimize.fixed_images.contains(&o.image_idx);
        }
    }
    pinned
}

/// Take over a solve's rotations for every image not in `keep`. The solve has
/// its own world frame (root image at the identity), so it is first turned
/// onto the pinned poses; returns that rotation when there are any.
fn adopt_rotations_around_pinned(
    obs: &obs_schema::ObservationsV2,
    current: &mut [Matrix3<f64>],
    solved: &[Matrix3<f64>],
    keep: &[bool],
) -> Option<Matrix3<f64>> {
    let onto = rotation_between_frames(
        (solved
            .iter()
            .zip(current.iter())
            .zip(pinned_images_with_points(obs)))
        .filter(|(_, pinned)| *pinned)
        .map(|((solved, current), _)| (*solved, *current)),
    );
    for ((current, solved), keep) in current.iter_mut().zip(solved).zip(keep) {
        if !keep {
            *current = onto.map_or(*solved, |g| g * solved);
        }
    }
    onto
}

pub fn solve_observations_tracks_v2(
    obs: &obs_schema::ObservationsV2,
    opts: BaOptions,
) -> Result<BundleResultV2, crate::Error> {
    obs.validate_basic()?;
    let mut group_index_by_id: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    for (idx, g) in obs.lens_groups.iter().enumerate() {
        group_index_by_id.insert(g.id.clone(), idx);
    }

    let mut groups = obs.lens_groups.clone();
    // self_calib requests lens work on its own (documented behavior: the
    // pipeline's opportunistic V2 refine sets only self_calib); without this,
    // optimize_lens_groups_v2 is never called and self_calib is a no-op.
    let self_calib_requests_groups = matches!(
        obs.optimize.self_calib.as_str(),
        "focal" | "focal+dist" | "full"
    );
    let optimize_groups = obs.optimize.optimize_lens
        || obs.optimize.optimize_rolling_shutter
        || self_calib_requests_groups;
    let iters = if optimize_groups {
        obs.optimize.self_calib_iters.max(1)
    } else {
        1
    };
    let mut iter_done = 0u32;

    let mut current_rotations = obs
        .initial_cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect::<Vec<_>>();

    let mut current_translations = obs
        .initial_cameras
        .iter()
        .map(|c| {
            if let Some(t) = c.translation {
                Vector3::new(t[0], t[1], t[2])
            } else {
                Vector3::zeros()
            }
        })
        .collect::<Vec<_>>();

    let n_images = obs.image_sizes.len().min(obs.initial_cameras.len());

    // The V1-rotation bootstrapping/refit below is only valid for pure-focal,
    // rotation-only scenes: the V1 estimator is pinhole (no distortion, no
    // rolling shutter, no translations). Distortion/RS/viewpoint/rig scenes
    // keep the legacy world-position alternation.
    let pure_focal_scene = obs.rig.is_none()
        && obs.viewpoint_images.is_empty()
        && !obs.optimize.optimize_distortion
        && !matches!(obs.optimize.self_calib.as_str(), "focal+dist" | "full")
        && obs
            .lens_groups
            .iter()
            .all(|g| g.rolling_shutter.is_none() && g.params.k1 == 0.0 && g.params.k2 == 0.0);

    // Bootstrap the alternating pose fit from the closed-form V1 solution for
    // non-rig scenes. The world-position estimate inside the alternation needs
    // approximately-correct rotations to converge; identity or far-off initial
    // rotations put every derived rotation roughly one frame-step off and the
    // focal/lens coordinate descent diverges with it (seen on mixed-focal
    // self-calibration). Rig/stereo scenes keep their initial poses (stereo
    // regression asserts on translations).
    if pure_focal_scene && obs.optimize.optimize_poses && n_images >= 2 {
        let schema_v1 = obs_schema::ObservationsV1 {
            version: 1,
            observations: obs.observations.clone(),
            image_sizes: obs.image_sizes.clone(),
            initial_cameras: obs.initial_cameras.clone(),
        };
        if let Ok(seed) = solve_observations_tracks_v1(&schema_v1, BaOptions { root: opts.root }) {
            for (cur, seeded) in current_rotations.iter_mut().zip(seed.cameras.iter()) {
                *cur = rotation_array_to_matrix(&seeded.rotation);
            }
        }
    }
    let rig_locked_translation: Vec<bool> = if let Some(rig) = obs.rig.as_ref() {
        let mut locked = vec![false; n_images];
        for (i, locked_i) in locked.iter_mut().enumerate().take(n_images) {
            let vp_enabled = obs.viewpoint_images.contains(&(i as u32));
            if !vp_enabled {
                continue;
            }
            let slot_idx = rig.image_slot.get(i).and_then(|x| *x).map(|x| x as usize);
            if let Some(si) = slot_idx {
                let Some(s) = rig.slots.get(si) else {
                    continue;
                };
                if s.lock_translation && s.lock_rotation && s.translation_rig.is_some() {
                    *locked_i = true;
                }
            }
        }
        locked
    } else {
        vec![false; n_images]
    };

    // Respect fixed_images by reverting their rotations/translations to initial.
    for &idx in &obs.optimize.fixed_images {
        let i = idx as usize;
        if i < current_rotations.len() && i < obs.initial_cameras.len() {
            let c = &obs.initial_cameras[i];
            current_rotations[i] = rotation_array_to_matrix(&c.rotation);
            if let Some(t) = c.translation {
                current_translations[i] = Vector3::new(t[0], t[1], t[2]);
            } else {
                current_translations[i] = Vector3::zeros();
            }
        }
    }

    // Per-image viewpoint participation (Reset / Keep /
    // Optimize): "reset" zeroes the
    // image's viewpoint translation at solve entry and keeps it excluded from
    // the translation updates below; "keep" keeps the current value but is
    // likewise excluded from further optimization. Default (unset) is
    // "optimize" — the historical global behavior, byte-identical.
    for (i, translation) in current_translations.iter_mut().enumerate() {
        if obs.optimize.viewpoint_mode(i as u32) == obs_schema::ImageViewpointMode::Reset {
            *translation = Vector3::zeros();
        }
    }
    let vp_update_allowed = |i: usize| {
        obs.optimize.viewpoint_mode(i as u32) == obs_schema::ImageViewpointMode::Optimize
    };

    // Initial pass for viewpoint correction.
    // If viewpoint optimization is enabled, do a translation-only pass first
    // using initial rotations to avoid rotations "soaking up" translation mismatch.
    if obs.optimize.optimize_viewpoint {
        let new_trans =
            translations_from_tracks_v2(obs, &current_rotations, &groups, &group_index_by_id)?;
        for i in 0..current_translations.len() {
            let is_fixed = obs.optimize.fixed_images.contains(&(i as u32));
            if !is_fixed
                && obs.viewpoint_images.contains(&(i as u32))
                && !rig_locked_translation.get(i).copied().unwrap_or(false)
                && vp_update_allowed(i)
            {
                current_translations[i] = new_trans[i];
            }
        }
    }

    for iter in 0..iters {
        // Lens/RS steps evaluate the objective at the CURRENT rotations. On
        // iteration 0 those are still the (often identity) initial cameras,
        // where a larger focal always shrinks residuals — the focal walk
        // diverged upward from any starting point (seen on mixed-focal sets).
        // Fit poses first; optimize lens only afterwards.
        let changed = if optimize_groups && (iter > 0 || !obs.optimize.optimize_poses) {
            optimize_lens_groups_v2(
                obs,
                &current_rotations,
                &current_translations,
                &mut groups,
                &group_index_by_id,
                opts,
                pure_focal_scene,
            )?
        } else {
            false
        };

        if obs.optimize.optimize_poses && (changed || iter == 0) {
            if obs.rig.is_some() {
                let (new_rots, derived_trans) = rotations_from_tracks_v2_with_rig(
                    obs,
                    &current_translations,
                    &groups,
                    &group_index_by_id,
                    opts,
                )?;
                let (group_for_image, _imgs, _slots, group_is_fixed) = rig_grouping_for_obs_v2(obs);

                // Respect fixed_images at the rig-instance level (fix any instance that contains a fixed image).
                let pinned: Vec<bool> = (0..current_rotations.len())
                    .map(|i| {
                        obs.optimize.fixed_images.contains(&(i as u32))
                            || group_for_image
                                .get(i)
                                .and_then(|g| group_is_fixed.get(*g).copied())
                                .unwrap_or(false)
                    })
                    .collect();
                let onto =
                    adopt_rotations_around_pinned(obs, &mut current_rotations, &new_rots, &pinned);
                for (i, t) in derived_trans.into_iter().enumerate() {
                    if pinned[i] || !obs.viewpoint_images.contains(&(i as u32)) {
                        continue;
                    }
                    if let Some(t) = t {
                        current_translations[i] = onto.map_or(t, |g| g * t);
                    }
                }
            } else if pure_focal_scene {
                // Rotation-only: use the closed-form V1 estimator (see
                // v1_refit_rotations); the world-position alternation plateaus
                // ~0.7 deg short of the solution.
                let new_rots = v1_refit_rotations(obs, &groups, &group_index_by_id, opts.root)?;
                // Again, respect fixed_images.
                let pinned: Vec<bool> = (0..current_rotations.len())
                    .map(|i| obs.optimize.fixed_images.contains(&(i as u32)))
                    .collect();
                adopt_rotations_around_pinned(obs, &mut current_rotations, &new_rots, &pinned);
            } else {
                let new_rots = rotations_from_tracks_v2(
                    obs,
                    &current_translations,
                    &current_rotations,
                    &groups,
                    &group_index_by_id,
                    opts,
                )?;
                // Again, respect fixed_images.
                for i in 0..current_rotations.len() {
                    let is_fixed = obs.optimize.fixed_images.contains(&(i as u32));
                    if !is_fixed {
                        current_rotations[i] = new_rots[i];
                    }
                }
            }
        }

        if obs.optimize.optimize_viewpoint && (iter > 0 || !obs.optimize.optimize_poses) {
            let new_trans =
                translations_from_tracks_v2(obs, &current_rotations, &groups, &group_index_by_id)?;
            for i in 0..current_translations.len() {
                let is_fixed = obs.optimize.fixed_images.contains(&(i as u32));
                if !is_fixed
                    && obs.viewpoint_images.contains(&(i as u32))
                    && !rig_locked_translation.get(i).copied().unwrap_or(false)
                    && vp_update_allowed(i)
                {
                    current_translations[i] = new_trans[i];
                }
            }
        }

        iter_done = iter + 1;
        if optimize_groups && !changed && iter > 0 {
            break;
        }
    }

    // Joint lens+pose LM polish (ADR-0010): for distortion self-calib scenes
    // the coordinate-descent alternation scores against stale rotations
    // (gauge coupling — the documented mixed-focal divergence), and the
    // per-candidate rotation refits that fix the pure-focal case destabilize
    // strong distortion. The LM moves (focal scale, k1..k3, rotations)
    // jointly with the lens regularization folded in as residual rows, and
    // its result is adopted only when it lowers the same objective. Pure
    // -focal scenes keep their exact closed-form path (gated off here).
    let lm_disabled = std::env::var("AURASTITCH_DISABLE_LM_POLISH").is_ok();
    if matches!(obs.optimize.self_calib.as_str(), "focal+dist" | "full")
        && !pure_focal_scene
        && !lm_disabled
    {
        if let Ok(Some((lm_rotations, lm_groups))) = crate::ba_lm::joint_lm_polish(
            obs,
            &current_rotations,
            &current_translations,
            &groups,
            &group_index_by_id,
            opts.root,
            obs.optimize.self_calib_iters.clamp(4, 30),
        ) {
            current_rotations = lm_rotations;
            groups = lm_groups;
        }
    }

    // Final gate: NaN poses (e.g. a zero/norm-less track bearing sum slipping
    // past the per-track guards) must fail the solve with a clear error
    // instead of propagating into cameras/renders.
    for (i, r) in current_rotations.iter().enumerate() {
        if !r.iter().all(|v| v.is_finite()) {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "bundle adjustment produced a non-finite rotation for image {i}; control-point geometry may be degenerate"
                ),
            });
        }
    }
    for (i, t) in current_translations.iter().enumerate() {
        if !t.iter().all(|v| v.is_finite()) {
            return Err(crate::Error::InvalidControlPoints {
                message: format!(
                    "bundle adjustment produced a non-finite translation for image {i}; control-point geometry may be degenerate"
                ),
            });
        }
    }

    let cameras = apply_groups_to_cameras(
        obs,
        &current_rotations,
        &current_translations,
        &groups,
        &group_index_by_id,
    );

    let mut sum = 0.0f64;
    let mut n = 0u32;
    let mut plane_fallback_count = 0usize;
    let mut invalid_error_count = 0usize;
    let mut viewpoint_errors = BTreeMap::new(); // image_idx -> (sum_err, count)

    let pairs = build_pair_obs_from_tracks_v1(&observations_v2_to_v1(obs))?;
    let mut pair_errors: Vec<f64> = Vec::with_capacity(pairs.len());
    let plane_axis = viewpoint_plane_axis_v2(obs);
    for p in pairs {
        let i = p.image_i;
        let j = p.image_j;
        let p_i = lens_params_for_image_v2(obs, i, &groups, &group_index_by_id);
        let (_w_i, h_i) = obs.image_sizes.get(i).copied().unwrap_or((1, 1));
        let rs_i = rolling_shutter_for_image_v2(obs, i, &groups, &group_index_by_id);
        // A pixel with no invertible preimage (radtan valid-domain guard)
        // scores the invalid sentinel and counts toward
        // `invalid_error_count`, exactly like a behind-camera / out-of-range
        // pair below — the metric degrades instead of aborting the solve.
        let Some(bi_row) = bearing_from_pixel_yup(&p_i, p.point_i[0], p.point_i[1]) else {
            sum += INVALID_REPROJECTION_ERROR_PX;
            pair_errors.push(INVALID_REPROJECTION_ERROR_PX);
            n += 1;
            invalid_error_count += 1;
            continue;
        };
        let bi = rs_correct_bearing_from_pixel_v2(rs_i, p.point_i[1], h_i, bi_row);

        let r_i = current_rotations[i];

        // Direction from camera j to the point camera i sees along wdir = r_i * bi.
        // The flat-plane world point is only meaningful for viewpoint
        // correction (cameras genuinely displaced). For rotation-only
        // scenes the cameras share a center and the consistent world locus is
        // the unit sphere — projecting a plane point here inflated the error
        // of geometrically-correct solutions and made V2 results
        // incomparable with the V1 sweep metric.
        let wdir = r_i * bi;
        let seen = direction_via_plane_v2(plane_axis, &current_translations, i, j, wdir);
        if seen.is_none() && plane_axis.is_some() {
            plane_fallback_count += 1;
        }
        let seen = seen.unwrap_or_else(|| wdir.normalize());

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
            &current_rotations,
            &groups,
            &group_index_by_id,
            i,
            seen,
            &oi,
        )?;
        sum += err;
        pair_errors.push(err);
        n += 1;
        if err >= INVALID_REPROJECTION_THRESHOLD_PX {
            invalid_error_count += 1;
        }

        if obs.viewpoint_images.contains(&(j as u32)) {
            let entry = viewpoint_errors.entry(j as u32).or_insert((0.0, 0));
            entry.0 += err;
            entry.1 += 1;
        }
    }
    let mean = if n > 0 { sum / (n as f64) } else { 0.0 };
    // True median of the same per-pair distribution the mean is computed
    // over; the reports used to label the mean itself as "median".
    let median = if pair_errors.is_empty() {
        0.0
    } else {
        pair_errors.sort_by(|a, b| a.total_cmp(b));
        let mid = pair_errors.len() / 2;
        if pair_errors.len().is_multiple_of(2) {
            (pair_errors[mid - 1] + pair_errors[mid]) / 2.0
        } else {
            pair_errors[mid]
        }
    };

    if plane_fallback_count > 0 {
        tracing::warn!(
            "{} of {} track error-stat entries used the unit-sphere world_pos fallback because the plane intersection failed; their errors are mixed into mean_reprojection_error",
            plane_fallback_count,
            n
        );
    }

    let mut warnings = Vec::new();
    if invalid_error_count > 0 {
        warnings.push(format!(
            "{invalid_error_count} of {n} track error entries could not be projected (behind camera / out of lens range) and scored the {INVALID_REPROJECTION_ERROR_PX:.0}px sentinel; mean_reprojection_error is inflated by degenerate tracks, not necessarily a bad solve"
        ));
        tracing::warn!(
            "{} of {} track error-stat entries hit the invalid-reprojection sentinel; mean_reprojection_error is dominated by degenerate tracks",
            invalid_error_count,
            n
        );
    }
    for (idx, (sum_err, count)) in viewpoint_errors {
        let avg = sum_err / (count as f64);
        // Lower threshold to be more sensitive, especially in small projects.
        if (avg > mean * 1.5 && avg > 5.0) || avg > 20.0 {
            warnings.push(format!(
                "Image {idx} viewpoint correction assumption violated (high error: {:.2}px vs mean {:.2}px). Points might not be on a flat plane.",
                avg, mean
            ));
        }
    }

    for g in &groups {
        if let Some(rs) = g.rolling_shutter {
            if rs.enabled {
                let max_abs = rs
                    .yaw_rad
                    .abs()
                    .max(rs.pitch_rad.abs())
                    .max(rs.roll_rad.abs());
                if max_abs < 1e-9 {
                    warnings.push(format!(
                        "Lens group '{}' rolling shutter is enabled but parameters are zero; disable it or enable optimize_rolling_shutter.",
                        g.id
                    ));
                } else if max_abs > 0.3 {
                    warnings.push(format!(
                        "Lens group '{}' rolling shutter parameters are large ({:.3} rad across frame); model assumptions may not hold.",
                        g.id, max_abs
                    ));
                }
            }
        }
    }

    Ok(BundleResultV2 {
        version: 2,
        cameras,
        lens_groups: groups,
        image_lens_group_ids: obs.image_lens_group_ids.clone(),
        mean_reprojection_error: mean,
        median_reprojection_error: median,
        iterations: iter_done,
        converged: true,
        warnings,
    })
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

/// World-space direction vectors implied by the horizontal/vertical line
/// constraints at the given solved poses: vertical lines contribute their
/// plane normal (`wa x wb`, horizontal once the line is vertical); horizontal
/// lines contribute both endpoint bearings (on the horizon plane once level).
/// Shared by the render-time straightening descent and the optimizer
/// level-second-pass; the vector order is part of both
/// behaviors' determinism contracts.
fn collect_straightening_vectors(
    obs: &obs_schema::ObservationsV1,
    cameras: &[CameraPose],
    rotations: &[Matrix3<f64>],
    constraints: &[StraightenConstraint],
) -> Result<Vec<Vector3<f64>>, crate::Error> {
    let mut vectors = Vec::new();

    for c in constraints {
        match c {
            StraightenConstraint::VerticalLine {
                image_idx,
                point_a,
                point_b,
            } => {
                let idx = *image_idx as usize;
                if idx >= rotations.len() {
                    continue;
                }
                let ba = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_a)?;
                let bb = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_b)?;
                let wa = rotations[idx] * ba;
                let wb = rotations[idx] * bb;
                // The cross product's length is the sine of the angle between
                // the ends: too short a line has no usable direction.
                if let Some(n) = wa.cross(&wb).try_normalize(1e-3) {
                    vectors.push(n);
                }
            }
            StraightenConstraint::HorizontalLine {
                image_idx,
                point_a,
                point_b,
            } => {
                let idx = *image_idx as usize;
                if idx >= rotations.len() {
                    continue;
                }
                let ba = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_a)?;
                let bb = camera_bearing_from_inputs(&obs.image_sizes, cameras, idx, *point_b)?;
                let wa = rotations[idx] * ba;
                let wb = rotations[idx] * bb;
                vectors.push(wa);
                vectors.push(wb);
            }
        }
    }

    Ok(vectors)
}

pub fn compute_straightening_rotation_angles(
    obs: &obs_schema::ObservationsV1,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<(f64, f64), crate::Error> {
    if constraints.is_empty() {
        return Ok((0.0, 0.0));
    }

    let rotations: Vec<Matrix3<f64>> = cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect();

    let vectors = collect_straightening_vectors(obs, cameras, &rotations, constraints)?;

    if vectors.is_empty() {
        return Ok((0.0, 0.0));
    }

    // Minimize sum((Rx(p)*Rz(r)*v).y^2) with damped Gauss-Newton steps, which
    // scale with the curvature: a fixed gradient step ends short of level for
    // a few lines and overshoots, up to upside down, for more than a hundred.
    // Matches rotation order in panorama.rs (Rx * Rz) when Yaw is ignored.
    let cost_at = |pitch: f64, roll: f64| -> f64 {
        let ((sp, cp), (sr, cr)) = (pitch.sin_cos(), roll.sin_cos());
        vectors
            .iter()
            .map(|v| (cp * (sr * v.x + cr * v.y) - sp * v.z).powi(2))
            .sum()
    };
    let (mut pitch, mut roll) = (0.0f64, 0.0f64);
    let mut cost = cost_at(pitch, roll);
    // Relative to the curvature. It never vanishes, so a direction the lines
    // say nothing about (a single vertical line leaves one) stays put.
    let mut damping = 1e-3;
    for _ in 0..100 {
        let ((sp, cp), (sr, cr)) = (pitch.sin_cos(), roll.sin_cos());
        let (mut h_pp, mut h_pr, mut h_rr, mut g_p, mut g_r) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for v in &vectors {
            let tilted = sr * v.x + cr * v.y;
            let y = cp * tilted - sp * v.z;
            let y_dp = -sp * tilted - cp * v.z;
            let y_dr = cp * (cr * v.x - sr * v.y);
            h_pp += y_dp * y_dp;
            h_pr += y_dp * y_dr;
            h_rr += y_dr * y_dr;
            g_p += y * y_dp;
            g_r += y * y_dr;
        }
        let shift = damping * (h_pp + h_rr);
        let (a, d) = (h_pp + shift, h_rr + shift);
        let det = a * d - h_pr * h_pr;
        if det <= 0.0 || !det.is_finite() {
            break;
        }
        let step_p = -(d * g_p - h_pr * g_r) / det;
        let step_r = -(a * g_r - h_pr * g_p) / det;
        let trial = cost_at(pitch + step_p, roll + step_r);
        if trial <= cost {
            pitch += step_p;
            roll += step_r;
            cost = trial;
            damping = (damping * 0.1).max(1e-9);
        } else {
            damping *= 10.0;
        }
        if step_p.hypot(step_r) < 1e-12 {
            break;
        }
    }

    Ok((pitch.to_degrees(), roll.to_degrees()))
}

/// Level-in-second-pass outcome: a single shared world rotation computed AFTER the
/// main solve from the horizontal/vertical line constraints only, to be
/// applied to every solved pose (rotations and translations alike, leaving
/// relative geometry and the solver's own metric untouched — the ADR-0017
/// auto-level application shape).
#[derive(Debug, Clone, PartialEq)]
pub struct LevelSecondPassPlan {
    /// Whether the world rotation should be (was) applied.
    pub applied: bool,
    /// Shared world rotation (y-up solver frame, ADR-0011); identity unless
    /// `applied`.
    pub rotation: Matrix3<f64>,
    /// Horizontal line constraints considered (feeding the horizon estimate).
    pub horizontal_lines: u32,
    /// Vertical line constraints considered (feeding the horizon estimate).
    pub vertical_lines: u32,
    /// Angle between the constraint-derived world up and world up before
    /// leveling, in degrees (0.0 when no plan was computed).
    pub mean_tilt_before_deg: f64,
    /// Deterministic reason the pass was skipped (`None` when applied).
    pub skipped_reason: Option<&'static str>,
}

/// Second-smallest scatter eigenvalue below this (relative to the trace)
/// means the constraints do not determine a unique horizon normal (e.g. a
/// single line, or collinear endpoints) and leveling would be a guess.
const LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE_RATIO: f64 = 1e-6;
/// Floor for the same degeneracy check so an exact-but-tiny scatter cannot
/// pass on float noise alone.
const LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE: f64 = 1e-12;

impl LevelSecondPassPlan {
    fn skipped(reason: &'static str, horizontal_lines: u32, vertical_lines: u32) -> Self {
        Self {
            applied: false,
            rotation: Matrix3::identity(),
            horizontal_lines,
            vertical_lines,
            mean_tilt_before_deg: 0.0,
            skipped_reason: Some(reason),
        }
    }
}

/// Compute the deterministic level-in-second-pass plan: estimate the world up
/// direction from the horizontal/vertical line constraints at the given
/// solved poses and build the shared rotation (ADR-0017 axis-angle shape)
/// that maps it onto world up.
///
/// Constraint geometry (mirrors `compute_straightening_rotation_angles`):
/// horizontal line CPs contribute their endpoint bearings — they must land on
/// the horizon plane (y = 0) after leveling, constraining pitch/roll; vertical
/// line CPs contribute their plane normal — it must become horizontal (the
/// line vertical). Every constraint vector must end up perpendicular to the
/// world up, so the up direction is the least-squares null direction of the
/// scatter `M = sum(v v^T)` (smallest eigenvector, deterministic symmetric
/// eigen decomposition). Yaw is a gauge DOF for levelness (a pure yaw change
/// preserves every y component), so — matching the metadata auto-level — the
/// rotation axis stays horizontal and the average yaw direction is preserved.
pub fn level_second_pass_plan(
    obs: &obs_schema::ObservationsV1,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<LevelSecondPassPlan, crate::Error> {
    let horizontal_lines = constraints
        .iter()
        .filter(|c| matches!(c, StraightenConstraint::HorizontalLine { .. }))
        .count() as u32;
    let vertical_lines = constraints
        .iter()
        .filter(|c| matches!(c, StraightenConstraint::VerticalLine { .. }))
        .count() as u32;

    let rotations: Vec<Matrix3<f64>> = cameras
        .iter()
        .map(|c| rotation_array_to_matrix(&c.rotation))
        .collect();
    let vectors = collect_straightening_vectors(obs, cameras, &rotations, constraints)?;

    if vectors.is_empty() {
        return Ok(LevelSecondPassPlan::skipped(
            "no_horizontal_vertical_constraints",
            horizontal_lines,
            vertical_lines,
        ));
    }

    // The constraint-derived up direction is the smallest eigenvector of the
    // scatter of "must be horizontal after leveling" vectors.
    let mut scatter = Matrix3::<f64>::zeros();
    for v in &vectors {
        scatter += v * v.transpose();
    }
    let eig = nalgebra::linalg::SymmetricEigen::new(scatter);
    // Deterministic ascending pick of the two smallest eigenvalues (total
    // order, index as the tie-break — matching the matching.rs pattern).
    let mut order: Vec<usize> = (0..3).collect();
    order.sort_by(|&a, &b| {
        eig.eigenvalues[a]
            .total_cmp(&eig.eigenvalues[b])
            .then_with(|| a.cmp(&b))
    });
    let (smallest, second) = (order[0], order[1]);
    let trace = scatter[(0, 0)] + scatter[(1, 1)] + scatter[(2, 2)];
    let second_floor = (trace * LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE_RATIO)
        .max(LEVEL_SECOND_PASS_MIN_SECOND_EIGENVALUE);
    if !eig.eigenvalues[second].is_finite() || eig.eigenvalues[second] <= second_floor {
        // Rank-deficient scatter: the constraints span fewer than two
        // independent directions, so the horizon normal is underdetermined.
        return Ok(LevelSecondPassPlan::skipped(
            "insufficient_constraints",
            horizontal_lines,
            vertical_lines,
        ));
    }

    let mut up = Vector3::<f64>::new(
        eig.eigenvectors[(0, smallest)],
        eig.eigenvectors[(1, smallest)],
        eig.eigenvectors[(2, smallest)],
    );
    // Eigenvector sign is arbitrary. The solved world is upright (its up is a
    // camera's up), so up is the direction with a positive y; picking by the
    // largest component turned views pitched past 45 degrees upside down.
    // An exactly horizontal one takes its largest component positive (lowest
    // index winning ties), so equal inputs always yield the same rotation.
    let mut pivot = 1usize;
    if up.y.abs() <= 1e-12 {
        pivot = if up.z.abs() > up.x.abs() { 2 } else { 0 };
    }
    if up[pivot] < 0.0 {
        up = -up;
    }
    if !up.iter().all(|v| v.is_finite()) || up.norm() < 1e-9 {
        return Ok(LevelSecondPassPlan::skipped(
            "degenerate_up",
            horizontal_lines,
            vertical_lines,
        ));
    }
    let up = up.normalize();

    let tilt_deg = up.y.clamp(-1.0, 1.0).acos().to_degrees();
    if tilt_deg < crate::alignment::metadata_placement::AUTO_LEVEL_MIN_TILT_DEG {
        return Ok(LevelSecondPassPlan {
            applied: false,
            rotation: Matrix3::identity(),
            horizontal_lines,
            vertical_lines,
            mean_tilt_before_deg: tilt_deg,
            skipped_reason: Some("already_level"),
        });
    }

    let Some(rotation) = crate::alignment::metadata_placement::rotation_leveling_up_to_world_up(up)
    else {
        return Ok(LevelSecondPassPlan::skipped(
            "degenerate_axis",
            horizontal_lines,
            vertical_lines,
        ));
    };
    debug_assert!(
        ((rotation * up) - Vector3::new(0.0, 1.0, 0.0)).norm() < 1e-9,
        "level-second-pass rotation must map the constraint-derived up onto world up"
    );
    Ok(LevelSecondPassPlan {
        applied: true,
        rotation,
        horizontal_lines,
        vertical_lines,
        mean_tilt_before_deg: tilt_deg,
        skipped_reason: None,
    })
}

pub fn level_second_pass_plan_v2(
    obs: &obs_schema::ObservationsV2,
    cameras: &[CameraPose],
    constraints: &[StraightenConstraint],
) -> Result<LevelSecondPassPlan, crate::Error> {
    let v1 = observations_v2_to_v1(obs);
    level_second_pass_plan(&v1, cameras, constraints)
}

/// Apply the level-in-second-pass plan to solved cameras (single shared world
/// rotation over every rotation and translation; see
/// [`crate::alignment::metadata_placement::apply_world_rotation`]).
pub fn apply_level_second_pass(cameras: &mut [CameraPose], plan: &LevelSecondPassPlan) {
    if !plan.applied {
        return;
    }
    crate::alignment::metadata_placement::apply_world_rotation(cameras, &plan.rotation);
}

#[cfg(test)]
mod tests {
    #[test]
    fn fixed_prefix_keeps_its_seeds_and_carries_new_images_along() {
        let arr = |m: Matrix3<f64>| -> [[f64; 3]; 3] {
            std::array::from_fn(|i| std::array::from_fn(|j| m[(i, j)]))
        };
        let pose = |m: Matrix3<f64>, f: f64| CameraPose {
            rotation: arr(m),
            focal_length_px: f,
            lens: None,
            ca: None,
            translation: None,
        };
        let yaw = |deg: f64| {
            let (s, c) = deg.to_radians().sin_cos();
            Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
        };
        let pitch = |deg: f64| {
            let (s, c) = deg.to_radians().sin_cos();
            Matrix3::new(1.0, 0.0, 0.0, 0.0, c, -s, 0.0, s, c)
        };
        // The solve's frame differs from the seeds' by `offset`.
        let offset = pitch(7.0) * yaw(-12.0);
        let seeds = [pose(yaw(0.0), 900.0), pose(yaw(20.0), 900.0)];
        let mut solved = vec![
            pose(offset * yaw(0.0), 880.0),
            pose(offset * yaw(20.0), 880.0),
            pose(offset * yaw(40.0), 880.0),
        ];
        anchor_to_fixed_prefix(&mut solved, &seeds, 2);
        assert_eq!(solved[0].rotation, seeds[0].rotation);
        assert_eq!(solved[1].rotation, seeds[1].rotation);
        assert_eq!(solved[1].focal_length_px, 900.0);
        let carried = rotation_array_to_matrix(&solved[2].rotation);
        assert!((carried - yaw(40.0)).abs().max() < 1e-12, "{carried}");
        assert_eq!(solved[2].focal_length_px, 880.0);
    }

    use super::*;

    #[test]
    fn diagnostics_and_straightening_use_solved_intrinsics() {
        let (w, h) = (1000, 800);
        let pose = |f, rotation, translation| CameraPose {
            rotation: mat3_to_arr(rotation),
            focal_length_px: f,
            lens: None,
            ca: None,
            translation,
        };
        let solved = vec![
            pose(600.0, Matrix3::identity(), Some([0.0, 0.0, 0.0])),
            pose(600.0, rot_y(0.15), Some([0.08, 0.0, 0.0])),
        ];
        let point = Vector3::new(0.3, 0.18, 1.0);
        let observations = solved
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let t = Vector3::from_row_slice(&c.translation.unwrap());
                let bearing = rotation_array_to_matrix(&c.rotation).transpose() * (point - t);
                let (x_px, y_px) = bearing_to_pixel_pinhole_yup(w, h, c.focal_length_px, bearing);
                obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx: 0,
                    x_px,
                    y_px,
                    weight: 1.0,
                    enabled: true,
                    source: "manual".into(),
                    user_id: None,
                }
            })
            .collect();
        let mut obs = obs_schema::ObservationsV1 {
            version: 1,
            observations,
            image_sizes: vec![(w, h); 2],
            initial_cameras: solved.clone(),
        };
        for c in &mut obs.initial_cameras {
            c.focal_length_px = 300.0;
        }
        let result = compute_track_diagnostics(&obs, &solved, "z").unwrap();
        assert_eq!(result[0].points, 2);
        assert!(result[0].max_error_px < 1e-8, "{:?}", result[0]);
        let wrong = compute_track_diagnostics(&obs, &obs.initial_cameras, "z").unwrap();
        assert!(wrong[0].max_error_px > 1.0);

        let constraints = vec![
            StraightenConstraint::HorizontalLine {
                image_idx: 0,
                point_a: [200.0, 270.0],
                point_b: [800.0, 300.0],
            },
            StraightenConstraint::VerticalLine {
                image_idx: 1,
                point_a: [450.0, 150.0],
                point_b: [480.0, 650.0],
            },
        ];
        let seeded_plan = level_second_pass_plan(&obs, &solved, &constraints).unwrap();
        let seeded_angles =
            compute_straightening_rotation_angles(&obs, &solved, &constraints).unwrap();
        obs.initial_cameras = solved.clone();
        let solved_plan = level_second_pass_plan(&obs, &solved, &constraints).unwrap();
        let solved_angles =
            compute_straightening_rotation_angles(&obs, &solved, &constraints).unwrap();
        assert_eq!(seeded_plan, solved_plan);
        assert_eq!(seeded_angles, solved_angles);
        let different = level_second_pass_plan(
            &obs,
            &obs.initial_cameras
                .iter()
                .cloned()
                .map(|mut c| {
                    c.focal_length_px = 300.0;
                    c
                })
                .collect::<Vec<_>>(),
            &constraints,
        )
        .unwrap();
        assert!((different.rotation - solved_plan.rotation).norm() > 1e-3);
    }

    #[test]
    fn diagnostics_use_solved_lens_parameters() {
        let lens = crate::lens::LensParams {
            fx: 600.0,
            fy: 610.0,
            cx: 499.5,
            cy: 399.5,
            k1: 0.03,
            ..crate::lens::LensParams::from_image_size_default(1000, 800)
        };
        let cameras: Vec<_> = [Matrix3::identity(), rot_y(0.15)]
            .into_iter()
            .map(|r| CameraPose {
                rotation: mat3_to_arr(r),
                focal_length_px: 600.0,
                lens: Some(lens),
                ca: None,
                translation: None,
            })
            .collect();
        let world = Vector3::new(0.2, 0.1, 1.0);
        let observations = cameras
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let bearing = rotation_array_to_matrix(&c.rotation).transpose() * world;
                let (x_px, y_px) = bearing_to_pixel_yup(c.lens.as_ref().unwrap(), bearing).unwrap();
                obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx: 0,
                    x_px,
                    y_px,
                    weight: 1.0,
                    enabled: true,
                    source: "manual".into(),
                    user_id: None,
                }
            })
            .collect();
        let mut seeds = cameras.clone();
        for c in &mut seeds {
            c.lens.as_mut().unwrap().fx = 300.0;
        }
        let obs = obs_schema::ObservationsV1 {
            version: 1,
            observations,
            image_sizes: vec![(1000, 800); 2],
            initial_cameras: seeds,
        };
        let result = compute_track_diagnostics(&obs, &cameras, "z").unwrap();
        assert!(result[0].max_error_px < 1e-5, "{:?}", result[0]);
        let wrong = compute_track_diagnostics(&obs, &obs.initial_cameras, "z").unwrap();
        assert!(wrong[0].max_error_px > 1.0);
    }

    /// Expected bits for `objective_tracks_v2_value_is_bit_stable`, captured
    /// from the pre-refactor implementation (see the test's doc comment for
    /// why these bits are platform-independent).
    // Re-pin (2026-11-03): the radtan valid-domain guard made the old
    // generated-at-400 90°-yaw construction (off-frame x ≈ 1800) score the
    // ADR-0010 invalid sentinel on every pair; the fixture now generates the
    // yaw camera at f=50 (in-frame, x ≈ 400) with per-group objective focals
    // (412.5 / 49) so the pin stays a real-arithmetic residual (mixed huber
    // branches). Rotation entries remain exactly representable and the lens
    // path uses only correctly-rounded ops, so the bits stay
    // platform-independent. Old pin: "4082b87ec6f37683".
    const PINNED_OBJECTIVE_BITS: &str = "40135e51866da81f";

    /// End-to-end orientation guard for the solve: synthetic observations are
    /// generated from physically-placed world points (y-up, z-forward) through
    /// the same y-up pixel convention the render uses. The solved rotations
    /// must equal the ground-truth physical rotations — if the solver's world
    /// frame ever drifts back to the pixel-space y-down convention, the solved
    /// rotations come out y-reflected (F·R·F) and every rendered panorama is
    /// vertically flipped (sky at the bottom) while this test fails here.
    #[test]
    fn solved_rotations_match_physical_yup_world() {
        let (w, h) = (400u32, 300u32);
        let f = 400.0;
        let truth_a = Matrix3::identity();
        let truth_b = rot_y(0.12);

        // World points on the z=1 plane, y-up (sky points have y > 0).
        let world = [
            Vector3::new(-0.20, 0.15, 1.0),
            Vector3::new(0.10, 0.18, 1.0),
            Vector3::new(-0.05, -0.10, 1.0),
            Vector3::new(0.22, -0.05, 1.0),
            Vector3::new(0.02, 0.02, 1.0),
        ];
        let project = |r: Matrix3<f64>, p: Vector3<f64>| -> (f64, f64) {
            let b_cam = (r.transpose() * p).normalize();
            bearing_to_pixel_pinhole_yup(w, h, f, b_cam)
        };

        let mut observations = Vec::new();
        for p in world {
            let (xa, ya) = project(truth_a, p);
            let (xb, yb) = project(truth_b, p);
            observations.push(Observation {
                image_i: 0,
                point_i: [xa, ya],
                image_j: 1,
                point_j: [xb, yb],
            });
        }

        let obs = ObservationsV1 {
            version: 1,
            observations,
            image_sizes: vec![(w, h), (w, h)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: f,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: f,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
        };

        let res = solve_observations_v1(&obs, BaOptions { root: 0 }).unwrap();
        assert!(
            res.mean_reprojection_error < 0.5,
            "synthetic inliers must solve cleanly, got {}",
            res.mean_reprojection_error
        );

        // The solved rotation for camera B must be the physical yaw rotation,
        // not its y-reflection. Compare element-wise against the truth.
        let got = res.cameras[1].rotation;
        let want = mat3_to_arr(truth_b);
        for i in 0..3 {
            for j in 0..3 {
                assert!(
                    (got[i][j] - want[i][j]).abs() < 1e-6,
                    "solved rotation[{i}][{j}] = {} != physical {} (solver world frame flipped?)",
                    got[i][j],
                    want[i][j]
                );
            }
        }

        // And through the render boundary: world-up must land in the top half
        // of the solved camera's image.
        let up_dir = Vector3::new(0.0, 0.5f64.sin(), 0.5f64.cos());
        let b_cam = rotation_array_to_matrix(&res.cameras[0].rotation).transpose() * up_dir;
        let (_, sy) = bearing_to_pixel_pinhole_yup(w, h, f, b_cam);
        assert!(
            sy < h as f64 * 0.5,
            "world-up must sample the source top half; got sy={sy}"
        );
    }

    fn mat3_to_arr(m: Matrix3<f64>) -> [[f64; 3]; 3] {
        [
            [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
            [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
            [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
        ]
    }

    fn rot_y(yaw: f64) -> Matrix3<f64> {
        let (s, c) = yaw.sin_cos();
        Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
    }

    fn project_pixel_with_rs(
        p: &crate::lens::LensParams,
        rs: Option<&crate::lens::RollingShutterParamsV1>,
        w: u32,
        h: u32,
        bearing_ref: Vector3<f64>,
    ) -> Option<[f64; 2]> {
        let mut y = (h as f64 - 1.0) * 0.5;
        let mut out = None;
        for _ in 0..3 {
            let b_row = rs_apply_for_projection_v2(rs, y, h, bearing_ref);
            let (u, v) = bearing_to_pixel_yup(p, b_row)?;
            if !(u.is_finite() && v.is_finite()) {
                return None;
            }
            // Clamp y into the valid image range to keep iteration stable.
            y = v.clamp(0.0, (h as f64 - 1.0).max(0.0));
            if u < 0.0 || v < 0.0 || u > (w as f64 - 1.0) || v > (h as f64 - 1.0) {
                return None;
            }
            out = Some([u, v]);
        }
        out
    }

    fn synthetic_obs_v2_with_rs(
        rs_for_generation: crate::lens::RollingShutterParamsV1,
        rs_in_group: Option<crate::lens::RollingShutterParamsV1>,
        optimize_rolling_shutter: bool,
    ) -> obs_schema::ObservationsV2 {
        let (w, h) = (640u32, 480u32);
        let p = crate::lens::LensParams {
            fx: 800.0,
            fy: 800.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        // Use 3 fixed cameras so RS-induced row-dependent motion cannot be
        // perfectly explained away by per-track 3D point placement.
        let r0 = Matrix3::identity();
        let r1 = rot_y(0.12);
        let r2 = rot_y(-0.12);
        let cams = vec![
            CameraPose {
                rotation: mat3_to_arr(r0),
                focal_length_px: p.fx,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: mat3_to_arr(r1),
                focal_length_px: p.fx,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: mat3_to_arr(r2),
                focal_length_px: p.fx,
                lens: Some(p),
                ca: None,
                translation: None,
            },
        ];

        let mut observations = Vec::new();
        let mut track_id = 0u32;
        // Deterministic grid of points on the Z=1 plane.
        for gy in 0..6 {
            for gx in 0..8 {
                let x = -0.5 + (gx as f64) * (1.0 / 7.0);
                let y = -0.35 + (gy as f64) * (0.7 / 5.0);
                let world_pos = Vector3::new(x, y, 1.0);

                // Require visibility in all cameras to ensure multi-view
                // inconsistency shows up as reprojection error when RS is not modeled.
                let mut per_cam = Vec::with_capacity(3);
                for (img_idx, r) in [r0, r1, r2].iter().enumerate() {
                    let b_ref = (r.transpose() * world_pos).normalize();
                    let Some([u, v]) =
                        project_pixel_with_rs(&p, Some(&rs_for_generation), w, h, b_ref)
                    else {
                        per_cam.clear();
                        break;
                    };
                    per_cam.push((img_idx as u32, u, v));
                }

                if per_cam.len() == 3 {
                    for (image_idx, u, v) in per_cam {
                        observations.push(obs_schema::ObservationV1 {
                            image_idx,
                            point_idx: track_id,
                            x_px: u,
                            y_px: v,
                            weight: 1.0,
                            enabled: true,
                            source: "auto".to_string(),
                            user_id: None,
                        });
                    }
                }
                track_id += 1;
            }
        }

        obs_schema::ObservationsV2 {
            version: 2,
            observations,
            image_sizes: vec![(w, h), (w, h), (w, h)],
            initial_cameras: cams,
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: rs_in_group,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string(), "lg0".to_string()],
            optimize: obs_schema::OptimizeV1 {
                optimize_poses: false,
                optimize_lens: false,
                optimize_rolling_shutter,
                ..obs_schema::OptimizeV1::default()
            },
            viewpoint_images: vec![],
            rig: None,
        }
    }

    #[test]
    fn solve_observations_returns_one_camera_per_image() {
        let obs = ObservationsV1 {
            version: 1,
            observations: vec![Observation {
                image_i: 0,
                image_j: 1,
                point_i: [10.0, 10.0],
                point_j: [12.0, 10.0],
            }],
            image_sizes: vec![(100, 100), (100, 100)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
        };

        let res = solve_observations_v1(&obs, BaOptions::default()).unwrap();
        assert_eq!(res.version, 1);
        assert_eq!(res.cameras.len(), 2);
        assert!(res.mean_reprojection_error.is_finite());
    }

    #[test]
    fn solve_tracks_v1_changes_camera_when_constraints_present() {
        let obs = obs_schema::ObservationsV1 {
            version: 1,
            observations: vec![
                obs_schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 50.0,
                    y_px: 50.0,
                    weight: 3.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                },
                obs_schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 60.0,
                    y_px: 50.0,
                    weight: 3.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                },
                obs_schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 1,
                    x_px: 40.0,
                    y_px: 30.0,
                    weight: 3.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                },
                obs_schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 1,
                    x_px: 52.0,
                    y_px: 29.0,
                    weight: 3.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(100, 100), (100, 100)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
        };

        let res = solve_observations_tracks_v1(&obs, BaOptions::default()).unwrap();
        assert_eq!(res.cameras.len(), 2);
        // Root stays identity; second should not be exactly identity in general.
        assert_ne!(
            res.cameras[1].rotation,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
    }

    #[test]
    fn solve_tracks_v2_respects_fixed_images() {
        let p = crate::lens::LensParams::from_image_size_default(100, 100);
        let mut obs = obs_schema::ObservationsV2 {
            version: 2,
            observations: vec![
                obs_schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 50.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                obs_schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 60.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(100, 100), (100, 100)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: obs_schema::OptimizeV1::default(),
            viewpoint_images: vec![],
            rig: None,
        };

        // Fix image 1.
        obs.optimize.fixed_images = vec![1];

        let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        // Image 1 rotation should remain identity.
        assert_eq!(
            res.cameras[1].rotation,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
    }

    #[test]
    fn rig_mode_enforces_fixed_relative_rotations_and_derives_translations() {
        let p = crate::lens::LensParams::from_image_size_default(640, 480);

        let slot0 = Matrix3::<f64>::identity();
        let slot1 = rot_y(0.2);

        let inst0 = Matrix3::<f64>::identity();
        let inst1 = rot_y(0.35);

        // Two world points on the configured plane.
        let w0 = Vector3::new(0.02, 0.01, 1.0);
        let w1 = Vector3::new(-0.03, 0.015, 1.0);

        let world_from_cam = |inst: Matrix3<f64>, slot: Matrix3<f64>| inst * slot;

        let project = |r_wc: Matrix3<f64>, wpos: Vector3<f64>| -> (f64, f64) {
            let b_cam = (r_wc.transpose() * wpos).normalize();
            bearing_to_pixel_yup(&p, b_cam).unwrap()
        };

        // Image order: i0s0, i0s1, i1s0, i1s1
        let (u00, v00) = project(world_from_cam(inst0, slot0), w0);
        let (u20, v20) = project(world_from_cam(inst1, slot0), w0);
        let (u11, v11) = project(world_from_cam(inst0, slot1), w1);
        let (u31, v31) = project(world_from_cam(inst1, slot1), w1);

        let observations = vec![
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: u00,
                y_px: v00,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 2,
                point_idx: 0,
                x_px: u20,
                y_px: v20,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 1,
                x_px: u11,
                y_px: v11,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 3,
                point_idx: 1,
                x_px: u31,
                y_px: v31,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
        ];

        let cams = (0..4)
            .map(|_| CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: p.fx.max(1.0),
                lens: Some(p),
                ca: None,
                translation: None,
            })
            .collect::<Vec<_>>();

        let rig = obs_schema::RigConstraintsV1 {
            version: 1,
            slots: vec![
                obs_schema::RigSlotConstraintV1 {
                    id: "s0".to_string(),
                    rotation_rig_from_cam: mat3_to_arr(slot0),
                    translation_rig: Some([0.10, 0.0, 0.0]),
                    lock_rotation: true,
                    lock_translation: true,
                },
                obs_schema::RigSlotConstraintV1 {
                    id: "s1".to_string(),
                    rotation_rig_from_cam: mat3_to_arr(slot1),
                    translation_rig: Some([-0.10, 0.0, 0.0]),
                    lock_rotation: true,
                    lock_translation: true,
                },
            ],
            instances: vec!["i0".to_string(), "i1".to_string()],
            image_instance: vec![Some(0), Some(0), Some(1), Some(1)],
            image_slot: vec![Some(0), Some(1), Some(0), Some(1)],
        };

        let obs = obs_schema::ObservationsV2 {
            version: 2,
            observations,
            image_sizes: vec![(640, 480), (640, 480), (640, 480), (640, 480)],
            initial_cameras: cams,
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec![
                "lg0".to_string(),
                "lg0".to_string(),
                "lg0".to_string(),
                "lg0".to_string(),
            ],
            optimize: obs_schema::OptimizeV1 {
                optimize_lens: false,
                optimize_viewpoint: true,
                ..obs_schema::OptimizeV1::default()
            },
            viewpoint_images: vec![0, 1, 2, 3],
            rig: Some(rig),
        };

        let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        assert_eq!(res.cameras.len(), 4);

        let r = |i: usize| {
            let rr = res.cameras[i].rotation;
            rotation_array_to_matrix(&rr)
        };
        let rel01 = r(0).transpose() * r(1);
        let rel23 = r(2).transpose() * r(3);

        // Relative rotations are fixed by the slot transforms.
        let expect_rel = slot0.transpose() * slot1;
        let max_abs = |m: &Matrix3<f64>| m.iter().map(|x| x.abs()).fold(0.0, f64::max);
        assert!(
            max_abs(&(rel01 - expect_rel)) < 1e-6,
            "rel01={rel01:?} expect={expect_rel:?}"
        );
        assert!(
            max_abs(&(rel23 - expect_rel)) < 1e-6,
            "rel23={rel23:?} expect={expect_rel:?}"
        );

        // The second instance should have a non-identity global rotation in this gauge.
        assert!(max_abs(&(r(2) - Matrix3::identity())) > 1e-3);

        // Derived translations are rotated by the solved instance pose.
        for (img_idx, slot_idx, t_slot) in [
            (0usize, 0usize, Vector3::new(0.10, 0.0, 0.0)),
            (1usize, 1usize, Vector3::new(-0.10, 0.0, 0.0)),
            (2usize, 0usize, Vector3::new(0.10, 0.0, 0.0)),
            (3usize, 1usize, Vector3::new(-0.10, 0.0, 0.0)),
        ] {
            let rt_slot = if slot_idx == 0 { slot0 } else { slot1 };
            let r_group = r(img_idx) * rt_slot.transpose();
            let t_pred = r_group * t_slot;
            let t = res.cameras[img_idx].translation.unwrap();
            let t_out = Vector3::new(t[0], t[1], t[2]);
            assert!(
                (t_out - t_pred).norm() < 1e-6,
                "img {img_idx} t_out={t_out:?} t_pred={t_pred:?}"
            );
        }
    }

    #[test]
    fn rig_slot_translations_do_not_implicitly_enable_viewpoint_rendering() {
        let p = crate::lens::LensParams::from_image_size_default(640, 480);

        let observations = vec![
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: 100.0,
                y_px: 100.0,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 0,
                x_px: 110.0,
                y_px: 100.0,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
        ];
        let cams = (0..2)
            .map(|_| CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: p.fx.max(1.0),
                lens: Some(p),
                ca: None,
                translation: None,
            })
            .collect::<Vec<_>>();

        let rig = obs_schema::RigConstraintsV1 {
            version: 1,
            slots: vec![
                obs_schema::RigSlotConstraintV1 {
                    id: "s0".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: Some([0.1, 0.0, 0.0]),
                    lock_rotation: true,
                    lock_translation: true,
                },
                obs_schema::RigSlotConstraintV1 {
                    id: "s1".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: Some([-0.1, 0.0, 0.0]),
                    lock_rotation: true,
                    lock_translation: true,
                },
            ],
            instances: vec!["i0".to_string()],
            image_instance: vec![Some(0), Some(0)],
            image_slot: vec![Some(0), Some(1)],
        };

        let obs = obs_schema::ObservationsV2 {
            version: 2,
            observations,
            image_sizes: vec![(640, 480), (640, 480)],
            initial_cameras: cams,
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: obs_schema::OptimizeV1 {
                optimize_lens: false,
                optimize_viewpoint: false,
                ..obs_schema::OptimizeV1::default()
            },
            viewpoint_images: vec![],
            rig: Some(rig),
        };

        let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        assert_eq!(res.cameras.len(), 2);
        assert!(res.cameras[0].translation.is_none());
        assert!(res.cameras[1].translation.is_none());
    }

    #[test]
    fn solve_tracks_v2_respects_optimize_poses_false() {
        let p = crate::lens::LensParams::from_image_size_default(100, 100);
        let mut obs = obs_schema::ObservationsV2 {
            version: 2,
            observations: vec![
                obs_schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 50.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                obs_schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 60.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(100, 100), (100, 100)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: obs_schema::OptimizeV1::default(),
            viewpoint_images: vec![],
            rig: None,
        };

        obs.optimize.optimize_poses = false;

        let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        // Both images should remain identity.
        assert_eq!(
            res.cameras[0].rotation,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
        assert_eq!(
            res.cameras[1].rotation,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
    }

    /// self_calib="focal" must optimize per-group focal on its own
    /// (optimize_lens stays false): this is what the pipeline's opportunistic
    /// V2 refine sets. The outer gate once ignored self_calib, so the request
    /// silently did nothing.
    #[test]
    fn probe_pose_fit_quality_at_true_focal() {
        let true_fx = 400.0f64;
        let (w, h) = (400.0f64, 300.0f64);
        let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
        let yaw_deg = [0.0, 14.0, 28.0];
        let rot_y = |deg: f64| {
            let t = deg.to_radians();
            [
                [t.cos(), 0.0, t.sin()],
                [0.0, 1.0, 0.0],
                [-t.sin(), 0.0, t.cos()],
            ]
        };
        let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
        let mut observations = Vec::new();
        let mut point_idx = 0u32;
        for py in 1..12 {
            for px in 1..16 {
                let bx = ((px as f64 / 15.0) * (w - 1.0) - cx) / true_fx;
                let by = ((py as f64 / 11.0) * (h - 1.0) - cy) / true_fx;
                let n = (bx * bx + by * by + 1.0).sqrt();
                let d = [bx / n, by / n, 1.0 / n];
                for (i, r) in gt.iter().enumerate() {
                    let b = [
                        r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                        r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                        r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                    ];
                    if b[2] <= 0.1 {
                        continue;
                    }
                    let x = cx + true_fx * (b[0] / b[2]);
                    let y = cy + true_fx * (b[1] / b[2]);
                    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                        continue;
                    }
                    observations.push(obs_schema::ObservationV1 {
                        image_idx: i as u32,
                        point_idx,
                        x_px: x,
                        y_px: y,
                        weight: 1.0,
                        enabled: true,
                        source: "auto".to_string(),
                        user_id: None,
                    });
                }
                point_idx += 1;
            }
        }
        let p = crate::lens::LensParams {
            fx: true_fx,
            fy: true_fx,
            cx,
            cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        let obs = obs_schema::ObservationsV2 {
            version: 2,
            observations,
            image_sizes: vec![(w as u32, h as u32); 3],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: true_fx,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                };
                3
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: Default::default(),
                priors: Default::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(); 3],
            optimize: Default::default(),
            viewpoint_images: vec![],
            rig: None,
        };
        let translations = vec![nalgebra::Vector3::<f64>::zeros(); 3];
        let gidx = [("lg0".to_string(), 0usize)].into_iter().collect();
        let gt_mats: Vec<Matrix3<f64>> = gt.iter().map(rotation_array_to_matrix).collect();
        // Feed the true rotations as the "current" estimate: the alternating
        // fit must hold them as a fixed point.
        let fitted = rotations_from_tracks_v2(
            &obs,
            &translations,
            &gt_mats,
            &obs.lens_groups,
            &gidx,
            BaOptions::default(),
        )
        .unwrap();
        for (i, r) in fitted.iter().enumerate() {
            let gt_m = rotation_array_to_matrix(&gt[i]);
            let err = (r - gt_m).norm();
            let err_t = (r - gt_m.transpose()).norm();
            println!("image {i}: |R-gt|={err:.4}  |R-gt^T|={err_t:.4}");
        }
    }

    /// Rear-facing V2 refit: in a rotation-only scene (no viewpoint images),
    /// a rear camera at a converged pose must HOLD as a fixed point of
    /// rotations_from_tracks_v2. The old track-position pass intersected
    /// every observation with the +z plane even with t = 0, discarding the
    /// entire rear hemisphere — a rear camera then kept zero tracks and the
    /// fallback reset it to its initial (identity) rotation every iteration.
    #[test]
    fn rotations_v2_rear_camera_holds_converged_pose() {
        let true_fx = 400.0f64;
        let (w, h) = (400.0f64, 300.0f64);
        let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);

        let yaw = |deg: f64| {
            let t = deg.to_radians();
            [
                [t.cos(), 0.0, t.sin()],
                [0.0, 1.0, 0.0],
                [-t.sin(), 0.0, t.cos()],
            ]
        };
        // cam0 yaw 0, cam1 yaw 60, cam2 yaw 180. FOV ±~28°: the three visible
        // sectors are disjoint, so every cam2 track is rear-only in the root
        // frame (w.z < 0) — exactly the observations the plane intersection
        // used to throw away.
        let gt = [yaw(0.0), yaw(60.0), yaw(180.0)];

        let mut observations = Vec::new();
        let mut point_idx = 0u32;
        for (i, r) in gt.iter().enumerate() {
            for bxi in -4..=4 {
                for byi in -3..=3 {
                    let bx = (bxi as f64) * 0.08;
                    let by = (byi as f64) * 0.08;
                    let n = (bx * bx + by * by + 1.0).sqrt();
                    let d = [bx / n, by / n, 1.0 / n];
                    // World direction of this track (shared identity across
                    // cameras; here the sectors are disjoint so each track is
                    // observed by exactly one camera).
                    let wd = [
                        r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                        r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                        r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                    ];
                    let _ = wd;
                    let x = cx + true_fx * d[0];
                    let y = cy + true_fx * d[1];
                    observations.push(obs_schema::ObservationV1 {
                        image_idx: i as u32,
                        point_idx,
                        x_px: x,
                        y_px: y,
                        weight: 1.0,
                        enabled: true,
                        source: "auto".to_string(),
                        user_id: None,
                    });
                    point_idx += 1;
                }
            }
        }

        let p = crate::lens::LensParams {
            fx: true_fx,
            fy: true_fx,
            cx,
            cy,
            k1: -0.1,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        let obs = obs_schema::ObservationsV2 {
            version: 2,
            observations,
            image_sizes: vec![(w as u32, h as u32); 3],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: true_fx,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                };
                3
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: Default::default(),
                priors: Default::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(); 3],
            optimize: Default::default(),
            viewpoint_images: vec![],
            rig: None,
        };
        let translations = vec![nalgebra::Vector3::<f64>::zeros(); 3];
        let gidx = [("lg0".to_string(), 0usize)].into_iter().collect();
        let gt_mats: Vec<Matrix3<f64>> = gt.iter().map(rotation_array_to_matrix).collect();

        // All cameras at their converged poses: the refit must hold cam2 at
        // yaw 180 instead of resetting it to identity.
        let fitted = rotations_from_tracks_v2(
            &obs,
            &translations,
            &gt_mats,
            &obs.lens_groups,
            &gidx,
            BaOptions::default(),
        )
        .unwrap();
        for (i, r) in fitted.iter().enumerate() {
            let gt_m = gt_mats[i];
            let cos = ((r.transpose() * gt_m).diagonal().sum() - 1.0) * 0.5;
            let angle_deg = cos.clamp(-1.0, 1.0).acos().to_degrees();
            assert!(
                angle_deg < 1.0,
                "image {i} must hold its converged pose, off by {angle_deg:.3}°"
            );
        }
        // The decisive one: cam2 (rear-facing) is NOT identity.
        let cos_id = ((fitted[2].transpose() * Matrix3::identity())
            .diagonal()
            .sum()
            - 1.0)
            * 0.5;
        let angle_to_identity = cos_id.clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            angle_to_identity > 90.0,
            "rear camera must not collapse toward identity (angle {angle_to_identity:.3}°)"
        );
    }

    #[test]
    fn probe_objective_vs_focal_at_true_rotations() {
        let true_fx = 400.0f64;
        let (w, h) = (400.0f64, 300.0f64);
        let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
        let yaw_deg = [0.0, 14.0, 28.0];
        let rot_y = |deg: f64| {
            let t = deg.to_radians();
            [
                [t.cos(), 0.0, t.sin()],
                [0.0, 1.0, 0.0],
                [-t.sin(), 0.0, t.cos()],
            ]
        };
        let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
        let mut observations = Vec::new();
        let mut point_idx = 0u32;
        for py in 1..12 {
            for px in 1..16 {
                let bx = ((px as f64 / 15.0) * (w - 1.0) - cx) / true_fx;
                let by = ((py as f64 / 11.0) * (h - 1.0) - cy) / true_fx;
                let n = (bx * bx + by * by + 1.0).sqrt();
                let d = [bx / n, by / n, 1.0 / n];
                for (i, r) in gt.iter().enumerate() {
                    let b = [
                        r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                        r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                        r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                    ];
                    if b[2] <= 0.1 {
                        continue;
                    }
                    let x = cx + true_fx * (b[0] / b[2]);
                    let y = cy + true_fx * (b[1] / b[2]);
                    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                        continue;
                    }
                    observations.push(obs_schema::ObservationV1 {
                        image_idx: i as u32,
                        point_idx,
                        x_px: x,
                        y_px: y,
                        weight: 1.0,
                        enabled: true,
                        source: "auto".to_string(),
                        user_id: None,
                    });
                }
                point_idx += 1;
            }
        }
        let true_rots: Vec<nalgebra::Matrix3<f64>> =
            gt.iter().map(rotation_array_to_matrix).collect();
        for fx in [
            250.0, 300.0, 350.0, 370.0, 400.0, 450.0, 500.0, 600.0, 800.0, 1000.0,
        ] {
            let p = crate::lens::LensParams {
                fx,
                fy: fx,
                cx,
                cy,
                k1: 0.0,
                k2: 0.0,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                ..crate::lens::LensParams::from_image_size_default(1, 1)
            };
            let obs = obs_schema::ObservationsV2 {
                version: 2,
                observations: observations.clone(),
                image_sizes: vec![(w as u32, h as u32); 3],
                initial_cameras: vec![
                    CameraPose {
                        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                        focal_length_px: fx,
                        lens: Some(p),
                        ca: None,
                        translation: None,
                    };
                    3
                ],
                lens_groups: vec![crate::lens::LensGroup {
                    id: "lg0".to_string(),
                    kind: crate::lens::LensModelKind::PinholeRadtan,
                    params: p,
                    locks: Default::default(),
                    priors: Default::default(),
                    rolling_shutter: None,
                    vignetting: None,
                    chromatic_aberration: None,
                }],
                image_lens_group_ids: vec!["lg0".to_string(); 3],
                optimize: Default::default(),
                viewpoint_images: vec![],
                rig: None,
            };
            let gidx = [("lg0".to_string(), 0usize)].into_iter().collect();
            let groups = obs.lens_groups.clone();
            let obj = objective_tracks_v2(&obs, &true_rots, &groups, &gidx).unwrap();
            println!("fx={fx:>7.1}  objective={obj:.2}");
        }
    }

    #[test]
    fn solve_tracks_v2_self_calib_focal_optimizes_group_focal_alone() {
        // 3 yaw-only images sharing many tracks; observations generated at
        // the true focal 400px, initial focal deliberately wrong (280px).
        let true_fx = 400.0f64;
        let init_fx = 370.0f64; // EXIF-plausible: ~7% off the truth.
        let (w, h) = (400.0f64, 300.0f64);
        let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
        let yaw_deg = [0.0, 14.0, 28.0];
        let rot_y = |deg: f64| {
            let t = deg.to_radians();
            [
                [t.cos(), 0.0, t.sin()],
                [0.0, 1.0, 0.0],
                [-t.sin(), 0.0, t.cos()],
            ]
        };
        let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
        let mut observations = Vec::new();
        let mut point_idx = 0u32;
        for py in 1..12 {
            for px in 1..16 {
                let bx = ((px as f64 / 15.0) * (w - 1.0) - cx) / true_fx;
                let by = ((py as f64 / 11.0) * (h - 1.0) - cy) / true_fx;
                let n = (bx * bx + by * by + 1.0).sqrt();
                let d = [bx / n, by / n, 1.0 / n];
                let mut any = false;
                for (i, r) in gt.iter().enumerate() {
                    let b = [
                        r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                        r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                        r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                    ];
                    if b[2] <= 0.1 {
                        continue;
                    }
                    let x = cx + true_fx * (b[0] / b[2]);
                    let y = cy + true_fx * (b[1] / b[2]);
                    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                        continue;
                    }
                    observations.push(obs_schema::ObservationV1 {
                        image_idx: i as u32,
                        point_idx,
                        x_px: x,
                        y_px: y,
                        weight: 1.0,
                        enabled: true,
                        source: "auto".to_string(),
                        user_id: None,
                    });
                    any = true;
                }
                if any {
                    point_idx += 1;
                }
            }
        }
        assert!(point_idx >= 30, "tracks too sparse: {point_idx}");
        let p = crate::lens::LensParams {
            fx: init_fx,
            fy: init_fx,
            cx,
            cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        let mk_obs = |self_calib: &str| obs_schema::ObservationsV2 {
            version: 2,
            observations: observations.clone(),
            image_sizes: vec![(w as u32, h as u32); 3],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: init_fx,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                };
                3
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(); 3],
            optimize: obs_schema::OptimizeV1 {
                self_calib: self_calib.to_string(),
                optimize_poses: true,
                // Project defaults map optimize_lens=false through; the
                // self_calib request alone must drive the optimization.
                optimize_lens: false,
                ..Default::default()
            },
            viewpoint_images: vec![],
            rig: None,
        };

        // self_calib="off" + optimize_lens=false: lens stays exactly initial.
        let res_off = solve_observations_tracks_v2(&mk_obs("off"), BaOptions::default()).unwrap();
        assert_eq!(res_off.lens_groups[0].params, p);

        // self_calib="focal" alone (optimize_lens=false): the group focal
        // must move toward the truth and cut reprojection error.
        let res = solve_observations_tracks_v2(&mk_obs("focal"), BaOptions::default()).unwrap();
        let fx = res.lens_groups[0].params.fx;
        assert!(
            (fx - true_fx).abs() < (init_fx - true_fx).abs(),
            "self-calibrated focal {fx:.1} did not refine from {init_fx:.1} toward {true_fx:.1}"
        );
        assert!(
            (fx - true_fx).abs() < 20.0,
            "self-calibrated focal {fx:.1} not within 20px of truth {true_fx:.1}"
        );
        assert!(
            res.mean_reprojection_error < res_off.mean_reprojection_error,
            "self-calibrated error {:.3} must beat inert {:.3}",
            res.mean_reprojection_error,
            res_off.mean_reprojection_error
        );
    }

    #[test]
    fn rolling_shutter_model_improves_reprojection_error() {
        let rs = crate::lens::RollingShutterParamsV1 {
            enabled: true,
            scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
            yaw_rad: 0.12,
            pitch_rad: 0.0,
            roll_rad: 0.0,
        };

        let obs_with = synthetic_obs_v2_with_rs(rs, Some(rs), false);
        let res_with = solve_observations_tracks_v2(&obs_with, BaOptions::default()).unwrap();
        assert!(res_with.mean_reprojection_error < 0.5, "{res_with:?}");

        let obs_without = synthetic_obs_v2_with_rs(rs, None, false);
        let res_without = solve_observations_tracks_v2(&obs_without, BaOptions::default()).unwrap();

        assert!(
            res_without.mean_reprojection_error > 0.3,
            "expected non-trivial error when RS is unmodeled: {res_without:?}"
        );
        assert!(
            res_without.mean_reprojection_error > res_with.mean_reprojection_error + 0.2,
            "expected RS model to reduce error: with={:?} without={:?}",
            res_with,
            res_without
        );
    }

    #[test]
    fn rolling_shutter_optimizer_estimates_yaw() {
        let rs_true = crate::lens::RollingShutterParamsV1 {
            enabled: true,
            scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
            yaw_rad: 0.10,
            pitch_rad: 0.0,
            roll_rad: 0.0,
        };
        let rs_init = crate::lens::RollingShutterParamsV1 {
            enabled: true,
            scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
            yaw_rad: 0.0,
            pitch_rad: 0.0,
            roll_rad: 0.0,
        };

        let obs_base = synthetic_obs_v2_with_rs(rs_true, Some(rs_init), false);
        let res_base = solve_observations_tracks_v2(&obs_base, BaOptions::default()).unwrap();

        let obs_opt = synthetic_obs_v2_with_rs(rs_true, Some(rs_init), true);
        let res_opt = solve_observations_tracks_v2(&obs_opt, BaOptions::default()).unwrap();

        assert!(res_opt.mean_reprojection_error < res_base.mean_reprojection_error);
        let rs_est = res_opt.lens_groups[0].rolling_shutter.unwrap();
        assert!((rs_est.yaw_rad - 0.10).abs() < 0.06, "est={:?}", rs_est);
    }

    #[test]
    fn max_spanning_tree_attaches_disconnected_components_with_identity() {
        let r01 = rot_y(0.1);
        let r23 = rot_y(0.2);
        let edges = vec![
            PairAccum {
                a: 0,
                b: 1,
                weight: 5,
                rot_a_to_b: r01,
            },
            PairAccum {
                a: 2,
                b: 3,
                weight: 5,
                rot_a_to_b: r23,
            },
        ];

        let tree = max_spanning_tree(4, 0, &edges);
        assert_eq!(tree.len(), 3);
        assert!(tree.contains(&(0, 1, r01)));
        assert!(tree.contains(&(2, 3, r23)));
        let identity_edges: Vec<_> = tree
            .iter()
            .filter(|(_, _, r)| *r == Matrix3::identity())
            .collect();
        assert_eq!(identity_edges.len(), 1);
        assert_eq!(*identity_edges[0], (0, 2, Matrix3::identity()));
    }

    #[test]
    fn max_spanning_tree_connected_graph_has_no_identity_attachments() {
        let r01 = rot_y(0.1);
        let r12 = rot_y(0.3);
        let edges = vec![
            PairAccum {
                a: 0,
                b: 1,
                weight: 5,
                rot_a_to_b: r01,
            },
            PairAccum {
                a: 1,
                b: 2,
                weight: 5,
                rot_a_to_b: r12,
            },
        ];

        let tree = max_spanning_tree(3, 0, &edges);
        assert_eq!(tree.len(), 2);
        assert!(tree.contains(&(0, 1, r01)));
        assert!(tree.contains(&(1, 2, r12)));
        assert!(tree.iter().all(|(_, _, r)| *r != Matrix3::identity()));
    }

    #[test]
    fn solve_tracks_v1_sparse_pair_edge_uses_identity_rotation() {
        let obs = obs_schema::ObservationsV1 {
            version: 1,
            observations: vec![
                obs_schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 50.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                obs_schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 55.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(100, 100), (100, 100)],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: 200.0,
                    lens: None,
                    ca: None,
                    translation: None,
                },
            ],
        };

        let res = solve_observations_tracks_v1(&obs, BaOptions::default()).unwrap();
        assert_eq!(res.cameras.len(), 2);
        assert_eq!(
            res.cameras[0].rotation,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
        assert_eq!(
            res.cameras[1].rotation,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        );
        assert!(res.mean_reprojection_error.is_finite());
    }

    #[test]
    fn solve_tracks_v2_error_stats_plane_fallback_keeps_stats_deterministic() {
        let p = crate::lens::LensParams::from_image_size_default(100, 100);
        let back = rot_y(std::f64::consts::PI);
        let obs = obs_schema::ObservationsV2 {
            version: 2,
            observations: vec![
                obs_schema::ObservationV1 {
                    image_idx: 0,
                    point_idx: 0,
                    x_px: 50.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
                obs_schema::ObservationV1 {
                    image_idx: 1,
                    point_idx: 0,
                    x_px: 50.0,
                    y_px: 50.0,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                },
            ],
            image_sizes: vec![(100, 100), (100, 100)],
            initial_cameras: vec![
                CameraPose {
                    rotation: mat3_to_arr(back),
                    focal_length_px: p.fx,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: p.fx,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: obs_schema::OptimizeV1 {
                optimize_poses: false,
                optimize_lens: false,
                ..obs_schema::OptimizeV1::default()
            },
            viewpoint_images: vec![],
            rig: None,
        };

        let res_a = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        let res_b = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        assert_eq!(res_a.cameras.len(), 2);
        assert!(res_a.mean_reprojection_error.is_finite());
        assert_eq!(res_a.mean_reprojection_error, res_b.mean_reprojection_error);
    }

    /// Deterministic yaw-scene fixture shared by the hot-loop probes below.
    /// Returns an `mk_obs` closure so each probe can pick its own optimize
    /// settings without re-deriving the geometry.
    // Test-only fixture; the boxed closure signature is the natural shape here.
    #[allow(clippy::type_complexity)]
    fn probe_yaw_fixture() -> Box<dyn Fn(&str, bool) -> obs_schema::ObservationsV2> {
        let true_fx = 750.0f64;
        let init_fx = 650.0f64;
        let (w, h) = (640.0f64, 480.0f64);
        let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
        let yaw_deg = [0.0, 11.0, 22.0, 33.0, 44.0];
        let rot_y = |deg: f64| {
            let t = deg.to_radians();
            [
                [t.cos(), 0.0, t.sin()],
                [0.0, 1.0, 0.0],
                [-t.sin(), 0.0, t.cos()],
            ]
        };
        let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
        let mut observations = Vec::new();
        let mut point_idx = 0u32;
        for py in 1..14 {
            for px in 1..20 {
                let bx = ((px as f64 / 19.0) * (w - 1.0) - cx) / true_fx;
                let by = ((py as f64 / 13.0) * (h - 1.0) - cy) / true_fx;
                let n = (bx * bx + by * by + 1.0).sqrt();
                let d = [bx / n, by / n, 1.0 / n];
                let mut any = false;
                for (i, r) in gt.iter().enumerate() {
                    let b = [
                        r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                        r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                        r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                    ];
                    if b[2] <= 0.1 {
                        continue;
                    }
                    let x = cx + true_fx * (b[0] / b[2]);
                    let y = cy + true_fx * (b[1] / b[2]);
                    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                        continue;
                    }
                    observations.push(obs_schema::ObservationV1 {
                        image_idx: i as u32,
                        point_idx,
                        x_px: x,
                        y_px: y,
                        weight: 1.0,
                        enabled: true,
                        source: "auto".to_string(),
                        user_id: None,
                    });
                    any = true;
                }
                if any {
                    point_idx += 1;
                }
            }
        }
        let p = crate::lens::LensParams {
            fx: init_fx,
            fy: init_fx,
            cx,
            cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        let observations_for_closure = observations.clone();
        let mk_obs = move |self_calib: &str, rs: bool| obs_schema::ObservationsV2 {
            version: 2,
            observations: observations_for_closure.clone(),
            image_sizes: vec![(w as u32, h as u32); 5],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: init_fx,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                };
                5
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: if rs {
                    Some(crate::lens::RollingShutterParamsV1 {
                        enabled: true,
                        scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
                        yaw_rad: 0.0,
                        pitch_rad: 0.0,
                        roll_rad: 0.0,
                    })
                } else {
                    None
                },
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(); 5],
            optimize: obs_schema::OptimizeV1 {
                self_calib: self_calib.to_string(),
                optimize_poses: true,
                optimize_lens: false,
                optimize_rolling_shutter: rs,
                optimize_distortion: rs,
                ..Default::default()
            },
            viewpoint_images: vec![],
            rig: None,
        };
        Box::new(mk_obs)
    }

    /// Timing/identity probe for the V2 lens-group optimizer hot loop.
    ///
    /// Prints DEBUG-mode wall time of `optimize_lens_groups_v2` for both
    /// scoring modes plus a bit-exact fingerprint of the accepted outcome
    /// (group lens params + rolling shutter as f64 bit patterns). The elapsed
    /// lines are informational; the fingerprint must stay byte-identical
    /// across allocation-only refactors of the optimizer on the same build.
    #[test]
    fn optimize_lens_groups_v2_hot_loop_probe() {
        use std::time::Instant;

        let mk_obs = probe_yaw_fixture();
        let gidx: std::collections::BTreeMap<String, usize> =
            [("lg0".to_string(), 0usize)].into_iter().collect();

        let run = |obs: &obs_schema::ObservationsV2,
                   refit: bool,
                   phase: &str,
                   rep: usize|
         -> std::time::Duration {
            let rots: Vec<Matrix3<f64>> = obs
                .initial_cameras
                .iter()
                .map(|c| rotation_array_to_matrix(&c.rotation))
                .collect();
            let mut groups = obs.lens_groups.clone();
            let t0 = Instant::now();
            let changed = optimize_lens_groups_v2(
                obs,
                &rots,
                &[],
                &mut groups,
                &gidx,
                BaOptions::default(),
                refit,
            )
            .unwrap();
            let dt = t0.elapsed();
            let mut fp = format!("changed={changed}");
            for g in &groups {
                for v in [
                    g.params.fx,
                    g.params.fy,
                    g.params.cx,
                    g.params.cy,
                    g.params.k1,
                    g.params.k2,
                    g.params.k3,
                    g.params.p1,
                    g.params.p2,
                ] {
                    fp.push_str(&format!(" {:016x}", v.to_bits()));
                }
                if let Some(rs) = &g.rolling_shutter {
                    for v in [rs.yaw_rad, rs.pitch_rad, rs.roll_rad] {
                        fp.push_str(&format!(" {:016x}", v.to_bits()));
                    }
                }
            }
            println!("phase={phase} rep={rep} elapsed_ms={} {fp}", dt.as_millis());
            dt
        };

        // Phase A: pure-focal scenes score every candidate with a closed-form
        // V1 rotation refit — the dominant per-candidate cost path.
        let obs_focal = mk_obs("focal", false);
        for rep in 0..3 {
            run(&obs_focal, true, "refit_scoring", rep);
        }
        // Phase B: legacy scoring (fixed rotations) with the distortion,
        // principal-point and rolling-shutter grids — the widest candidate
        // count against the objective alone.
        let obs_full = mk_obs("full", true);
        for rep in 0..2 {
            run(&obs_full, false, "legacy_scoring", rep);
        }
    }

    /// Bit-exact pin of `objective_tracks_v2` on an axis-aligned fixture.
    ///
    /// Rotations use only exactly representable entries (0/±1) and the pinhole
    /// path uses only +,-,*,/ and sqrt (correctly rounded IEEE-754), so the
    /// pinned objective bits are platform-independent. Guards the objective's
    /// arithmetic (pair enumeration order, summation order, loss shape,
    /// per-group regularization) against accidental changes; allocation-only
    /// refactors must leave this value untouched.
    #[test]
    fn objective_tracks_v2_value_is_bit_stable() {
        let (w, h) = (400u32, 300u32);
        let f = 400.0f64;
        let cx = ((w - 1) as f64) * 0.5;
        let cy = ((h - 1) as f64) * 0.5;
        // Exact axis-aligned rotations: identity and a 90-degree yaw. The
        // second camera's observations are generated at a SHORT focal (50)
        // so the 90°-yaw content lands IN-FRAME (x ≈ 400 on this frame):
        // under the radtan valid-domain guard the previous
        // generated-at-400 construction (x ≈ 1800, off-frame extrapolation)
        // scores the ADR-0010 invalid sentinel on every pair, which reduced
        // this pin to a constant. With in-frame geometry every pair again
        // exercises real residual arithmetic (both huber branches), while
        // the rotations stay exactly representable and the lens path uses
        // only +,-,*,/ and sqrt — the pinned bits stay platform-independent.
        let rots = vec![
            Matrix3::identity(),
            Matrix3::new(0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0),
        ];
        let f_gen_img1 = 50.0f64;
        let mut observations = Vec::new();
        let mut point_idx = 0u32;
        for py in [75u32, 150, 225] {
            for px in [100u32, 200, 300] {
                let bx = (px as f64 - cx) / f;
                let by = (cy - py as f64) / f;
                let n = (bx * bx + by * by + 1.0).sqrt();
                let d = [bx / n, by / n, 1.0 / n];
                for (i, r) in rots.iter().enumerate() {
                    let b = [
                        r[(0, 0)] * d[0] + r[(1, 0)] * d[1] + r[(2, 0)] * d[2],
                        r[(0, 1)] * d[0] + r[(1, 1)] * d[1] + r[(2, 1)] * d[2],
                        r[(0, 2)] * d[0] + r[(1, 2)] * d[1] + r[(2, 2)] * d[2],
                    ];
                    if b[2] <= 0.1 {
                        continue;
                    }
                    let f_gen = if i == 0 { f } else { f_gen_img1 };
                    let x = cx + f_gen * (b[0] / b[2]);
                    let y = cy - f_gen * (b[1] / b[2]);
                    observations.push(obs_schema::ObservationV1 {
                        image_idx: i as u32,
                        point_idx,
                        x_px: x,
                        y_px: y,
                        weight: 1.0,
                        enabled: true,
                        source: "auto".to_string(),
                        user_id: None,
                    });
                }
                point_idx += 1;
            }
        }
        // Objective is evaluated at deliberately mismatched (dyadic) per-group
        // focals: image 0 generated at 400 / scored at 412.5, image 1
        // generated at 50 / scored at 49. Cross-camera pairs therefore carry
        // real per-pair errors (within one camera, inverse→forward at the
        // same focal is an exact fixed point and the residual would be 0).
        let p0 = crate::lens::LensParams {
            fx: 412.5,
            fy: 412.5,
            cx,
            cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        let p1 = crate::lens::LensParams {
            fx: 49.0,
            fy: 49.0,
            cx,
            cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        let mk_group = |id: &str, p: crate::lens::LensParams| crate::lens::LensGroup {
            id: id.to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        };
        let obs = obs_schema::ObservationsV2 {
            version: 2,
            observations,
            image_sizes: vec![(w, h); 2],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: f,
                    lens: Some(p0),
                    ca: None,
                    translation: None,
                },
                CameraPose {
                    rotation: [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],
                    focal_length_px: f_gen_img1,
                    lens: Some(p1),
                    ca: None,
                    translation: None,
                },
            ],
            lens_groups: vec![mk_group("lg0", p0), mk_group("lg1", p1)],
            image_lens_group_ids: vec!["lg0".to_string(), "lg1".to_string()],
            optimize: Default::default(),
            viewpoint_images: vec![],
            rig: None,
        };
        let gidx: std::collections::BTreeMap<String, usize> =
            [("lg0".to_string(), 0usize), ("lg1".to_string(), 1usize)]
                .into_iter()
                .collect();
        let obj = objective_tracks_v2(&obs, &rots, &obs.lens_groups.clone(), &gidx).unwrap();
        let bits = format!("{:016x}", obj.to_bits());
        println!("objective_bits={bits} value={obj:.17}");
        assert_eq!(bits, PINNED_OBJECTIVE_BITS);
    }

    /// Regression (pre-verified review finding 1): a track whose weighted
    /// bearing sum cancels EXACTLY to zero (two equal-weight mirrored world
    /// bearings) reached `pos.normalize()` on the zero vector, and the NaN
    /// flowed through the Kabsch refit into the output poses. The degenerate
    /// track is now skipped before insertion, so the solve surfaces finite
    /// poses (or the post-solve finite gate errors) instead of NaN. This test
    /// fails against the old code: the returned rotation for image 1 carried
    /// NaN entries.
    #[test]
    fn solve_tracks_v2_cancelling_bearing_sum_skips_track_without_nan() {
        let (w, h) = (640u32, 480u32);
        // k1 != 0 keeps the scene off the pure-focal closed-form path so the
        // world-position alternation (rotations_from_tracks_v2) runs.
        let p = crate::lens::LensParams {
            fx: 400.0,
            fy: 400.0,
            cx: (w as f64 - 1.0) * 0.5,
            cy: (h as f64 - 1.0) * 0.5,
            k1: 0.3,
            ..crate::lens::LensParams::from_image_size_default(w, h)
        };
        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        let cam = |rotation: [[f64; 3]; 3]| CameraPose {
            rotation,
            focal_length_px: p.fx,
            lens: Some(p),
            ca: None,
            translation: None,
        };
        let mk = |image_idx: u32, point_idx: u32, x_px: f64, y_px: f64| obs_schema::ObservationV1 {
            image_idx,
            point_idx,
            x_px,
            y_px,
            weight: 1.0,
            enabled: true,
            source: "auto".to_string(),
            user_id: None,
        };
        let obs = obs_schema::ObservationsV2 {
            version: 2,
            // Track 0: center pixels in both cameras. Image 1 starts yawed
            // 180 deg, so the two world bearings are exact mirrors and their
            // equal-weight sum cancels to the zero vector. Track 1 uses
            // opposite-side pixels whose rotated bearings do NOT cancel, so a
            // usable track remains for the per-image Kabsch fallback.
            observations: vec![
                mk(0, 0, cx, cy),
                mk(1, 0, cx, cy),
                mk(0, 1, cx + 100.0, cy),
                mk(1, 1, cx - 100.0, cy),
            ],
            image_sizes: vec![(w, h), (w, h)],
            initial_cameras: vec![
                cam([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
                cam([[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]),
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: crate::lens::LensLocks::default(),
                priors: crate::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: obs_schema::OptimizeV1 {
                optimize_poses: true,
                ..obs_schema::OptimizeV1::default()
            },
            viewpoint_images: vec![],
            rig: None,
        };

        let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        for (idx, cam) in res.cameras.iter().enumerate() {
            for v in cam.rotation.iter().flatten() {
                assert!(v.is_finite(), "image {idx} rotation entry is not finite");
            }
            if let Some(t) = cam.translation.as_ref() {
                assert!(
                    t.iter().all(|v| v.is_finite()),
                    "image {idx} translation entry is not finite"
                );
            }
        }
        assert!(res.mean_reprojection_error.is_finite());
    }

    /// Regression (pre-verified review finding 2): a single control point
    /// outside the fisheye image circle (no invertible preimage) aborted the
    /// whole rotation-only solve via `?` on the bearing, so the pipeline's
    /// per-focal sweep failed at EVERY focal and surfaced "no solution".
    /// Unprojectable pairs are now skipped (the V2 objective's invalid
    /// -sentinel convention), so the solve succeeds and reproduces the
    /// all-good solve exactly. Fails against the old code: the solve returned
    /// Err("invalid lens-bearing").
    #[test]
    fn solve_tracks_v1_one_unprojectable_pair_does_not_abort_the_solve() {
        let (w, h) = (400u32, 400u32);
        let p = crate::lens::LensParams::from_fisheye_circle(
            w,
            h,
            crate::lens::FisheyeCircleParams::default(),
        );
        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        let r1 = rot_y(30f64.to_radians());
        let cam = |rotation: Matrix3<f64>| CameraPose {
            rotation: mat3_to_arr(rotation),
            focal_length_px: p.fx,
            lens: Some(p),
            ca: None,
            translation: None,
        };
        let mk = |image_idx: u32, point_idx: u32, x_px: f64, y_px: f64| obs_schema::ObservationV1 {
            image_idx,
            point_idx,
            x_px,
            y_px,
            weight: 1.0,
            enabled: true,
            source: "auto".to_string(),
            user_id: None,
        };
        let pixel_in_circle = |b_cam: Vector3<f64>| -> Option<(f64, f64)> {
            let (u, v) = bearing_to_pixel_yup(&p, b_cam)?;
            let dx = u - cx;
            let dy = v - cy;
            if (dx * dx + dy * dy).sqrt() < 0.9 * (w.min(h) as f64) * 0.5 {
                Some((u, v))
            } else {
                None
            }
        };
        let mk_obs = |bad_track: bool| {
            let mut observations = Vec::new();
            let mut tid = 0u32;
            for k in 0..5usize {
                let az = (-16.0 + 8.0 * k as f64).to_radians();
                let dir = Vector3::new(az.sin(), 0.0, az.cos());
                let p0 = pixel_in_circle(dir).expect("track visible in camera 0");
                let p1 = pixel_in_circle(r1.transpose() * dir).expect("track visible in camera 1");
                observations.push(mk(0, tid, p0.0, p0.1));
                observations.push(mk(1, tid, p1.0, p1.1));
                tid += 1;
            }
            if bad_track {
                // Corner pixels: well outside the 200px image circle of the
                // default 180-degree circular fisheye, so both bearings fail.
                observations.push(mk(0, tid, 395.0, 395.0));
                observations.push(mk(1, tid, 395.0, 395.0));
            }
            obs_schema::ObservationsV1 {
                version: 1,
                observations,
                image_sizes: vec![(w, h), (w, h)],
                initial_cameras: vec![cam(Matrix3::identity()), cam(r1)],
            }
        };

        let good = solve_observations_tracks_v1(&mk_obs(false), BaOptions::default()).unwrap();
        let with_bad = solve_observations_tracks_v1(&mk_obs(true), BaOptions::default())
            .expect("one unprojectable pair must not abort the solve");
        for (a, b) in good.cameras.iter().zip(with_bad.cameras.iter()) {
            for (ra, rb) in a.rotation.iter().flatten().zip(b.rotation.iter().flatten()) {
                assert!(
                    (ra - rb).abs() < 1e-9,
                    "skipped pair must not change the solve: {ra} vs {rb}"
                );
            }
        }
        assert!(with_bad.mean_reprojection_error.is_finite());
    }

    /// Anti-vacuous counterpart of the test above: when EVERY pair is
    /// unprojectable there is no usable geometry, and the solve must still
    /// surface the degenerate-geometry error instead of returning a fake
    /// identity solution (which would let the focal sweep pick a garbage
    /// "best").
    #[test]
    fn solve_tracks_v1_all_unprojectable_pairs_still_error() {
        let (w, h) = (400u32, 400u32);
        let p = crate::lens::LensParams::from_fisheye_circle(
            w,
            h,
            crate::lens::FisheyeCircleParams::default(),
        );
        let cam = |rotation: Matrix3<f64>| CameraPose {
            rotation: mat3_to_arr(rotation),
            focal_length_px: p.fx,
            lens: Some(p),
            ca: None,
            translation: None,
        };
        let mk = |image_idx: u32, point_idx: u32, x_px: f64, y_px: f64| obs_schema::ObservationV1 {
            image_idx,
            point_idx,
            x_px,
            y_px,
            weight: 1.0,
            enabled: true,
            source: "auto".to_string(),
            user_id: None,
        };
        let obs = obs_schema::ObservationsV1 {
            version: 1,
            observations: vec![mk(0, 0, 395.0, 395.0), mk(1, 0, 395.0, 395.0)],
            image_sizes: vec![(w, h), (w, h)],
            initial_cameras: vec![cam(Matrix3::identity()), cam(rot_y(30f64.to_radians()))],
        };

        let err = solve_observations_tracks_v1(&obs, BaOptions::default())
            .expect_err("all-degenerate pairs must error");
        assert!(
            format!("{err}").contains("degenerate"),
            "unexpected error: {err}"
        );
    }
}
