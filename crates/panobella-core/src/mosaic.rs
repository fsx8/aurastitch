//! Planar/mosaic stitching mode.
//!
//! This module defines project-serializable settings and (in later milestones)
//! the planar alignment and render paths.

use serde::{Deserialize, Serialize};

use crate::alignment::matching::{
    affine_keeps_orientation, homography_keeps_in_front, homography_sample_is_unusable,
};
use crate::types::PlanarTransformModel;

/// Settings for planar/mosaic stitching.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PlanarMosaicSettingsV1 {
    /// Transform model used to align images on the canvas.
    #[serde(default)]
    pub transform_model: PlanarTransformModel,

    /// Optional reference image id to treat as the canvas coordinate system.
    ///
    /// If `None`, image id 0 is used.
    #[serde(default)]
    pub reference_image_id: Option<u32>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PlanarBounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Default for PlanarBounds {
    fn default() -> Self {
        Self {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
        }
    }
}

impl PlanarBounds {
    pub fn width_ceil(&self) -> u32 {
        // Bounds are tracked in pixel coordinates (pixel centers). If the leftmost covered pixel is
        // at x=min_x and the rightmost covered pixel is at x=max_x, the raster width in pixels is
        // (max_x - min_x) + 1.
        (((self.max_x - self.min_x) + 1.0).ceil().max(0.0)) as u32
    }
    pub fn height_ceil(&self) -> u32 {
        (((self.max_y - self.min_y) + 1.0).ceil().max(0.0)) as u32
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanarMosaicSolutionV1 {
    pub version: u32, // = 1
    pub reference_image_id: u32,
    /// Canvas-from-image homographies, one per image id.
    pub canvas_from_image: Vec<[f64; 9]>,
    pub bounds: PlanarBounds,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PlanarRansacConfigV1 {
    pub max_iterations: u32,
    pub inlier_threshold_px: f64,
    pub confidence: f64,
    pub min_inliers: u32,
}

impl Default for PlanarRansacConfigV1 {
    fn default() -> Self {
        Self {
            max_iterations: 2000,
            inlier_threshold_px: 2.0,
            confidence: 0.99,
            min_inliers: 12,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairCorrespondencesV1 {
    pub i: u32,
    pub j: u32,
    /// Point pairs (pi in image i, pj in image j) in pixel units.
    pub points: Vec<([f64; 2], [f64; 2])>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairTransformV1 {
    pub i: u32,
    pub j: u32,
    /// Transform mapping homogeneous points in image i into image j coordinates.
    pub j_from_i: [f64; 9],
    pub inliers: u32,
    pub mean_inlier_error_px: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum PlanarMosaicError {
    #[error("not enough images: {0}")]
    NotEnoughImages(usize),
    #[error("invalid reference image id: {ref_id} (n_images={n_images})")]
    InvalidReference { ref_id: u32, n_images: usize },
    #[error("insufficient correspondences for any connected solution")]
    Disconnected,
    #[error("pair {i}-{j} has insufficient inliers ({inliers})")]
    PairInsufficientInliers { i: u32, j: u32, inliers: u32 },
    #[error("homography inversion failed")]
    NonInvertible,
}

pub type Result<T> = std::result::Result<T, PlanarMosaicError>;

fn mat3_from_arr(m: &[f64; 9]) -> nalgebra::Matrix3<f64> {
    nalgebra::Matrix3::new(m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8])
}

fn arr_from_mat3(m: &nalgebra::Matrix3<f64>) -> [f64; 9] {
    [
        m[(0, 0)],
        m[(0, 1)],
        m[(0, 2)],
        m[(1, 0)],
        m[(1, 1)],
        m[(1, 2)],
        m[(2, 0)],
        m[(2, 1)],
        m[(2, 2)],
    ]
}

fn apply_h(m: &[f64; 9], x: f64, y: f64) -> Option<(f64, f64)> {
    let u = m[0] * x + m[1] * y + m[2];
    let v = m[3] * x + m[4] * y + m[5];
    let w = m[6] * x + m[7] * y + m[8];
    if !w.is_finite() || w.abs() < 1e-12 {
        return None;
    }
    Some((u / w, v / w))
}

fn estimate_affine_ls(src: &[(f64, f64)], dst: &[(f64, f64)]) -> Option<[f64; 9]> {
    if src.len() != dst.len() || src.len() < 3 {
        return None;
    }
    let n = src.len();
    let mut a = nalgebra::DMatrix::<f64>::zeros(2 * n, 6);
    let mut b = nalgebra::DVector::<f64>::zeros(2 * n);
    for (i, (&(x, y), &(u, v))) in src.iter().zip(dst.iter()).enumerate() {
        let r0 = 2 * i;
        let r1 = r0 + 1;
        a[(r0, 0)] = x;
        a[(r0, 1)] = y;
        a[(r0, 2)] = 1.0;
        b[r0] = u;
        a[(r1, 3)] = x;
        a[(r1, 4)] = y;
        a[(r1, 5)] = 1.0;
        b[r1] = v;
    }
    // Solve least squares via normal equations (6x6), deterministic and avoids QR non-square panic.
    let ata = a.transpose() * &a;
    let atb = a.transpose() * b;
    let sol = ata.lu().solve(&atb)?;
    let (a0, a1, a2, a3, a4, a5) = (sol[0], sol[1], sol[2], sol[3], sol[4], sol[5]);
    Some([a0, a1, a2, a3, a4, a5, 0.0, 0.0, 1.0])
}

/// (mean-centered/scaled points, similarity transform applied to them)
type NormalizedPoints = (Vec<(f64, f64)>, nalgebra::Matrix3<f64>);

fn normalize_points(pts: &[(f64, f64)]) -> Option<NormalizedPoints> {
    if pts.is_empty() {
        return None;
    }
    let mut mx = 0.0f64;
    let mut my = 0.0f64;
    for &(x, y) in pts {
        mx += x;
        my += y;
    }
    mx /= pts.len() as f64;
    my /= pts.len() as f64;
    let mut mean_dist = 0.0f64;
    for &(x, y) in pts {
        mean_dist += ((x - mx).powi(2) + (y - my).powi(2)).sqrt();
    }
    mean_dist /= pts.len() as f64;
    if !mean_dist.is_finite() || mean_dist < 1e-9 {
        return None;
    }
    let s = (2.0f64).sqrt() / mean_dist;
    let t = nalgebra::Matrix3::new(s, 0.0, -s * mx, 0.0, s, -s * my, 0.0, 0.0, 1.0);
    let mut out = Vec::with_capacity(pts.len());
    for &(x, y) in pts {
        out.push((s * (x - mx), s * (y - my)));
    }
    Some((out, t))
}

fn estimate_homography_dlt(src: &[(f64, f64)], dst: &[(f64, f64)]) -> Option<[f64; 9]> {
    if src.len() != dst.len() || src.len() < 4 {
        return None;
    }
    let (src_n, t_src) = normalize_points(src)?;
    let (dst_n, t_dst) = normalize_points(dst)?;
    let n = src_n.len();
    // The DLT system has 2n rows for 9 unknowns. At the minimum sample size
    // (n=4) it is underdetermined (8x9) and nalgebra's SVD then returns a
    // THIN V^T (8x9) whose rows are the nonzero-singular-value right singular
    // vectors — the null-space vector we need is not among them. Pad the
    // system with zero rows up to 9 rows so V^T is 9x9 and row 8 (the
    // smallest-singular-value right vector) spans the null space; zero rows
    // add no constraints, so the solution is unchanged.
    let rows = (2 * n).max(9);
    let mut a = nalgebra::DMatrix::<f64>::zeros(rows, 9);
    for (i, (&(x, y), &(u, v))) in src_n.iter().zip(dst_n.iter()).enumerate() {
        let r0 = 2 * i;
        let r1 = r0 + 1;
        a[(r0, 0)] = -x;
        a[(r0, 1)] = -y;
        a[(r0, 2)] = -1.0;
        a[(r0, 6)] = u * x;
        a[(r0, 7)] = u * y;
        a[(r0, 8)] = u;

        a[(r1, 3)] = -x;
        a[(r1, 4)] = -y;
        a[(r1, 5)] = -1.0;
        a[(r1, 6)] = v * x;
        a[(r1, 7)] = v * y;
        a[(r1, 8)] = v;
    }
    let svd = nalgebra::linalg::SVD::new(a, true, true);
    let vt = svd.v_t?;
    if vt.nrows() != 9 || vt.ncols() != 9 {
        return None;
    }
    let h = vt.row(8);
    let h_n = nalgebra::Matrix3::<f64>::new(h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], h[8]);
    let t_dst_inv = t_dst.try_inverse()?;
    let mut h_d = t_dst_inv * h_n * t_src;
    // Normalize scale in a stable way.
    let s = h_d[(2, 2)];
    if s.is_finite() && s.abs() > 1e-6 {
        h_d /= s;
    } else {
        let mut max_abs = 0.0f64;
        for v in h_d.iter() {
            max_abs = max_abs.max(v.abs());
        }
        if max_abs.is_finite() && max_abs > 0.0 {
            h_d /= max_abs;
        }
    }
    Some(arr_from_mat3(&h_d))
}

fn ransac_estimate(
    model: PlanarTransformModel,
    points: &[([f64; 2], [f64; 2])],
    cfg: PlanarRansacConfigV1,
    seed: u64,
) -> Option<PairTransformV1> {
    let min_sample = match model {
        PlanarTransformModel::Affine => 3,
        PlanarTransformModel::Homography => 4,
    };
    if points.len() < min_sample {
        return None;
    }

    // Deterministic RNG (same core constants as alignment matcher).
    let mut state = seed;
    let mut next_u64 = || {
        state = state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    };
    let mut next_usize = |max: usize| -> usize {
        if max == 0 {
            return 0;
        }
        (next_u64() as usize) % max
    };

    let mut best_inliers: Vec<usize> = Vec::new();
    let mut best_h: Option<[f64; 9]> = None;
    let mut best_mean: f64 = f64::INFINITY;
    let thresh = cfg.inlier_threshold_px.max(0.0);
    let conf_target = (cfg.confidence.clamp(0.0, 1.0) * (points.len() as f64)).round() as usize;

    for _ in 0..cfg.max_iterations.max(1) {
        // Sample k unique indices.
        let mut idxs: Vec<usize> = Vec::with_capacity(min_sample);
        let mut tries = 0usize;
        while idxs.len() < min_sample && tries < 1000 {
            let idx = next_usize(points.len());
            if !idxs.contains(&idx) {
                idxs.push(idx);
            }
            tries += 1;
        }
        if idxs.len() != min_sample {
            continue;
        }

        let mut src = Vec::with_capacity(min_sample);
        let mut dst = Vec::with_capacity(min_sample);
        for &k in &idxs {
            let (a, b) = points[k];
            src.push((a[0], a[1]));
            dst.push((b[0], b[1]));
        }
        // The same rejections as feature matching: no camera sees a mirror
        // image or a fold across the horizon.
        let h = match model {
            PlanarTransformModel::Affine => {
                estimate_affine_ls(&src, &dst).filter(|h| affine_keeps_orientation(h))
            }
            PlanarTransformModel::Homography if homography_sample_is_unusable(&src, &dst) => None,
            PlanarTransformModel::Homography => estimate_homography_dlt(&src, &dst),
        };
        let Some(h) = h else {
            // Degenerate sample (e.g. colinear points) - keep searching.
            continue;
        };

        let det = mat3_from_arr(&h).determinant();
        let mut inliers = Vec::new();
        let mut sum = 0.0f64;
        let mut n = 0u32;
        for (idx, (a, b)) in points.iter().enumerate() {
            let Some((xp, yp)) = apply_h(&h, a[0], a[1]) else {
                continue;
            };
            let err = ((xp - b[0]).powi(2) + (yp - b[1]).powi(2)).sqrt();
            let in_front = match model {
                PlanarTransformModel::Affine => true,
                PlanarTransformModel::Homography => homography_keeps_in_front(det, &h, a[0], a[1]),
            };
            if err.is_finite() && err <= thresh && in_front {
                inliers.push(idx);
                sum += err;
                n += 1;
            }
        }
        let mean = if n > 0 {
            sum / (n as f64)
        } else {
            f64::INFINITY
        };
        if inliers.len() > best_inliers.len()
            || (inliers.len() == best_inliers.len() && mean < best_mean)
        {
            best_inliers = inliers;
            best_h = Some(h);
            best_mean = mean;
        }
        if best_inliers.len() >= conf_target {
            break;
        }
    }

    let best_h = best_h?;
    if (best_inliers.len() as u32) < cfg.min_inliers {
        return None;
    }

    // Refine using all inliers.
    let mut src = Vec::with_capacity(best_inliers.len());
    let mut dst = Vec::with_capacity(best_inliers.len());
    for &k in &best_inliers {
        let (a, b) = points[k];
        src.push((a[0], a[1]));
        dst.push((b[0], b[1]));
    }
    let refined = match model {
        PlanarTransformModel::Affine => estimate_affine_ls(&src, &dst).unwrap_or(best_h),
        PlanarTransformModel::Homography => estimate_homography_dlt(&src, &dst).unwrap_or(best_h),
    };

    Some(PairTransformV1 {
        i: 0,
        j: 0,
        j_from_i: refined,
        inliers: best_inliers.len() as u32,
        mean_inlier_error_px: best_mean,
    })
}

/// Estimate pairwise transforms for planar mode from raw correspondences.
pub fn estimate_planar_pair_transforms(
    model: PlanarTransformModel,
    pairs: &[PairCorrespondencesV1],
    cfg: PlanarRansacConfigV1,
) -> Vec<PairTransformV1> {
    let mut out = Vec::new();
    for p in pairs {
        // Seed includes endpoints for stable but distinct sampling.
        let seed = 0xC0FFEEu64 ^ ((p.i as u64) << 32) ^ (p.j as u64);
        if let Some(mut est) = ransac_estimate(model, &p.points, cfg, seed) {
            est.i = p.i;
            est.j = p.j;
            out.push(est);
        }
    }
    out
}

/// Solve for per-image canvas transforms from pair transforms.
///
/// Returns `canvas_from_image[i]` for each image id.
pub fn solve_planar_mosaic_v1(
    image_sizes: &[(u32, u32)],
    reference_image_id: u32,
    pairs: &[PairTransformV1],
) -> Result<PlanarMosaicSolutionV1> {
    let n_images = image_sizes.len();
    if n_images < 2 {
        return Err(PlanarMosaicError::NotEnoughImages(n_images));
    }
    if (reference_image_id as usize) >= n_images {
        return Err(PlanarMosaicError::InvalidReference {
            ref_id: reference_image_id,
            n_images,
        });
    }

    #[derive(Clone)]
    struct Edge {
        to: usize,
        // step matrix such that H_canvas_from_to = H_canvas_from_from * step
        step: nalgebra::Matrix3<f64>,
        cost: f64,
    }
    let mut adj: Vec<Vec<Edge>> = vec![Vec::new(); n_images];
    for p in pairs {
        let i = p.i as usize;
        let j = p.j as usize;
        if i >= n_images || j >= n_images || i == j {
            continue;
        }
        let h_j_from_i = mat3_from_arr(&p.j_from_i);
        let Some(inv) = h_j_from_i.try_inverse() else {
            continue;
        };
        // Step from i to j: H_canvas_j = H_canvas_i * inv(H_j_from_i)
        let step_i_to_j = inv;
        // Step from j to i: we can use H_j_from_i directly in the symmetric formula.
        let step_j_to_i = h_j_from_i;

        let inl = (p.inliers as f64).max(1.0);
        let err = if p.mean_inlier_error_px.is_finite() {
            p.mean_inlier_error_px.max(0.0)
        } else {
            1e6
        };
        let cost = (1.0 / inl) + 0.01 * err;

        adj[i].push(Edge {
            to: j,
            step: step_i_to_j,
            cost,
        });
        adj[j].push(Edge {
            to: i,
            step: step_j_to_i,
            cost,
        });
    }

    // Deterministic O(n^2) Dijkstra.
    let ref_idx = reference_image_id as usize;
    let mut dist: Vec<f64> = vec![f64::INFINITY; n_images];
    let mut visited: Vec<bool> = vec![false; n_images];
    let mut h_canvas_from: Vec<Option<nalgebra::Matrix3<f64>>> = vec![None; n_images];
    dist[ref_idx] = 0.0;
    h_canvas_from[ref_idx] = Some(nalgebra::Matrix3::identity());

    for _ in 0..n_images {
        // pick best unvisited
        let mut u: Option<usize> = None;
        let mut best = f64::INFINITY;
        for i in 0..n_images {
            if visited[i] {
                continue;
            }
            let d = dist[i];
            if d < best {
                best = d;
                u = Some(i);
            }
        }
        let Some(u) = u else {
            break;
        };
        if !best.is_finite() {
            break;
        }
        visited[u] = true;
        let Some(h_u) = h_canvas_from[u] else {
            continue;
        };
        for e in &adj[u] {
            if visited[e.to] {
                continue;
            }
            let alt = dist[u] + e.cost;
            let cur = dist[e.to];
            let better = alt + 1e-12 < cur;
            let tie = (alt - cur).abs() <= 1e-12;
            if better || (tie && u < e.to) {
                dist[e.to] = alt;
                h_canvas_from[e.to] = Some(h_u * e.step);
            }
        }
    }

    let mut canvas_from_image: Vec<[f64; 9]> = Vec::with_capacity(n_images);
    for h in h_canvas_from.iter().take(n_images) {
        let Some(h) = h.as_ref() else {
            return Err(PlanarMosaicError::Disconnected);
        };
        canvas_from_image.push(arr_from_mat3(h));
    }

    let mut bounds = compute_planar_bounds(image_sizes, &canvas_from_image);
    // Shift so bounds start at (0,0).
    let tx = -bounds.min_x;
    let ty = -bounds.min_y;
    let t = nalgebra::Matrix3::new(1.0, 0.0, tx, 0.0, 1.0, ty, 0.0, 0.0, 1.0);
    for h in &mut canvas_from_image {
        let m = t * mat3_from_arr(h);
        *h = arr_from_mat3(&m);
    }
    bounds = compute_planar_bounds(image_sizes, &canvas_from_image);

    Ok(PlanarMosaicSolutionV1 {
        version: 1,
        reference_image_id,
        canvas_from_image,
        bounds,
    })
}

pub fn compute_planar_bounds(
    image_sizes: &[(u32, u32)],
    canvas_from_image: &[[f64; 9]],
) -> PlanarBounds {
    let mut b = PlanarBounds {
        min_x: f64::INFINITY,
        min_y: f64::INFINITY,
        max_x: f64::NEG_INFINITY,
        max_y: f64::NEG_INFINITY,
    };
    let n = image_sizes.len().min(canvas_from_image.len());
    for (idx, (w, h)) in image_sizes.iter().take(n).enumerate() {
        let w = (*w as f64).max(1.0);
        let h = (*h as f64).max(1.0);
        let corners = [
            (0.0, 0.0),
            (w - 1.0, 0.0),
            (0.0, h - 1.0),
            (w - 1.0, h - 1.0),
        ];
        let m = &canvas_from_image[idx];
        for (x, y) in corners {
            if let Some((cx, cy)) = apply_h(m, x, y) {
                if cx.is_finite() && cy.is_finite() {
                    b.min_x = b.min_x.min(cx);
                    b.min_y = b.min_y.min(cy);
                    b.max_x = b.max_x.max(cx);
                    b.max_y = b.max_y.max(cy);
                }
            }
        }
    }
    if !b.min_x.is_finite() {
        PlanarBounds::default()
    } else {
        b
    }
}

/// Render a planar/mosaic composite to an RGBA8 tiled output.
///
/// This is a CPU path intended for deterministic previews and regression coverage.
#[allow(clippy::too_many_arguments)]
pub fn render_planar_mosaic_to_output(
    images: &[image::DynamicImage],
    image_sizes: &[(u32, u32)],
    canvas_from_image: &[[f64; 9]],
    editor: &crate::panorama::EditorState,
    masks: &std::collections::BTreeMap<u32, crate::render::MaskImage>,
    mask_behavior: &str, // "transparent"|"seam_only"
    blend: &str,         // "feather"|"multiband"|"gradient"
    multiband_levels: Option<u32>,
    feather_radius: u32,
    tile_size: u32,
    color_policy: crate::color::ColorPolicy,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
    output: &mut dyn crate::render::TiledOutput,
) -> std::result::Result<(), crate::render::TiledOutputError> {
    // The gradient-domain seam corrector is a quality-render-path mode; the
    // planar mosaic has no seam owner map to drive it.
    if blend == "gradient" {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "gradient seam blending is not supported for the planar-mosaic path"
                .to_string(),
        });
    }
    let n = images.len().min(canvas_from_image.len());
    if n == 0 {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "need at least one image".to_string(),
        });
    }

    let (out_w, out_h) = editor.output_size();
    output.init(out_w, out_h)?;

    let (off_x, off_y) = editor.crop_offset();
    let off_x = off_x as f64;
    let off_y = off_y as f64;

    let sources: Vec<crate::sample::SampleImage> = images
        .iter()
        .take(n)
        .map(crate::sample::SampleImage::from_dynamic)
        .collect();
    let invs: Vec<nalgebra::Matrix3<f64>> = canvas_from_image
        .iter()
        .take(n)
        .map(|h| {
            mat3_from_arr(h)
                .try_inverse()
                .ok_or(PlanarMosaicError::NonInvertible)
        })
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| crate::render::TiledOutputError::InvalidInput {
            message: "non-invertible planar transform".to_string(),
        })?;

    let tile = tile_size.max(1);
    let levels = multiband_levels.unwrap_or(6).max(1);
    let is_multiband = blend == "multiband";
    let blender: Box<dyn crate::blend::Blender> = if is_multiband {
        Box::new(crate::blend::multiband::MultiBandBlender {
            levels,
            feather: feather_radius as u16,
        })
    } else {
        Box::new(crate::blend::feather::FeatherBlender {
            radius: feather_radius as u16,
        })
    };
    // Expand every work tile by the blend halo so pyramid reconstruction /
    // feather softening see context across tile boundaries (same reasoning as
    // the quality render path's halo_for_levels); without it, multiband tiles
    // clamp at their edges and produce visible discontinuities.
    let halo = if is_multiband {
        crate::final_render_quality::mosaic_halo_for_levels(levels)
    } else {
        feather_radius
    };

    let use_mask = mask_behavior != "seam_only";
    let input_decode = color_policy.input_decode;

    for ty in (0..out_h).step_by(tile as usize) {
        for tx in (0..out_w).step_by(tile as usize) {
            let tw = (out_w - tx).min(tile);
            let th = (out_h - ty).min(tile);

            if let Some(f) = tile_filter {
                if !f(tx, ty, tw, th) {
                    continue;
                }
            }

            // Work rect expanded by the blend halo; the blend sees context
            // across tile borders and only the interior tile is written back.
            let wx = tx.saturating_sub(halo);
            let wy = ty.saturating_sub(halo);
            let ww = (tx + tw + halo).min(out_w) - wx;
            let wh = (ty + th + halo).min(out_h) - wy;
            let px = (ww as usize) * (wh as usize);

            let mut tiles_rgb: Vec<Vec<f32>> = Vec::with_capacity(n);
            let mut tiles_w: Vec<Vec<f32>> = Vec::with_capacity(n);
            let mut tiles_validity: Vec<Vec<u8>> = Vec::with_capacity(n);
            let mut coverage: Vec<f32> = vec![0.0; px];

            for i in 0..n {
                let mut rgb = vec![0.0f32; px * 3];
                let mut w = vec![0.0f32; px];
                let mut valid = vec![0u8; px];
                let img = &sources[i];
                let (iw, ih) = image_sizes
                    .get(i)
                    .copied()
                    .unwrap_or((img.width(), img.height()));
                let inv = &invs[i];

                let mask = masks.get(&(i as u32));

                for y in 0..wh {
                    for x in 0..ww {
                        let out_x = (wx + x) as f64 + off_x;
                        let out_y = (wy + y) as f64 + off_y;
                        // Map canvas -> image
                        let v = inv * nalgebra::Vector3::new(out_x, out_y, 1.0);
                        if v.z.abs() < 1e-12 {
                            continue;
                        }
                        let sx = v.x / v.z;
                        let sy = v.y / v.z;
                        if sx < 0.0
                            || sy < 0.0
                            || sx > (iw.saturating_sub(1) as f64)
                            || sy > (ih.saturating_sub(1) as f64)
                        {
                            continue;
                        }

                        let mut weight = 1.0f64;
                        if use_mask {
                            if let Some(m) = mask {
                                let (exclude, _include) = m.sample_weights(sx, sy);
                                // Canonical mask semantics (red excludes, green
                                // prefers, red wins when both are set): the base
                                // mosaic weight is already 1.0, so green has
                                // nothing to restore and red always excludes.
                                weight *= (1.0 - exclude).clamp(0.0, 1.0);
                            }
                        }
                        if weight <= 0.0 {
                            continue;
                        }

                        let ([lr, lg, lb], alpha) =
                            img.sample_bilinear_linear_rgba(sx, sy, input_decode);
                        if !crate::sample::alpha_is_coverage(alpha) {
                            continue;
                        }
                        weight *= f64::from(alpha);

                        let p = (y as usize) * (ww as usize) + (x as usize);
                        w[p] = weight as f32;
                        let bi = p * 3;
                        rgb[bi] = lr;
                        rgb[bi + 1] = lg;
                        rgb[bi + 2] = lb;
                        valid[p] = 1;
                        coverage[p] = coverage[p].max(w[p]);
                    }
                }

                tiles_rgb.push(rgb);
                tiles_w.push(w);
                tiles_validity.push(valid);
            }

            let blended = blender
                .blend_tile(&crate::blend::BlendTileContext {
                    tile_w: ww,
                    tile_h: wh,
                    image_tiles_rgb: &tiles_rgb,
                    weight_tiles: &tiles_w,
                    score_tiles: None,
                    // Sample-present masks recorded 1:1 with the stored
                    // plates: the blender clips the feather skirt (and
                    // normalizes the pyramid) to actually-sampled pixels, so
                    // zero-fill outside an image's support never mixes into
                    // seams — the same coverage convention the quality render
                    // path. (feather_radius = 0 keeps the
                    // raw-weight identity, byte-identical to the old path.)
                    validity_tiles: Some(&tiles_validity),
                })
                .map_err(|e| crate::render::TiledOutputError::InvalidInput {
                    message: format!("blend failed: {e}"),
                })?;

            // Crop the interior tile out of the haloed work buffer.
            let crop_x = (tx - wx) as usize;
            let crop_y = (ty - wy) as usize;
            let mut out_rgba: Vec<u8> = vec![0u8; (tw as usize) * (th as usize) * 4];
            for row in 0..th as usize {
                for col in 0..tw as usize {
                    let sp = (row + crop_y) * (ww as usize) + col + crop_x;
                    let di = (row * (tw as usize) + col) * 4;
                    if coverage[sp] <= 0.0 {
                        out_rgba[di + 3] = 0;
                        continue;
                    }
                    let si = sp * 4;
                    let rgb_lin = [blended.rgba[si], blended.rgba[si + 1], blended.rgba[si + 2]];
                    let rgb8 = color_policy.encode_linear_rgb_to_u8(rgb_lin);
                    out_rgba[di] = rgb8[0];
                    out_rgba[di + 1] = rgb8[1];
                    out_rgba[di + 2] = rgb8[2];
                    out_rgba[di + 3] = 255;
                }
            }

            output.write_tile_rgba8(tx, ty, tw, th, &out_rgba)?;
        }
    }
    Ok(())
}

/// Render a planar/mosaic composite to an RGB16 tiled output.
#[allow(clippy::too_many_arguments)]
pub fn render_planar_mosaic_to_output_rgb16(
    images: &[image::DynamicImage],
    image_sizes: &[(u32, u32)],
    canvas_from_image: &[[f64; 9]],
    editor: &crate::panorama::EditorState,
    masks: &std::collections::BTreeMap<u32, crate::render::MaskImage>,
    mask_behavior: &str,
    blend: &str,
    multiband_levels: Option<u32>,
    feather_radius: u32,
    tile_size: u32,
    color_policy: crate::color::ColorPolicy,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
    output: &mut dyn crate::render::TiledOutputRgb16,
) -> std::result::Result<(), crate::render::TiledOutputError> {
    // The gradient-domain seam corrector is a quality-render-path mode; the
    // planar mosaic has no seam owner map to drive it.
    if blend == "gradient" {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "gradient seam blending is not supported for the planar-mosaic path"
                .to_string(),
        });
    }
    let n = images.len().min(canvas_from_image.len());
    if n == 0 {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "need at least one image".to_string(),
        });
    }

    let (out_w, out_h) = editor.output_size();
    output.init(out_w, out_h)?;

    let (off_x, off_y) = editor.crop_offset();
    let off_x = off_x as f64;
    let off_y = off_y as f64;

    let sources: Vec<crate::sample::SampleImage> = images
        .iter()
        .take(n)
        .map(crate::sample::SampleImage::from_dynamic)
        .collect();
    let invs: Vec<nalgebra::Matrix3<f64>> = canvas_from_image
        .iter()
        .take(n)
        .map(|h| {
            mat3_from_arr(h)
                .try_inverse()
                .ok_or(PlanarMosaicError::NonInvertible)
        })
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| crate::render::TiledOutputError::InvalidInput {
            message: "non-invertible planar transform".to_string(),
        })?;

    let tile = tile_size.max(1);
    let levels = multiband_levels.unwrap_or(6).max(1);
    let is_multiband = blend == "multiband";
    let blender: Box<dyn crate::blend::Blender> = if is_multiband {
        Box::new(crate::blend::multiband::MultiBandBlender {
            levels,
            feather: feather_radius as u16,
        })
    } else {
        Box::new(crate::blend::feather::FeatherBlender {
            radius: feather_radius as u16,
        })
    };
    // Expand every work tile by the blend halo so pyramid reconstruction /
    // feather softening see context across tile boundaries (same reasoning as
    // the quality render path's halo_for_levels); without it, multiband tiles
    // clamp at their edges and produce visible discontinuities.
    let halo = if is_multiband {
        crate::final_render_quality::mosaic_halo_for_levels(levels)
    } else {
        feather_radius
    };

    let use_mask = mask_behavior != "seam_only";
    let input_decode = color_policy.input_decode;

    for ty in (0..out_h).step_by(tile as usize) {
        for tx in (0..out_w).step_by(tile as usize) {
            let tw = (out_w - tx).min(tile);
            let th = (out_h - ty).min(tile);

            if let Some(f) = tile_filter {
                if !f(tx, ty, tw, th) {
                    continue;
                }
            }

            // Work rect expanded by the blend halo; the blend sees context
            // across tile borders and only the interior tile is written back.
            let wx = tx.saturating_sub(halo);
            let wy = ty.saturating_sub(halo);
            let ww = (tx + tw + halo).min(out_w) - wx;
            let wh = (ty + th + halo).min(out_h) - wy;
            let px = (ww as usize) * (wh as usize);

            let mut tiles_rgb: Vec<Vec<f32>> = Vec::with_capacity(n);
            let mut tiles_w: Vec<Vec<f32>> = Vec::with_capacity(n);
            let mut tiles_validity: Vec<Vec<u8>> = Vec::with_capacity(n);
            let mut coverage: Vec<f32> = vec![0.0; px];

            for i in 0..n {
                let mut rgb = vec![0.0f32; px * 3];
                let mut w = vec![0.0f32; px];
                let mut valid = vec![0u8; px];
                let img = &sources[i];
                let (iw, ih) = image_sizes
                    .get(i)
                    .copied()
                    .unwrap_or((img.width(), img.height()));
                let inv = &invs[i];

                let mask = masks.get(&(i as u32));

                for y in 0..wh {
                    for x in 0..ww {
                        let out_x = (wx + x) as f64 + off_x;
                        let out_y = (wy + y) as f64 + off_y;
                        let v = inv * nalgebra::Vector3::new(out_x, out_y, 1.0);
                        if v.z.abs() < 1e-12 {
                            continue;
                        }
                        let sx = v.x / v.z;
                        let sy = v.y / v.z;
                        if sx < 0.0
                            || sy < 0.0
                            || sx > (iw.saturating_sub(1) as f64)
                            || sy > (ih.saturating_sub(1) as f64)
                        {
                            continue;
                        }

                        let mut weight = 1.0f64;
                        if use_mask {
                            if let Some(m) = mask {
                                let (exclude, _include) = m.sample_weights(sx, sy);
                                // Canonical mask semantics (red excludes, green
                                // prefers, red wins when both are set): the base
                                // mosaic weight is already 1.0, so green has
                                // nothing to restore and red always excludes.
                                weight *= (1.0 - exclude).clamp(0.0, 1.0);
                            }
                        }
                        if weight <= 0.0 {
                            continue;
                        }

                        let ([lr, lg, lb], alpha) =
                            img.sample_bilinear_linear_rgba(sx, sy, input_decode);
                        if !crate::sample::alpha_is_coverage(alpha) {
                            continue;
                        }
                        weight *= f64::from(alpha);

                        let p = (y as usize) * (ww as usize) + (x as usize);
                        w[p] = weight as f32;
                        let bi = p * 3;
                        rgb[bi] = lr;
                        rgb[bi + 1] = lg;
                        rgb[bi + 2] = lb;
                        valid[p] = 1;
                        coverage[p] = coverage[p].max(w[p]);
                    }
                }

                tiles_rgb.push(rgb);
                tiles_w.push(w);
                tiles_validity.push(valid);
            }

            let blended = blender
                .blend_tile(&crate::blend::BlendTileContext {
                    tile_w: ww,
                    tile_h: wh,
                    image_tiles_rgb: &tiles_rgb,
                    weight_tiles: &tiles_w,
                    score_tiles: None,
                    // Sample-present masks recorded 1:1 with the stored
                    // plates: the blender clips the feather skirt (and
                    // normalizes the pyramid) to actually-sampled pixels, so
                    // zero-fill outside an image's support never mixes into
                    // seams — the same coverage convention the quality render
                    // path. (feather_radius = 0 keeps the
                    // raw-weight identity, byte-identical to the old path.)
                    validity_tiles: Some(&tiles_validity),
                })
                .map_err(|e| crate::render::TiledOutputError::InvalidInput {
                    message: format!("blend failed: {e}"),
                })?;

            // Crop the interior tile out of the haloed work buffer.
            let crop_x = (tx - wx) as usize;
            let crop_y = (ty - wy) as usize;
            let mut out_rgb16: Vec<u16> = vec![0u16; (tw as usize) * (th as usize) * 3];
            for row in 0..th as usize {
                for col in 0..tw as usize {
                    let sp = (row + crop_y) * (ww as usize) + col + crop_x;
                    if coverage[sp] <= 0.0 {
                        continue;
                    }
                    let si = sp * 4;
                    let rgb_lin = [blended.rgba[si], blended.rgba[si + 1], blended.rgba[si + 2]];
                    let rgb16 = color_policy.encode_linear_rgb_to_u16(rgb_lin);
                    let di = (row * (tw as usize) + col) * 3;
                    out_rgb16[di] = rgb16[0];
                    out_rgb16[di + 1] = rgb16[1];
                    out_rgb16[di + 2] = rgb16[2];
                }
            }

            output.write_tile_rgb16(tx, ty, tw, th, &out_rgb16)?;
        }
    }
    Ok(())
}

/// Render a planar/mosaic composite to an RGB f32 tiled output.
#[allow(clippy::too_many_arguments)]
pub fn render_planar_mosaic_to_output_rgb_f32(
    images: &[image::DynamicImage],
    image_sizes: &[(u32, u32)],
    canvas_from_image: &[[f64; 9]],
    editor: &crate::panorama::EditorState,
    masks: &std::collections::BTreeMap<u32, crate::render::MaskImage>,
    mask_behavior: &str,
    blend: &str,
    multiband_levels: Option<u32>,
    feather_radius: u32,
    tile_size: u32,
    color_policy: crate::color::ColorPolicy,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
    output: &mut dyn crate::render::TiledOutputRgbF32,
) -> std::result::Result<(), crate::render::TiledOutputError> {
    // The gradient-domain seam corrector is a quality-render-path mode; the
    // planar mosaic has no seam owner map to drive it.
    if blend == "gradient" {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "gradient seam blending is not supported for the planar-mosaic path"
                .to_string(),
        });
    }
    let n = images.len().min(canvas_from_image.len());
    if n == 0 {
        return Err(crate::render::TiledOutputError::InvalidInput {
            message: "need at least one image".to_string(),
        });
    }

    let (out_w, out_h) = editor.output_size();
    output.init(out_w, out_h)?;

    let (off_x, off_y) = editor.crop_offset();
    let off_x = off_x as f64;
    let off_y = off_y as f64;

    let sources: Vec<crate::sample::SampleImage> = images
        .iter()
        .take(n)
        .map(crate::sample::SampleImage::from_dynamic)
        .collect();
    let invs: Vec<nalgebra::Matrix3<f64>> = canvas_from_image
        .iter()
        .take(n)
        .map(|h| {
            mat3_from_arr(h)
                .try_inverse()
                .ok_or(PlanarMosaicError::NonInvertible)
        })
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| crate::render::TiledOutputError::InvalidInput {
            message: "non-invertible planar transform".to_string(),
        })?;

    let tile = tile_size.max(1);
    let levels = multiband_levels.unwrap_or(6).max(1);
    let is_multiband = blend == "multiband";
    let blender: Box<dyn crate::blend::Blender> = if is_multiband {
        Box::new(crate::blend::multiband::MultiBandBlender {
            levels,
            feather: feather_radius as u16,
        })
    } else {
        Box::new(crate::blend::feather::FeatherBlender {
            radius: feather_radius as u16,
        })
    };
    // Expand every work tile by the blend halo so pyramid reconstruction /
    // feather softening see context across tile boundaries (same reasoning as
    // the quality render path's halo_for_levels); without it, multiband tiles
    // clamp at their edges and produce visible discontinuities.
    let halo = if is_multiband {
        crate::final_render_quality::mosaic_halo_for_levels(levels)
    } else {
        feather_radius
    };

    let use_mask = mask_behavior != "seam_only";
    let input_decode = color_policy.input_decode;

    let encode_rgb_f32 =
        |rgb_lin: [f32; 3]| -> [f32; 3] { color_policy.encode_linear_rgb_to_f32(rgb_lin) };

    for ty in (0..out_h).step_by(tile as usize) {
        for tx in (0..out_w).step_by(tile as usize) {
            let tw = (out_w - tx).min(tile);
            let th = (out_h - ty).min(tile);

            if let Some(f) = tile_filter {
                if !f(tx, ty, tw, th) {
                    continue;
                }
            }

            // Work rect expanded by the blend halo; the blend sees context
            // across tile borders and only the interior tile is written back.
            let wx = tx.saturating_sub(halo);
            let wy = ty.saturating_sub(halo);
            let ww = (tx + tw + halo).min(out_w) - wx;
            let wh = (ty + th + halo).min(out_h) - wy;
            let px = (ww as usize) * (wh as usize);

            let mut tiles_rgb: Vec<Vec<f32>> = Vec::with_capacity(n);
            let mut tiles_w: Vec<Vec<f32>> = Vec::with_capacity(n);
            let mut tiles_validity: Vec<Vec<u8>> = Vec::with_capacity(n);
            let mut coverage: Vec<f32> = vec![0.0; px];

            for i in 0..n {
                let mut rgb = vec![0.0f32; px * 3];
                let mut w = vec![0.0f32; px];
                let mut valid = vec![0u8; px];
                let img = &sources[i];
                let (iw, ih) = image_sizes
                    .get(i)
                    .copied()
                    .unwrap_or((img.width(), img.height()));
                let inv = &invs[i];

                let mask = masks.get(&(i as u32));

                for y in 0..wh {
                    for x in 0..ww {
                        let out_x = (wx + x) as f64 + off_x;
                        let out_y = (wy + y) as f64 + off_y;
                        let v = inv * nalgebra::Vector3::new(out_x, out_y, 1.0);
                        if v.z.abs() < 1e-12 {
                            continue;
                        }
                        let sx = v.x / v.z;
                        let sy = v.y / v.z;
                        if sx < 0.0
                            || sy < 0.0
                            || sx > (iw.saturating_sub(1) as f64)
                            || sy > (ih.saturating_sub(1) as f64)
                        {
                            continue;
                        }

                        let mut weight = 1.0f64;
                        if use_mask {
                            if let Some(m) = mask {
                                let (exclude, _include) = m.sample_weights(sx, sy);
                                // Canonical mask semantics (red excludes, green
                                // prefers, red wins when both are set): the base
                                // mosaic weight is already 1.0, so green has
                                // nothing to restore and red always excludes.
                                weight *= (1.0 - exclude).clamp(0.0, 1.0);
                            }
                        }
                        if weight <= 0.0 {
                            continue;
                        }

                        let ([lr, lg, lb], alpha) =
                            img.sample_bilinear_linear_rgba(sx, sy, input_decode);
                        if !crate::sample::alpha_is_coverage(alpha) {
                            continue;
                        }
                        weight *= f64::from(alpha);

                        let p = (y as usize) * (ww as usize) + (x as usize);
                        w[p] = weight as f32;
                        let bi = p * 3;
                        rgb[bi] = lr;
                        rgb[bi + 1] = lg;
                        rgb[bi + 2] = lb;
                        valid[p] = 1;
                        coverage[p] = coverage[p].max(w[p]);
                    }
                }

                tiles_rgb.push(rgb);
                tiles_w.push(w);
                tiles_validity.push(valid);
            }

            let blended = blender
                .blend_tile(&crate::blend::BlendTileContext {
                    tile_w: ww,
                    tile_h: wh,
                    image_tiles_rgb: &tiles_rgb,
                    weight_tiles: &tiles_w,
                    score_tiles: None,
                    // Sample-present masks recorded 1:1 with the stored
                    // plates: the blender clips the feather skirt (and
                    // normalizes the pyramid) to actually-sampled pixels, so
                    // zero-fill outside an image's support never mixes into
                    // seams — the same coverage convention the quality render
                    // path. (feather_radius = 0 keeps the
                    // raw-weight identity, byte-identical to the old path.)
                    validity_tiles: Some(&tiles_validity),
                })
                .map_err(|e| crate::render::TiledOutputError::InvalidInput {
                    message: format!("blend failed: {e}"),
                })?;

            // Crop the interior tile out of the haloed work buffer.
            let crop_x = (tx - wx) as usize;
            let crop_y = (ty - wy) as usize;
            let mut out_rgb: Vec<f32> = vec![0.0f32; (tw as usize) * (th as usize) * 3];
            for row in 0..th as usize {
                for col in 0..tw as usize {
                    let sp = (row + crop_y) * (ww as usize) + col + crop_x;
                    if coverage[sp] <= 0.0 {
                        continue;
                    }
                    let si = sp * 4;
                    let rgb_out = encode_rgb_f32([
                        blended.rgba[si],
                        blended.rgba[si + 1],
                        blended.rgba[si + 2],
                    ]);
                    let di = (row * (tw as usize) + col) * 3;
                    out_rgb[di] = rgb_out[0];
                    out_rgb[di + 1] = rgb_out[1];
                    out_rgb[di + 2] = rgb_out[2];
                }
            }

            output.write_tile_rgb_f32(tx, ty, tw, th, &out_rgb)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ransac_homography_recovers_translation_from_exactly_four_points() {
        // Regression: homography RANSAC used to fail at the bare-minimum
        // sample size (4 points), which is the smallest legal manual-CP set.
        let points = vec![
            ([0.0, 0.0], [16.0, 0.0]),
            ([32.0, 0.0], [48.0, 0.0]),
            ([0.0, 16.0], [16.0, 16.0]),
            ([32.0, 16.0], [48.0, 16.0]),
        ];
        let src: Vec<(f64, f64)> = points.iter().map(|(a, _)| (a[0], a[1])).collect();
        let dst: Vec<(f64, f64)> = points.iter().map(|(_, b)| (b[0], b[1])).collect();
        let h = estimate_homography_dlt(&src, &dst);
        assert!(h.is_some(), "DLT should estimate from 4 exact points");
        let h = h.unwrap();
        for (a, b) in points.iter() {
            let (xp, yp) = apply_h(&h, a[0], a[1]).unwrap();
            assert!(
                ((xp - b[0]).powi(2) + (yp - b[1]).powi(2)).sqrt() < 1e-6,
                "reprojection off: ({xp},{yp}) vs {b:?}"
            );
        }
        let pairs = vec![PairCorrespondencesV1 {
            i: 0,
            j: 1,
            points: points.clone(),
        }];
        let cfg = PlanarRansacConfigV1 {
            min_inliers: 4,
            ..Default::default()
        };
        let xforms = estimate_planar_pair_transforms(PlanarTransformModel::Homography, &pairs, cfg);
        assert_eq!(xforms.len(), 1, "expected one pair transform");
        assert!(xforms[0].inliers >= 4);
    }

    #[test]
    fn planar_ransac_rejects_mirrored_and_folded_points() {
        let points: Vec<[f64; 2]> = (0..40)
            .map(|k| [(k * 53 % 600) as f64, (k * 97 % 400) as f64])
            .collect();
        let estimate = |model, map: &dyn Fn([f64; 2]) -> [f64; 2]| {
            let pairs = [PairCorrespondencesV1 {
                i: 0,
                j: 1,
                points: points.iter().map(|&p| (p, map(p))).collect(),
            }];
            estimate_planar_pair_transforms(model, &pairs, PlanarRansacConfigV1::default())
        };

        let mirror = |[x, y]: [f64; 2]| [620.0 - x, y];
        assert!(estimate(PlanarTransformModel::Affine, &mirror).is_empty());
        assert!(estimate(PlanarTransformModel::Homography, &mirror).is_empty());

        // w = 0 at x = 300: only one side can be in front of the camera.
        let fold = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.01, 0.0, -3.005];
        let folded = |[x, y]: [f64; 2]| apply_h(&fold, x, y).unwrap().into();
        let inliers = estimate(PlanarTransformModel::Homography, &folded)
            .first()
            .map_or(0, |t| t.inliers as usize);
        let larger_side = points.iter().filter(|p| p[0] > 300.5).count();
        assert!(inliers <= larger_side.max(points.len() - larger_side));
    }

    #[test]
    fn planar_bounds_of_identity_is_image_size() {
        let sizes = vec![(10u32, 5u32)];
        let h = vec![[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]];
        let b = compute_planar_bounds(&sizes, &h);
        assert!(b.max_x > b.min_x);
        assert!(b.max_y > b.min_y);
        assert_eq!(b.width_ceil(), 10);
        assert_eq!(b.height_ceil(), 5);
    }

    #[test]
    fn solve_planar_mosaic_connects_two_images_via_translation() {
        let sizes = vec![(100u32, 80u32), (100u32, 80u32)];
        // Image 1 is translated +20px in x relative to image 0.
        // So x1 = x0 + 20 => H_1_from_0 has +20.
        let h_1_from_0 = [1.0, 0.0, 20.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let pairs = vec![PairTransformV1 {
            i: 0,
            j: 1,
            j_from_i: h_1_from_0,
            inliers: 20,
            mean_inlier_error_px: 0.0,
        }];
        let sol = solve_planar_mosaic_v1(&sizes, 0, &pairs).unwrap();
        assert_eq!(sol.canvas_from_image.len(), 2);
        // Because the solver shifts bounds to keep coordinates non-negative, the absolute
        // translations can change; verify the relative relation instead.
        let h0 = mat3_from_arr(&sol.canvas_from_image[0]);
        let h1 = mat3_from_arr(&sol.canvas_from_image[1]);
        let inv = mat3_from_arr(&h_1_from_0).try_inverse().unwrap();
        let pred = h0 * inv;
        let mut max_abs = 0.0f64;
        for (a, b) in pred.iter().zip(h1.iter()) {
            max_abs = max_abs.max((a - b).abs());
        }
        assert!(
            max_abs < 1e-9,
            "max_abs={max_abs} h0={:?} h1={:?}",
            sol.canvas_from_image[0],
            sol.canvas_from_image[1]
        );
    }

    #[test]
    fn planar_ransac_does_not_abort_on_degenerate_first_sample() {
        // Regression: ransac_estimate used to early-return None when a sampled minimal set was
        // degenerate (due to `?` propagation). We want it to keep sampling.
        let model = PlanarTransformModel::Affine;

        // Points 0..=2 are colinear, point 3 is off the line.
        // Any sample including point 3 is non-degenerate for affine estimation.
        let src = [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (0.0, 10.0)];
        let dst: Vec<(f64, f64)> = src.iter().map(|&(x, y)| (x + 5.0, y + 7.0)).collect();

        let points: Vec<([f64; 2], [f64; 2])> = src
            .iter()
            .zip(dst.iter())
            .map(|(&(x, y), &(u, v))| ([x, y], [u, v]))
            .collect();

        let pairs = vec![PairCorrespondencesV1 { i: 0, j: 1, points }];

        let cfg = PlanarRansacConfigV1 {
            max_iterations: 50,
            inlier_threshold_px: 1e-6,
            confidence: 0.99,
            min_inliers: 3,
        };

        let out = estimate_planar_pair_transforms(model, &pairs, cfg);
        assert_eq!(out.len(), 1, "expected one estimated transform");
        let h = out[0].j_from_i;
        let got = apply_h(&h, 0.0, 0.0).unwrap();
        assert!((got.0 - 5.0).abs() < 1e-6);
        assert!((got.1 - 7.0).abs() < 1e-6);
    }

    #[test]
    fn mosaic_render_decodes_before_interpolating_like_the_pano_path() {
        // A half-pixel-shifted gradient rendered to RGB16: output pixel x
        // samples the input exactly between columns x-1 and x. The mosaic path
        // must decode to scene-linear *before* interpolating (same as the
        // panorama seam path), not interpolate in gamma space and round to an
        // intermediate u8. In 16-bit output units the two orders differ by
        // several lsb on a coarse gradient, so this pins the decode order.
        let w = 32u32;
        let h = 16u32;
        let mut img = image::RgbaImage::new(w, h);
        for x in 0..w {
            for y in 0..h {
                let v = (x * 8) as u8;
                img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        let images = vec![image::DynamicImage::ImageRgba8(img)];
        // canvas_from_image = translate(+0.5): output x samples input at x-0.5.
        let canvas_from_image = vec![[1.0, 0.0, 0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]];
        let editor = crate::panorama::EditorState {
            output_width: w,
            output_height: h,
            ..Default::default()
        };
        let color_policy = crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb");

        let mut out = crate::render::InMemoryTiledOutputRgb16::default();
        render_planar_mosaic_to_output_rgb16(
            &images,
            &[(w, h)],
            &canvas_from_image,
            &editor,
            &std::collections::BTreeMap::new(),
            "transparent",
            "feather",
            None,
            0, // feather_radius
            16,
            color_policy,
            None,
            &mut out,
        )
        .unwrap();
        let (ow, oh, buf) = out.into_rgb16().unwrap();
        assert_eq!((ow, oh), (w, h));

        let decode = crate::color::transfer::srgb_u8_to_linear_f32;
        for y in 1..h - 1 {
            for x in 1..w {
                let v0 = ((x - 1) * 8) as u8;
                let v1 = (x * 8) as u8;
                // Decode-first oracle (the panorama path's semantics).
                let lin = (decode(v0) + decode(v1)) / 2.0;
                let want = color_policy.encode_linear_rgb_to_u16([lin, lin, lin])[0];
                let got = buf[((y as usize) * (w as usize) + (x as usize)) * 3];
                assert!(
                    got.abs_diff(want) <= 2,
                    "output ({x},{y}): got {got} want {want} \
                     (gamma-domain interpolation drifts by ~7+ lsb in u16)"
                );
            }
        }
    }

    #[test]
    fn mosaic_transparent_source_does_not_cover_opaque_source() {
        let images = vec![
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                8,
                8,
                image::Rgba([255, 0, 0, 0]),
            )),
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                8,
                8,
                image::Rgba([0, 0, 255, 255]),
            )),
        ];
        let transforms = vec![[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]; 2];
        let editor = crate::panorama::EditorState {
            output_width: 8,
            output_height: 8,
            ..Default::default()
        };
        let policy = crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb");
        for (blend, levels, feather) in [("feather", None, 0), ("multiband", Some(2), 2)] {
            let mut out = crate::render::InMemoryTiledOutput::default();
            render_planar_mosaic_to_output(
                &images,
                &[(8, 8); 2],
                &transforms,
                &editor,
                &std::collections::BTreeMap::new(),
                "transparent",
                blend,
                levels,
                feather,
                8,
                policy,
                None,
                &mut out,
            )
            .unwrap();
            let buf = out.read_to_vec_rgba8().unwrap();
            assert_eq!(
                &buf[4 * (4 * 8 + 4)..4 * (4 * 8 + 4) + 4],
                &[0, 0, 255, 255]
            );
        }
    }

    #[test]
    fn mosaic_render_work_buffer_stride_survives_a_blend_halo() {
        // Regression: the work-tile samplers indexed their haloed buffers at
        // the interior tile stride (`y * tw + x`) while the blender and the
        // crop-back read the haloed work stride (`y * ww + x`). Any blend
        // with a halo (multiband, or feather radius > 0) scrambled the
        // composite; the feather-radius-0 fixtures never noticed. A single
        // flat image must come out exactly flat for every tile.
        let w = 48u32;
        let h = 32u32;
        let mut img = image::RgbaImage::new(w, h);
        for x in 0..w {
            for y in 0..h {
                img.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        let images = vec![image::DynamicImage::ImageRgba8(img)];
        let canvas_from_image = vec![[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]];
        let editor = crate::panorama::EditorState {
            output_width: w,
            output_height: h,
            ..Default::default()
        };
        let color_policy = crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb");

        for (blend, levels, feather) in [("multiband", Some(3u32), 0u32), ("feather", None, 5u32)] {
            let mut out = crate::render::InMemoryTiledOutput::default();
            render_planar_mosaic_to_output(
                &images,
                &[(w, h)],
                &canvas_from_image,
                &editor,
                &std::collections::BTreeMap::new(),
                "transparent",
                blend,
                levels,
                feather,
                16,
                color_policy,
                None,
                &mut out,
            )
            .unwrap();
            let buf = out.read_to_vec_rgba8().unwrap();
            for y in 0..h {
                for x in 0..w {
                    let p = ((y as usize) * (w as usize) + (x as usize)) * 4;
                    assert_eq!(
                        &buf[p..p + 4],
                        &[255, 0, 0, 255],
                        "{blend}/{feather}: pixel ({x},{y}) scrambled by the haloed work stride"
                    );
                }
            }
        }
    }
}
