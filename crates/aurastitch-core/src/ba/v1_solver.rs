//! Rotation-only (V1) solvers.

use nalgebra::Matrix3;

use crate::observations::schema as obs_schema;
use crate::types::{BundleResultV1, CameraPose, ObservationsV1};

use super::geometry::camera_bearing_for_schema_v1;
use super::pair_obs::{build_pair_obs_from_tracks_v1, PairObs};
use super::reprojection::{
    reprojection_error_px, reprojection_error_px_for_schema_v1, INVALID_REPROJECTION_ERROR_PX,
};
use super::rotation_init::{
    build_pair_rotations, kabsch_rotation_weighted, max_spanning_tree, rotation_between_frames,
    PairAccum,
};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BaOptions {
    /// Root image index whose rotation is fixed to identity.
    pub root: usize,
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

        // Only points with a bearing measured the rotation: counting the raw
        // observations let a pair without any outrank a measured one. Points
        // in one spot measure no more than a single one does.
        let (rot_a_to_b, weight) = match kabsch_rotation_weighted(&from, &to, &w) {
            Ok(rotation) => (rotation, from.len().min(u32::MAX as usize) as u32),
            Err(_) => {
                sparse_identity_pairs.push((a, b));
                (Matrix3::identity(), from.len().min(1) as u32)
            }
        };
        edges.push(PairAccum {
            a,
            b,
            weight,
            rot_a_to_b,
        });
    }

    if !sparse_identity_pairs.is_empty() {
        tracing::warn!(
            "{} of {} image-pair rotations approximated with identity because they share fewer than 2 separate points: {:?}",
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
