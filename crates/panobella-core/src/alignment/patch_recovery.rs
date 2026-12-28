//! Coarse-to-fine patch matching for disconnected photographic sweeps.
//!
//! Local, normalized gradient patches tolerate exposure shifts that break
//! binary feature descriptors. A coarse homography only supplies a search
//! window. A separate subpixel match and rotation consensus must verify the
//! final control points.

use super::features::{recovery_luma, Descriptor, DetectionResult, Keypoint, KeypointDescriptor};
use super::matching::{GeometricTransform, KeypointMatch, RansacConfig, RobustMatcher};
use super::pairs::ImagePair;
use super::recovery::{search_relative_rotation, PutativeMatch, RecoveryConfig};
use image::{DynamicImage, ImageBuffer, Luma};
use nalgebra::{DMatrix, DMatrixView, DMatrixViewMut, Matrix3, Vector3};
use rayon::prelude::*;

const COARSE_SIZE: u32 = 400;
const REFINE_SIZE: u32 = 1600;
const PATCH: usize = 13;
const PATCH_AREA: usize = PATCH * PATCH;
const SEARCH_STEP: u32 = 3;

type Pixel = [f32; 2];
type GrayF = ImageBuffer<Luma<f32>, Vec<f32>>;

pub(super) struct PatchImage {
    dimensions: (u32, u32),
    coarse: GrayF,
    detail: GrayF,
    targets: Vec<Pixel>,
    target_patches: PatchSet,
    seeds: Vec<Pixel>,
    /// The seed patches with enough contrast under every trial scale and
    /// angle, in search order, and the seed each belongs to. Every pair with
    /// this image on the left uses the same ones.
    query_seeds: Vec<usize>,
    query_patches: PatchSet,
}

/// Low-frequency coefficients kept per patch for the correlation bound.
const LOW: usize = 44;

/// Patch descriptors with what is needed to bound their correlations: with
/// `L` the first [`LOW`] coefficients in an orthonormal basis and `r` the norm
/// of the rest, `a . b <= L(a) . L(b) + r(a) r(b)` (Cauchy-Schwarz).
struct PatchSet {
    patches: Vec<[f32; PATCH_AREA]>,
    /// One column per patch.
    low: DMatrix<f32>,
    rest: Vec<f32>,
}

impl PatchSet {
    fn new(patches: Vec<[f32; PATCH_AREA]>) -> Self {
        let all = DMatrixView::from_slice(patches.as_flattened(), PATCH_AREA, patches.len());
        let low = low_frequency_basis() * all;
        let energy = |values: &[f32]| values.iter().map(|v| f64::from(v * v)).sum::<f64>();
        let rest = patches
            .iter()
            .zip(low.column_iter())
            .map(|(patch, low)| (energy(patch) - energy(low.as_slice())).max(0.0).sqrt() as f32)
            .collect();
        Self { patches, low, rest }
    }
}

/// The [`LOW`] lowest 2-D cosine functions of a patch, one per row. The
/// constant one is left out: patches have zero mean.
fn low_frequency_basis() -> DMatrix<f32> {
    let mut waves: Vec<(usize, usize)> = (1..PATCH_AREA).map(|i| (i % PATCH, i / PATCH)).collect();
    waves.sort_by_key(|&(u, v)| (u * u + v * v, u));
    let wave = |u: usize, x: usize| {
        let n = PATCH as f64;
        let norm = if u == 0 { 1.0 / n } else { 2.0 / n };
        norm.sqrt() * (std::f64::consts::PI * (x as f64 + 0.5) * u as f64 / n).cos()
    };
    DMatrix::from_fn(LOW, PATCH_AREA, |k, i| {
        let (u, v) = waves[k];
        (wave(u, i % PATCH) * wave(v, i / PATCH)) as f32
    })
}

fn correlation(a: &[f32; PATCH_AREA], b: &[f32; PATCH_AREA]) -> f32 {
    let (a, a_rest) = a.as_chunks::<8>();
    let (b, b_rest) = b.as_chunks::<8>();
    let mut sums = [0.0f32; 8];
    for (a, b) in a.iter().zip(b) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += a * b;
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(a, b)| a * b).sum();
    sums.iter().sum::<f32>() + rest
}

/// For every seed the best-correlated target above `floor` over all of its
/// query patches: `(score, target, query)`, the first one on ties. `None` once
/// `needed` turns false.
fn best_targets(
    queries: &PatchSet,
    query_seeds: &[usize],
    seeds: usize,
    targets: &PatchSet,
    floor: f32,
    needed: &dyn Fn() -> bool,
) -> Option<Vec<Option<(f32, usize, usize)>>> {
    /// Queries per matrix product; the score block stays in the L2 cache.
    const BATCH: usize = 64;
    /// Far above the rounding error of the bound.
    const SLACK: f32 = 1e-3;
    const LANES: usize = 16;
    let mut best = vec![None; seeds];
    let count = targets.patches.len();
    let low_targets = targets.low.transpose();
    let mut scores = vec![0.0f32; count * BATCH];
    for (batch, seeds) in query_seeds.chunks(BATCH).enumerate() {
        if !needed() {
            return None;
        }
        let first = batch * BATCH;
        let scores = &mut scores[..count * seeds.len()];
        low_targets.mul_to(
            &queries.low.columns(first, seeds.len()),
            &mut DMatrixViewMut::from_slice(scores, count, seeds.len()),
        );
        for (column, &seed) in seeds.iter().enumerate() {
            let query = first + column;
            let rest = queries.rest[query];
            let slot: &mut Option<(f32, usize, usize)> = &mut best[seed];
            let bounds = &mut scores[column * count..][..count];
            for (bound, rest_target) in bounds.iter_mut().zip(&targets.rest) {
                *bound += rest_target * rest;
            }
            let (blocks, tail) = bounds.as_chunks::<LANES>();
            for (block, bounds) in blocks.iter().map(|b| &b[..]).chain([tail]).enumerate() {
                let reach = slot.map_or(floor, |(score, _, _)| score) - SLACK;
                // Integer flags keep this loop vectorised.
                if bounds.iter().fold(0, |any, &b| any | u32::from(b > reach)) == 0 {
                    continue;
                }
                for (lane, _) in bounds.iter().enumerate().filter(|(_, &b)| b > reach) {
                    let target = block * LANES + lane;
                    let score = correlation(&targets.patches[target], &queries.patches[query]);
                    if score > slot.map_or(floor, |(score, _, _)| score) {
                        *slot = Some((score, target, query));
                    }
                }
            }
        }
    }
    Some(best)
}

/// An image computed row by row in parallel.
fn image_by_rows(w: u32, h: u32, row: impl Fn(usize, &mut [f32]) + Sync) -> GrayF {
    let mut out = GrayF::new(w, h);
    out.par_chunks_mut(w.max(1) as usize)
        .enumerate()
        .for_each(|(y, out)| row(y, out));
    out
}

fn gradient(gray: &image::GrayImage) -> GrayF {
    let (w, h) = gray.dimensions();
    let (last_x, last_y) = (w as usize - 1, h as usize - 1);
    let gradient = image_by_rows(w, h, |y, out| {
        let row = |y: usize| &gray.as_raw()[y * w as usize..][..w as usize];
        let (above, here, below) = (row(y.saturating_sub(1)), row(y), row((y + 1).min(last_y)));
        for (x, out) in out.iter_mut().enumerate() {
            let (x0, x1) = (x.saturating_sub(1), (x + 1).min(last_x));
            let p = |row: &[u8], x: usize| i32::from(row[x]);
            // Exact in integers and in f32.
            let dx = p(above, x1) - p(above, x0) + 2 * (p(here, x1) - p(here, x0)) + p(below, x1)
                - p(below, x0);
            let dy = p(below, x0) - p(above, x0) + 2 * (p(below, x) - p(above, x)) + p(below, x1)
                - p(above, x1);
            *out = (dx as f32).hypot(dy as f32);
        }
    });
    // The floating image blur clamps its samples to [0, 1]. Keep the
    // gradient magnitudes in code-value units through this small filter.
    let blur = |a: f32, b: f32, c: f32| 0.21 * a + 0.58 * b + 0.21 * c;
    let horizontal = image_by_rows(w, h, |y, out| {
        let row = &gradient.as_raw()[y * w as usize..][..w as usize];
        for (x, out) in out.iter_mut().enumerate() {
            *out = blur(row[x.saturating_sub(1)], row[x], row[(x + 1).min(last_x)]);
        }
    });
    image_by_rows(w, h, |y, out| {
        let row = |y: usize| &horizontal.as_raw()[y * w as usize..][..w as usize];
        let (above, here, below) = (row(y.saturating_sub(1)), row(y), row((y + 1).min(last_y)));
        for (((out, a), b), c) in out.iter_mut().zip(above).zip(here).zip(below) {
            *out = blur(*a, *b, *c);
        }
    })
}

impl PatchImage {
    pub(super) fn new(image: &DynamicImage) -> Self {
        // `DynamicImage::resize` semantics through the bit-identical parallel
        // resampler.
        use super::fast_resize::{resize, Filter};
        let detail = recovery_luma(&resize(image, REFINE_SIZE, REFINE_SIZE, Filter::Triangle));
        let coarse = resize(
            &DynamicImage::ImageLuma8(detail.clone()),
            COARSE_SIZE,
            COARSE_SIZE,
            Filter::Triangle,
        )
        .into_luma8();
        let (w, h) = coarse.dimensions();
        let detail = gradient(&detail);
        let coarse = gradient(&coarse);
        let targets = grid(w, h, 16, SEARCH_STEP);
        let offsets = patch_offsets(1.0, 0.0);
        let target_patches = targets
            .iter()
            .map(|&center| descriptor(&coarse, center, &offsets).0)
            .collect();
        let seeds = grid(w, h, 30, 20);
        let mut query_seeds = Vec::new();
        let mut query_patches = Vec::new();
        for scale in [0.85, 0.925, 1.0, 1.075, 1.15] {
            for angle in [-12.0, 0.0, 12.0] {
                let offsets = patch_offsets(scale, angle);
                for (i, &center) in seeds.iter().enumerate() {
                    let (patch, contrast) = descriptor(&coarse, center, &offsets);
                    if contrast >= 10.0 {
                        query_seeds.push(i);
                        query_patches.push(patch);
                    }
                }
            }
        }
        Self {
            dimensions: (image.width(), image.height()),
            seeds,
            query_seeds,
            query_patches: PatchSet::new(query_patches),
            coarse,
            detail,
            target_patches: PatchSet::new(target_patches),
            targets,
        }
    }
}

fn grid(w: u32, h: u32, margin: u32, stride: u32) -> Vec<Pixel> {
    (margin..h.saturating_sub(margin))
        .step_by(stride as usize)
        .flat_map(|y| {
            (margin..w.saturating_sub(margin))
                .step_by(stride as usize)
                .map(move |x| [x as f32, y as f32])
        })
        .collect()
}

fn patch_offsets(scale: f32, angle_degrees: f32) -> [Pixel; PATCH_AREA] {
    let (s, c) = angle_degrees.to_radians().sin_cos();
    std::array::from_fn(|i| {
        let x = ((i % PATCH) as f32 / (PATCH - 1) as f32 - 0.5) * 28.0 * scale;
        let y = ((i / PATCH) as f32 / (PATCH - 1) as f32 - 0.5) * 28.0 * scale;
        [c * x - s * y, s * x + c * y]
    })
}

fn sample(image: &GrayF, x: f32, y: f32) -> f32 {
    let (w, h) = image.dimensions();
    let x = x.clamp(0.0, w.saturating_sub(1) as f32);
    let y = y.clamp(0.0, h.saturating_sub(1) as f32);
    let (ix, iy) = (x as u32, y as u32);
    let (fx, fy) = (x - ix as f32, y - iy as f32);
    let right = (ix + 1).min(w - 1);
    let down = (iy + 1).min(h - 1);
    let a = image[(ix, iy)][0] * (1.0 - fx) + image[(right, iy)][0] * fx;
    let b = image[(ix, down)][0] * (1.0 - fx) + image[(right, down)][0] * fx;
    a * (1.0 - fy) + b * fy
}

fn descriptor(
    image: &GrayF,
    center: Pixel,
    offsets: &[Pixel; PATCH_AREA],
) -> ([f32; PATCH_AREA], f32) {
    let mut patch = offsets.map(|[dx, dy]| sample(image, center[0] + dx, center[1] + dy));
    let mean = patch.iter().sum::<f32>() / PATCH_AREA as f32;
    let mut energy = 0.0;
    for value in &mut patch {
        *value -= mean;
        energy += *value * *value;
    }
    let norm = energy.sqrt();
    let scale = norm.max(1e-6).recip();
    for value in &mut patch {
        *value *= scale;
    }
    (patch, norm / (PATCH_AREA as f32).sqrt())
}

fn keypoint(id: u32, point: Pixel) -> KeypointDescriptor {
    KeypointDescriptor {
        keypoint: Keypoint {
            id,
            x: point[0],
            y: point[1],
            scale: 1.0,
            orientation: None,
            pyramid_level: 0,
            response: 1.0,
        },
        descriptor: Descriptor::Float(Vec::new()),
    }
}

fn coarse_transform(
    a: &PatchImage,
    b: &PatchImage,
    needed: &dyn Fn() -> bool,
) -> Option<(Matrix3<f32>, Vec<Pixel>)> {
    let seeds = &a.seeds;
    if seeds.len() < 12 || b.targets.is_empty() {
        return None;
    }
    let best = best_targets(
        &a.query_patches,
        &a.query_seeds,
        seeds.len(),
        &b.target_patches,
        0.62,
        needed,
    )?;

    let offsets = patch_offsets(1.0, 0.0);
    let mut from = Vec::new();
    let mut to = Vec::new();
    let mut matches = Vec::new();
    for (&origin, best) in seeds.iter().zip(best) {
        let Some((score, target, query)) = best else {
            continue;
        };
        let (center, patch) = (b.targets[target], &a.query_patches.patches[query]);
        let mut best = (score, center);
        for dy in -2..=2 {
            for dx in -2..=2 {
                let target = [center[0] + dx as f32, center[1] + dy as f32];
                let (candidate, _) = descriptor(&b.coarse, target, &offsets);
                let score = patch.iter().zip(candidate).map(|(x, y)| *x * y).sum();
                if score > best.0 {
                    best = (score, target);
                }
            }
        }
        let id = from.len() as u32;
        from.push(keypoint(id, origin));
        to.push(keypoint(id, best.1));
        matches.push(KeypointMatch {
            idx_i: id,
            idx_j: id,
            distance: 1.0 - best.0,
            is_inlier: false,
            reprojection_error_px: 0.0,
        });
    }

    let detection = |image_idx, image: &GrayF, keypoints| DetectionResult {
        image_idx,
        dimensions: image.dimensions(),
        keypoints,
        quality: Default::default(),
        pyramid_scales: Vec::new(),
        detection_ms: 0.0,
    };
    let from = detection(0, &a.coarse, from);
    let to = detection(1, &b.coarse, to);
    let matcher = RobustMatcher::new(RansacConfig {
        max_iterations: 5000,
        inlier_threshold_px: 3.4,
        min_inlier_ratio: 0.1,
        min_inliers: 12,
        confidence: 0.999,
        ..Default::default()
    });
    let fit = matcher
        .finalize_matches(
            matches,
            &from,
            &to,
            ImagePair::new(0, 1),
            false,
            std::time::Instant::now(),
        )
        .ok()?;
    if !fit.is_valid() {
        return None;
    }
    let GeometricTransform::Homography(matrix) = fit.transform? else {
        return None;
    };
    let xform = Matrix3::from_row_slice(&matrix);
    let up = |im: &PatchImage| {
        Matrix3::from_diagonal(&Vector3::new(
            im.detail.width() as f32 / im.coarse.width() as f32,
            im.detail.height() as f32 / im.coarse.height() as f32,
            1.0,
        ))
    };
    let anchors = fit
        .inlier_matches
        .iter()
        .map(|m| {
            let k = from.keypoints[m.idx_i as usize].keypoint;
            let p = up(a) * Vector3::new(k.x, k.y, 1.0);
            [p.x, p.y]
        })
        .collect();
    Some((up(b) * xform * up(a).try_inverse()?, anchors))
}

fn transform(h: &Matrix3<f32>, x: f32, y: f32) -> Pixel {
    let p = h * Vector3::new(x, y, 1.0);
    [p.x / p.z, p.y / p.z]
}

/// Side of the subpixel search window and its middle.
const WINDOW: usize = 35;
const CENTER: usize = WINDOW / 2;

/// Correlation of `template` with the patch at every integer shift of `p`
/// inside the window: `descriptor(image, shifted, offsets)` dotted with the
/// template, bit for bit. Unrotated offsets separate into columns and rows,
/// so the horizontal interpolation is shared by the shifts, and the shifts of
/// one window row run side by side.
fn window_scores(
    image: &GrayF,
    p: Pixel,
    template: &[f32; PATCH_AREA],
    offsets: &[Pixel; PATCH_AREA],
) -> [[f32; WINDOW]; WINDOW] {
    let (w, h) = image.dimensions();
    let axis = |at: f32, size: u32| {
        let at = at.clamp(0.0, size.saturating_sub(1) as f32);
        let i = at as u32;
        (i as usize, (i + 1).min(size - 1) as usize, at - i as f32)
    };
    let shifted = |p: f32, i: usize| p + i as f32 - CENTER as f32;
    // Source columns and rows for each patch column (row) and shift.
    let columns: [[(usize, usize, f32); WINDOW]; PATCH] =
        std::array::from_fn(|k| std::array::from_fn(|i| axis(shifted(p[0], i) + offsets[k][0], w)));
    let row_at = |k: usize, j: usize| axis(shifted(p[1], j) + offsets[k * PATCH][1], h);
    let first = row_at(0, 0).0;
    let last = row_at(PATCH - 1, WINDOW - 1).1;
    let lines: Vec<[[f32; WINDOW]; PATCH]> = (first..=last)
        .map(|y| {
            let line = &image.as_raw()[y * w as usize..][..w as usize];
            columns.map(|shifts| {
                shifts.map(|(left, right, fx)| line[left] * (1.0 - fx) + line[right] * fx)
            })
        })
        .collect();
    std::array::from_fn(|j| {
        let mut patches = [[0.0f32; WINDOW]; PATCH_AREA];
        let mut mean = [0.0f32; WINDOW];
        for (k, rows) in patches.as_chunks_mut::<PATCH>().0.iter_mut().enumerate() {
            let (top, bottom, fy) = row_at(k, j);
            for ((out, a), b) in rows
                .iter_mut()
                .zip(&lines[top - first])
                .zip(&lines[bottom - first])
            {
                for i in 0..WINDOW {
                    out[i] = a[i] * (1.0 - fy) + b[i] * fy;
                    mean[i] += out[i];
                }
            }
        }
        let mean = mean.map(|sum| sum / PATCH_AREA as f32);
        let mut energy = [0.0f32; WINDOW];
        for values in &mut patches {
            for i in 0..WINDOW {
                values[i] -= mean[i];
                energy[i] += values[i] * values[i];
            }
        }
        let scale = energy.map(|energy| energy.sqrt().max(1e-6).recip());
        let mut scores = [0.0f32; WINDOW];
        for (values, t) in patches.iter().zip(template) {
            for i in 0..WINDOW {
                scores[i] += *t * (values[i] * scale[i]);
            }
        }
        scores
    })
}

fn refine(
    a: &PatchImage,
    b: &PatchImage,
    h: &Matrix3<f32>,
    anchors: &[Pixel],
) -> Vec<(Pixel, Pixel)> {
    let (w, height) = a.detail.dimensions();
    let warped = GrayF::from_fn(w, height, |x, y| {
        let [u, v] = transform(h, x as f32, y as f32);
        Luma([
            if u >= 0.0
                && v >= 0.0
                && u < b.detail.width() as f32 - 1.0
                && v < b.detail.height() as f32 - 1.0
            {
                sample(&b.detail, u, v)
            } else {
                f32::NAN
            },
        ])
    });

    let offsets = patch_offsets(0.93, 0.0);
    let mut pairs = Vec::new();
    for p in grid(w, height, 45, 37) {
        if !anchors
            .iter()
            .any(|q| (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) < 90.0f32.powi(2))
        {
            continue;
        }
        let (template, contrast) = descriptor(&a.detail, p, &offsets);
        if contrast < 10.0 {
            continue;
        }
        let scores = window_scores(&warped, p, &template, &offsets);
        let mut best = (0.71f32, 0usize, 0usize);
        for (j, row) in scores.iter().enumerate() {
            for (i, &score) in row.iter().enumerate() {
                if score > best.0 {
                    best = (score, i, j);
                }
            }
        }
        let (value, x, y) = best;
        if x == 0 || y == 0 || x + 1 == WINDOW || y + 1 == WINDOW {
            continue;
        }
        let peak = |left: f32, right: f32| {
            let den = 2.0 * (left - 2.0 * value + right);
            if den < 0.0 {
                ((left - right) / den).clamp(-0.6, 0.6)
            } else {
                0.0
            }
        };
        let q = transform(
            h,
            p[0] + x as f32 - CENTER as f32 + peak(scores[y][x - 1], scores[y][x + 1]),
            p[1] + y as f32 - CENTER as f32 + peak(scores[y - 1][x], scores[y + 1][x]),
        );
        let full = |p: Pixel, im: &PatchImage| {
            [
                p[0] * im.dimensions.0 as f32 / im.detail.width() as f32,
                p[1] * im.dimensions.1 as f32 / im.detail.height() as f32,
            ]
        };
        pairs.push((full(p, a), full(q, b)));
    }
    pairs
}

/// Verified tie points between two images. Gives up with `None` once `needed`
/// turns false.
pub(super) fn patch_ties(
    a: &PatchImage,
    b: &PatchImage,
    focal_a: f64,
    focal_b: f64,
    needed: &dyn Fn() -> bool,
) -> Option<Vec<(KeypointDescriptor, KeypointDescriptor)>> {
    let (model, anchors) = coarse_transform(a, b, needed)?;
    if !needed() {
        return None;
    }
    let ties = refine(a, b, &model, &anchors);
    if ties.len() < 12 {
        return None;
    }
    let (a_keys, b_keys): (Vec<_>, Vec<_>) = ties
        .iter()
        .enumerate()
        .map(|(i, &(p, q))| (keypoint(i as u32, p), keypoint(i as u32, q)))
        .unzip();
    let points: Vec<_> = (0..ties.len() as u32)
        .map(|idx| PutativeMatch {
            idx_i: idx,
            idx_j: idx,
            distance: 0.0,
        })
        .collect();
    let cfg = RecoveryConfig {
        rotation_iterations: 5000,
        rotation_inlier_px: 8.0,
        min_rotation_consensus: 8,
        early_exit_consensus: usize::MAX,
        ..Default::default()
    };
    let rotation = search_relative_rotation(
        &a_keys,
        &b_keys,
        a.dimensions,
        b.dimensions,
        &points,
        focal_a,
        focal_b,
        &cfg,
        42,
    )?;
    let good = rotation.consensus;
    // A tiny patch of repeated texture or essentially collinear samples can
    // verify a false bridge. Demand useful two-dimensional support on both
    // sides as well as the shared rotation.
    let spreads = |keys: &[KeypointDescriptor], (w, h): (u32, u32)| {
        let [mut x0, mut y0, mut x1, mut y1] = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &i in &good {
            let k = keys[i].keypoint;
            x0 = x0.min(k.x);
            y0 = y0.min(k.y);
            x1 = x1.max(k.x);
            y1 = y1.max(k.y);
        }
        let x = (x1 - x0) / w as f32;
        let y = (y1 - y0) / h as f32;
        x.min(y) >= 0.025 && x.max(y) >= 0.18
    };
    if !spreads(&a_keys, a.dimensions) || !spreads(&b_keys, b.dimensions) {
        return None;
    }
    Some(
        good.into_iter()
            .map(|i| (a_keys[i].clone(), b_keys[i].clone()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::features::DeterministicRng;

    /// Blobs with noise, like the gradient images the search runs on.
    fn texture(w: u32, h: u32, seed: u64) -> GrayF {
        let mut rng = DeterministicRng::new(seed);
        GrayF::from_fn(w, h, |x, y| {
            let (x, y) = (x as f32, y as f32);
            let wave = (x / 7.0 + seed as f32).sin() * (y / 9.0).cos() + (x * y / 300.0).sin();
            Luma([60.0 + 40.0 * wave + 12.0 * rng.next_f32()])
        })
    }

    #[test]
    fn window_scores_equal_the_descriptor_correlation() {
        let image = texture(130, 110, 1);
        let offsets = patch_offsets(0.93, 0.0);
        let (template, _) = descriptor(&texture(130, 110, 2), [60.0, 50.0], &offsets);
        // The second window reaches past the image.
        for p in [[64.0, 55.0], [21.0, 95.0]] {
            let scores = window_scores(&image, p, &template, &offsets);
            for (j, row) in scores.iter().enumerate() {
                for (i, &score) in row.iter().enumerate() {
                    let at = [
                        p[0] + i as f32 - CENTER as f32,
                        p[1] + j as f32 - CENTER as f32,
                    ];
                    let (patch, _) = descriptor(&image, at, &offsets);
                    let expected: f32 = template.iter().zip(patch).map(|(a, b)| *a * b).sum();
                    assert_eq!(score, expected, "shift {i},{j} at {p:?}");
                }
            }
        }
        // Uncovered samples poison every shift that touches them.
        let mut holed = image;
        holed.put_pixel(64, 55, Luma([f32::NAN]));
        let scores = window_scores(&holed, [64.0, 55.0], &template, &offsets);
        assert!(scores[CENTER][CENTER].is_nan());
    }

    #[test]
    fn the_bounded_search_finds_what_an_exhaustive_one_does() {
        let image = texture(150, 120, 4);
        let patches = |image: &GrayF, step: u32, scale: f32| -> Vec<[f32; PATCH_AREA]> {
            let offsets = patch_offsets(scale, 0.0);
            grid(image.width(), image.height(), 16, step)
                .into_iter()
                .map(|center| descriptor(image, center, &offsets).0)
                .collect()
        };
        let mut targets = patches(&image, 3, 1.0);
        // Ties and a flat patch.
        targets.push(targets[40]);
        targets.push([0.0; PATCH_AREA]);
        let mut queries = patches(&image, 17, 1.075);
        queries.push(targets[40]);
        queries.extend(patches(&texture(150, 120, 5), 17, 1.0));
        let seeds: Vec<usize> = (0..queries.len()).map(|i| i % 23).collect();
        let (queries, targets) = (PatchSet::new(queries), PatchSet::new(targets));
        for floor in [0.0, 0.62, 0.999] {
            let found = best_targets(&queries, &seeds, 23, &targets, floor, &|| true).unwrap();
            let mut expected = vec![None; 23];
            for (q, &seed) in seeds.iter().enumerate() {
                for (t, target) in targets.patches.iter().enumerate() {
                    let score = correlation(target, &queries.patches[q]);
                    if score > expected[seed].map_or(floor, |(score, _, _)| score) {
                        expected[seed] = Some((score, t, q));
                    }
                }
            }
            assert_eq!(found, expected, "floor {floor}");
        }
        assert!(best_targets(&queries, &seeds, 23, &targets, 0.62, &|| false).is_none());
    }

    #[test]
    fn low_frequency_basis_is_orthonormal_and_blind_to_brightness() {
        let basis = low_frequency_basis();
        let gram = &basis * basis.transpose();
        assert!((gram - DMatrix::identity(LOW, LOW)).amax() < 1e-5);
        assert!((basis * DMatrix::from_element(PATCH_AREA, 1, 1.0)).amax() < 1e-5);
    }
}
