//! Closed-form rotations: Kabsch fits per image pair and the spanning tree that
//! chains them from the root image.

use nalgebra::{Matrix3, Vector3};

use crate::types::{Observation, ObservationsV1};

use super::geometry::camera_bearing;

#[derive(Debug, Clone)]
pub(super) struct PairAccum {
    pub(super) a: usize,
    pub(super) b: usize,
    pub(super) weight: u32,
    pub(super) rot_a_to_b: Matrix3<f64>,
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

    rotation_from_cross_covariance(h)
}

/// The rotation closest to `Σ to · fromᵀ`. Two distinct directions fix it; with
/// only one, any roll about it fits equally well and the decomposition would
/// return an arbitrary one.
fn rotation_from_cross_covariance(h: Matrix3<f64>) -> Result<Matrix3<f64>, crate::Error> {
    /// Second over first singular value. Bearings spread by an angle `s` give
    /// about `s²`, so this is a milliradian: a pixel or so.
    const MIN_SPREAD_RATIO: f64 = 1e-6;

    if !h.iter().all(|v| v.is_finite()) {
        return Err(crate::Error::InvalidControlPoints {
            message: "non-finite correspondences cannot determine a rotation".to_string(),
        });
    }
    let svd = h.svd(true, true);
    let (Some(u), Some(vt)) = (svd.u, svd.v_t) else {
        return Err(crate::Error::InvalidControlPoints {
            message: "SVD failed".to_string(),
        });
    };
    let spread = svd.singular_values;
    if spread[0] <= 0.0 || spread[1] <= MIN_SPREAD_RATIO * spread[0] {
        return Err(crate::Error::InvalidControlPoints {
            message: "correspondences share one direction and leave the roll open".to_string(),
        });
    }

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

pub(super) fn kabsch_rotation_weighted(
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

    rotation_from_cross_covariance(h)
}

fn fallback_rotation_from_pixel_translation(
    obs: &ObservationsV1,
    image_a: usize,
    _image_b: usize,
    points_a: &[[f64; 2]],
    points_b: &[[f64; 2]],
) -> Result<Matrix3<f64>, crate::Error> {
    // When we cannot estimate a full rotation from bearings (not enough points,
    // or all of them in one spot),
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

pub(super) fn build_pair_rotations(obs: &ObservationsV1) -> Result<Vec<PairAccum>, crate::Error> {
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

pub(super) fn max_spanning_tree(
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

/// The world rotation that carries one solution onto another, by least
/// squares over the `(from, to)` rotations of the images they share. `None`
/// without images.
pub(super) fn rotation_between_frames(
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
