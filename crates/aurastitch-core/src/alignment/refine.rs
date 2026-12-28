//! Global panorama refinement after the closed-form placement.
//!
//! The V1 solver (`ba::solve_observations_v1`) chains per-pair Kabsch
//! rotations along a maximum spanning tree at one swept focal length: every
//! pair off the tree, and every loop, is left out of the solution. This module
//! refines that seed jointly over ALL control points with a robust
//! Levenberg–Marquardt solve (Brown & Lowe style panorama bundle adjustment):
//!
//! - one rotation per image (the root stays fixed as the gauge),
//! - one shared focal length (multiplicative update),
//! - optionally the shared radial distortion `k1`, `k2` of the pinhole+radtan
//!   model the renderer already applies (`lens::project_bearing_to_pixel`), so
//!   the solved lens is used verbatim downstream.
//!
//! Residuals are symmetric pixel transfer errors (image i's point carried
//! into image j and back) with a Huber loss, so the few outliers per-pair
//! verification lets through are down-weighted instead of steering the solve.
//! The damping follows the usual Marquardt scheme (`λ₀ = 1e-3 · max diag`,
//! ×10 on rejection). Everything is summed sequentially in observation
//! order, so the result is deterministic.

use crate::lens::{LensModelKind, LensParams};
use crate::types::Observation;
use nalgebra::{DMatrix, DVector, Matrix3, Vector3};

/// What the refinement may change besides the rotations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefineConfig {
    pub max_iterations: usize,
    /// Huber threshold on the 2D residual norm (pixels).
    pub huber_px: f64,
    pub refine_focal: bool,
    /// 0 = none, 1 = k1, 2 = k1 + k2.
    pub radial_terms: usize,
    /// Standard deviation of the zero-mean prior on each radial term,
    /// expressed as the relative radial displacement it causes at the frame
    /// corner (`k1·rc²`, `k2·rc⁴` with `rc` the corner radius in normalized
    /// coordinates): narrow lenses barely constrain `k2`, and a prior in
    /// these units keeps it from absorbing focal error there.
    pub radial_prior_sigma: f64,
    /// Standard deviation of the prior on `ln f` around the seed focal, as a
    /// per-residual penalty (`0.5·(Δ ln f/σ)²` px² for every residual, so it
    /// keeps its weight as observations grow). Narrow single-row sets barely
    /// constrain the focal: without it the solve slid 17–19% along a flat
    /// valley on two tele sets, away from both the
    /// reference solution and EXIF; at 0.1 their pose error fell from
    /// 2.7°/1.8° to 0.3°/0.6° (σ 0.05 and 0.2 measured within noise of 0.1). `0`
    /// disables it.
    pub focal_prior_sigma: f64,
}

impl Default for RefineConfig {
    fn default() -> Self {
        Self {
            max_iterations: 60,
            huber_px: 3.0,
            refine_focal: true,
            radial_terms: 2,
            radial_prior_sigma: 0.05,
            focal_prior_sigma: 0.1,
        }
    }
}

/// Relative mean-error gain a further radial term must buy to be kept.
const RADIAL_TERM_GAIN: f64 = 0.03;

/// Refines a rotation-only pinhole solution in place: every rotation, the
/// shared focal (read from the first camera) and up to the radial terms
/// [`radial_terms_for`] and `max_radial_terms` (lens locks) allow, keeping
/// the fewest that fit within 3% of the best. Shared by the core alignment pipeline
/// (`InitialPlacement`) and the project pipeline's focal-sweep re-solve, so
/// a render-time re-solve lands where `align` did (ADR-0049).
///
/// Cameras whose lens already carries distortion, an off-centre principal
/// point or a non-pinhole model (calibrated or profiled lenses) are left
/// untouched, as is a result whose mean transfer error would grow by more
/// than 10% (Huber IRLS may trade a little mean error for a better inlier
/// fit, but must never push a set across the success gate). Returns whether
/// the refinement was applied.
pub fn refine_solution(
    sizes: &[(u32, u32)],
    obs: &[Observation],
    cameras: &mut [crate::types::CameraPose],
    mean_error_px: &mut f64,
    max_radial_terms: usize,
) -> bool {
    let plain = cameras.iter().zip(sizes).all(|(c, &(w, h))| {
        c.lens.as_ref().is_none_or(|l| {
            l.kind == LensModelKind::PinholeRadtan
                && [l.k1, l.k2, l.k3, l.p1, l.p2].iter().all(|k| *k == 0.0)
                && (l.cx - (w as f64 - 1.0) * 0.5).abs() <= 0.5
                && (l.cy - (h as f64 - 1.0) * 0.5).abs() <= 0.5
                && (l.fx - c.focal_length_px).abs() <= 1e-6 * c.focal_length_px
                && (l.fy - l.fx).abs() <= 1e-6 * l.fx
        })
    });
    let Some(focal) = cameras.first().map(|c| c.focal_length_px) else {
        return false;
    };
    if !plain
        || cameras.len() != sizes.len()
        || cameras
            .iter()
            .any(|c| c.focal_length_px != focal || c.translation.is_some())
    {
        return false;
    }
    let pairs: std::collections::BTreeSet<(u32, u32)> = obs
        .iter()
        .map(|o| (o.image_i.min(o.image_j), o.image_i.max(o.image_j)))
        .collect();
    let cfg = RefineConfig {
        radial_terms: radial_terms_for(obs.len(), pairs.len()).min(max_radial_terms),
        ..RefineConfig::default()
    };
    let rotations: Vec<_> = cameras
        .iter()
        .map(|c| crate::ba::rotation_array_to_matrix(&c.rotation))
        .collect();
    // Parsimonious radial model: fit every order up to the allowed one and
    // keep the lowest whose mean error is within RADIAL_TERM_GAIN of the
    // best. A term that buys under 3% soaks up model error (rolling shutter,
    // parallax) instead of lens shape, and a spurious k2 bends the frame
    // footprints enough to change the framing.
    let fits: Vec<Option<RefineOutput>> = {
        use rayon::prelude::*;
        (0..=cfg.radial_terms)
            .into_par_iter()
            .map(|radial_terms| {
                refine_panorama(
                    sizes,
                    obs,
                    &rotations,
                    focal,
                    0,
                    RefineConfig {
                        radial_terms,
                        ..cfg
                    },
                )
            })
            .collect()
    };
    let Some(best_error) = fits
        .iter()
        .flatten()
        .map(|f| f.mean_error_px)
        .filter(|e| e.is_finite())
        .min_by(f64::total_cmp)
    else {
        return false;
    };
    let Some((radial_terms, refined)) = fits
        .into_iter()
        .enumerate()
        .filter_map(|(t, f)| f.map(|f| (t, f)))
        .find(|(_, f)| f.mean_error_px <= best_error * (1.0 + RADIAL_TERM_GAIN))
    else {
        return false;
    };
    let before = *mean_error_px;
    if !(refined.mean_error_px.is_finite() && refined.mean_error_px <= before * 1.1) {
        tracing::info!(
            "global refine rejected: {:.3}px vs sweep {:.3}px",
            refined.mean_error_px,
            before
        );
        return false;
    }
    tracing::info!(
        "global refine: {:.3}px -> {:.3}px, focal {:.1} -> {:.1}px, k1 {:.4} k2 {:.4} ({} radial terms, {} iterations)",
        before,
        refined.mean_error_px,
        focal,
        refined.focal_px,
        refined.k1,
        refined.k2,
        radial_terms,
        refined.iterations
    );
    for (cam, (rot, &size)) in cameras.iter_mut().zip(refined.rotations.iter().zip(sizes)) {
        cam.rotation = [
            [rot[(0, 0)], rot[(0, 1)], rot[(0, 2)]],
            [rot[(1, 0)], rot[(1, 1)], rot[(1, 2)]],
            [rot[(2, 0)], rot[(2, 1)], rot[(2, 2)]],
        ];
        cam.focal_length_px = refined.focal_px;
        cam.lens = match (refined.lens_for(size), cam.lens) {
            (Some(lens), _) => Some(lens),
            // Keep an attached (undistorted) lens in step with the focal:
            // bearing solvers read fx/fy when a lens is present.
            (None, Some(mut lens)) => {
                lens.fx = refined.focal_px;
                lens.fy = refined.focal_px;
                Some(lens)
            }
            (None, None) => None,
        };
    }
    *mean_error_px = refined.mean_error_px;
    true
}

/// Radial terms the data can support: none for a handful of observations,
/// `k1` alone for one or two pairs or under 150 points (Malaga's single
/// pair fits a spurious `k2` that its cross-check rejects), `k1 + k2`
/// otherwise (VV-013's 295 points over five pairs still gain from `k2`).
pub fn radial_terms_for(observations: usize, pairs: usize) -> usize {
    if observations < 30 {
        0
    } else if pairs < 3 || observations < 150 {
        1
    } else {
        2
    }
}

/// Refined geometry.
#[derive(Debug, Clone)]
pub struct RefineOutput {
    pub rotations: Vec<Matrix3<f64>>,
    pub focal_px: f64,
    pub k1: f64,
    pub k2: f64,
    /// Mean one-directional transfer error (i → j) over all observations, the
    /// same metric `ba::solve_observations_v1` reports.
    pub mean_error_px: f64,
    pub iterations: usize,
}

impl RefineOutput {
    /// The per-image lens, `None` when no distortion was solved (pinhole).
    ///
    /// Distortion under one part in a million at the frame corner counts as
    /// none: on data that cannot observe it (two identical frames) the prior
    /// leaves a vanishing residue, and a pinhole pose keeps `lens: None`.
    pub fn lens_for(&self, size: (u32, u32)) -> Option<LensParams> {
        let rc2 = ((size.0 as f64 * 0.5).powi(2) + (size.1 as f64 * 0.5).powi(2))
            / (self.focal_px * self.focal_px);
        let visible = (self.k1 * rc2).abs() > 1e-6 || (self.k2 * rc2 * rc2).abs() > 1e-6;
        visible.then(|| lens(self.focal_px, self.k1, self.k2, size))
    }
}

fn lens(f: f64, k1: f64, k2: f64, (w, h): (u32, u32)) -> LensParams {
    LensParams {
        fx: f,
        fy: f,
        cx: (w as f64 - 1.0) * 0.5,
        cy: (h as f64 - 1.0) * 0.5,
        k1,
        k2,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        kind: LensModelKind::PinholeRadtan,
        fisheye: Default::default(),
    }
}

#[derive(Clone, Copy)]
struct Intrinsics {
    f: f64,
    k1: f64,
    k2: f64,
}

/// Pixel → unit bearing (solver world frame, y-up), as `ba` computes it.
fn bearing(intr: Intrinsics, size: (u32, u32), p: [f64; 2]) -> Option<Vector3<f64>> {
    if intr.k1 == 0.0 && intr.k2 == 0.0 {
        let cx = (size.0 as f64 - 1.0) * 0.5;
        let cy = (size.1 as f64 - 1.0) * 0.5;
        return Some(Vector3::new((p[0] - cx) / intr.f, (cy - p[1]) / intr.f, 1.0).normalize());
    }
    crate::lens::bearing_from_pixel_yup(&lens(intr.f, intr.k1, intr.k2, size), p[0], p[1])
        .map(|b| b.normalize())
}

/// Camera-frame direction (y-up) → pixel, with the analytic 2×3 Jacobian.
fn project(
    intr: Intrinsics,
    size: (u32, u32),
    x: Vector3<f64>,
) -> Option<([f64; 2], [[f64; 3]; 2])> {
    if x.z <= 1e-9 {
        return None;
    }
    let (u, v) = if intr.k1 == 0.0 && intr.k2 == 0.0 {
        let cx = (size.0 as f64 - 1.0) * 0.5;
        let cy = (size.1 as f64 - 1.0) * 0.5;
        (cx + intr.f * x.x / x.z, cy - intr.f * x.y / x.z)
    } else {
        crate::lens::bearing_to_pixel_yup(&lens(intr.f, intr.k1, intr.k2, size), x)?
    };
    // y-down normalized coordinates the lens sees.
    let (xn, yn) = (x.x / x.z, -x.y / x.z);
    let r2 = xn * xn + yn * yn;
    let d = 1.0 + intr.k1 * r2 + intr.k2 * r2 * r2;
    let dp = intr.k1 + 2.0 * intr.k2 * r2;
    let a11 = d + 2.0 * xn * xn * dp;
    let a12 = 2.0 * xn * yn * dp;
    let a22 = d + 2.0 * yn * yn * dp;
    // d(xn, yn)/dX
    let iz = 1.0 / x.z;
    let dxn = [iz, 0.0, -x.x * iz * iz];
    let dyn_ = [0.0, -iz, x.y * iz * iz];
    let f = intr.f;
    let mut jac = [[0.0; 3]; 2];
    for c in 0..3 {
        jac[0][c] = f * (a11 * dxn[c] + a12 * dyn_[c]);
        jac[1][c] = f * (a12 * dxn[c] + a22 * dyn_[c]);
    }
    Some(([u, v], jac))
}

fn skew(v: &Vector3<f64>) -> Matrix3<f64> {
    Matrix3::new(0.0, -v.z, v.y, v.z, 0.0, -v.x, -v.y, v.x, 0.0)
}

fn exp_so3(w: &Vector3<f64>) -> Matrix3<f64> {
    let theta = w.norm();
    let k = skew(w);
    if theta < 1e-12 {
        return Matrix3::identity() + k;
    }
    let a = theta.sin() / theta;
    let b = (1.0 - theta.cos()) / (theta * theta);
    Matrix3::identity() + k * a + k * k * b
}

/// Huber weight and cost for a residual norm.
fn huber(e: f64, delta: f64) -> (f64, f64) {
    if e <= delta {
        (1.0, 0.5 * e * e)
    } else {
        (delta / e, delta * (e - 0.5 * delta))
    }
}

struct Problem<'a> {
    sizes: &'a [(u32, u32)],
    obs: &'a [Observation],
    root: usize,
    cfg: RefineConfig,
    /// Rotation parameter block start per image (`None` for the root).
    rot_index: Vec<Option<usize>>,
    n_rot: usize,
    n_intr: usize,
    /// Squared frame-corner radius in normalized coordinates at the seed
    /// focal: the radial parameters are solved as `k1·rc²` and `k2·rc⁴`.
    rc2: f64,
    /// `ln` of the seed focal (centre of the focal prior).
    ln_f0: f64,
}

impl Problem<'_> {
    fn intrinsics_params(&self, intr: Intrinsics) -> Vec<f64> {
        let mut v = Vec::new();
        if self.cfg.refine_focal {
            v.push(intr.f.ln());
        }
        if self.cfg.radial_terms >= 1 {
            v.push(intr.k1 * self.rc2);
        }
        if self.cfg.radial_terms >= 2 {
            v.push(intr.k2 * self.rc2 * self.rc2);
        }
        v
    }

    fn with_intrinsics(&self, mut intr: Intrinsics, params: &[f64]) -> Intrinsics {
        let mut it = params.iter();
        if self.cfg.refine_focal {
            intr.f = it.next().unwrap().exp();
        }
        if self.cfg.radial_terms >= 1 {
            intr.k1 = *it.next().unwrap() / self.rc2;
        }
        if self.cfg.radial_terms >= 2 {
            intr.k2 = *it.next().unwrap() / (self.rc2 * self.rc2);
        }
        intr
    }

    fn bearings(&self, intr: Intrinsics) -> Vec<[Option<Vector3<f64>>; 2]> {
        self.obs
            .iter()
            .map(|o| {
                [
                    bearing(intr, self.sizes[o.image_i as usize], o.point_i),
                    bearing(intr, self.sizes[o.image_j as usize], o.point_j),
                ]
            })
            .collect()
    }

    /// Residuals in observation order: (i → j) then (j → i), 2 components
    /// each; `None` where a transfer does not project.
    fn residuals(
        &self,
        rots: &[Matrix3<f64>],
        intr: Intrinsics,
        bearings: &[[Option<Vector3<f64>>; 2]],
    ) -> Vec<Option<[f64; 2]>> {
        let mut out = Vec::with_capacity(self.obs.len() * 2);
        for (o, b) in self.obs.iter().zip(bearings) {
            let (i, j) = (o.image_i as usize, o.image_j as usize);
            for (a, c, ba, pc) in [(i, j, b[0], o.point_j), (j, i, b[1], o.point_i)] {
                out.push(ba.and_then(|ba| {
                    let x = rots[c].transpose() * (rots[a] * ba);
                    project(intr, self.sizes[c], x).map(|(p, _)| [p[0] - pc[0], p[1] - pc[1]])
                }));
            }
        }
        out
    }

    /// A transfer that does not project (behind the camera or outside the lens
    /// domain) counts as in [`mean_error`]: it must cost more than any outlier,
    /// or folding one away would look like progress.
    fn cost(&self, residuals: &[Option<[f64; 2]>], intr: Intrinsics) -> f64 {
        let mut c = 0.0;
        for r in residuals {
            let e = r.map_or(crate::ba::INVALID_REPROJECTION_ERROR_PX, |r| {
                (r[0] * r[0] + r[1] * r[1]).sqrt()
            });
            c += huber(e, self.cfg.huber_px).1;
        }
        c + self.prior_cost(intr)
    }

    fn prior_cost(&self, intr: Intrinsics) -> f64 {
        let s2 = self.cfg.radial_prior_sigma * self.cfg.radial_prior_sigma;
        let p = self.intrinsics_params(intr);
        let first_k = usize::from(self.cfg.refine_focal);
        let radial: f64 = p[first_k..].iter().map(|v| 0.5 * v * v / s2).sum();
        radial + self.focal_prior_weight() * 0.5 * (intr.f.ln() - self.ln_f0).powi(2)
    }

    /// Weight of the focal prior: one `1/σ²` per residual (two per
    /// observation), zero when the focal is fixed or the prior is off.
    fn focal_prior_weight(&self) -> f64 {
        let sigma = self.cfg.focal_prior_sigma;
        if !self.cfg.refine_focal || sigma <= 0.0 {
            return 0.0;
        }
        2.0 * self.obs.len() as f64 / (sigma * sigma)
    }

    /// Gauss-Newton normal equations at the current state.
    fn normal_equations(
        &self,
        rots: &[Matrix3<f64>],
        intr: Intrinsics,
        bearings: &[[Option<Vector3<f64>>; 2]],
        residuals: &[Option<[f64; 2]>],
    ) -> (DMatrix<f64>, DVector<f64>) {
        let n = self.n_rot + self.n_intr;
        let mut h = DMatrix::<f64>::zeros(n, n);
        let mut g = DVector::<f64>::zeros(n);

        // Intrinsic columns by forward differences over the whole residual
        // vector (they move every bearing and every projection).
        let base = self.intrinsics_params(intr);
        let mut intr_cols: Vec<Vec<Option<[f64; 2]>>> = Vec::with_capacity(self.n_intr);
        for k in 0..self.n_intr {
            let mut p = base.clone();
            let step = 1e-6;
            p[k] += step;
            let pi = self.with_intrinsics(intr, &p);
            let rb = self.residuals(rots, pi, &self.bearings(pi));
            intr_cols.push(
                rb.iter()
                    .zip(residuals)
                    .map(|(a, b)| match (a, b) {
                        (Some(a), Some(b)) => Some([(a[0] - b[0]) / step, (a[1] - b[1]) / step]),
                        _ => None,
                    })
                    .collect(),
            );
        }

        let mut row = 0usize;
        for (o, b) in self.obs.iter().zip(bearings) {
            let (i, j) = (o.image_i as usize, o.image_j as usize);
            for (a, c, ba) in [(i, j, b[0]), (j, i, b[1])] {
                let r_idx = row;
                row += 1;
                let (Some(ba), Some(r)) = (ba, residuals[r_idx]) else {
                    continue;
                };
                let world = rots[a] * ba;
                let x = rots[c].transpose() * world;
                let Some((_, jp)) = project(intr, self.sizes[c], x) else {
                    continue;
                };
                let e = (r[0] * r[0] + r[1] * r[1]).sqrt();
                let w = huber(e, self.cfg.huber_px).0;
                // d x / d δ_a = -R_cᵀ R_a [b_a]×, d x / d δ_c = [x]×
                let da = -(rots[c].transpose() * rots[a] * skew(&ba));
                let dc = skew(&x);
                // Sparse row: up to 6 rotation entries + intrinsics.
                let mut cols: Vec<(usize, [f64; 2])> = Vec::with_capacity(6 + self.n_intr);
                for (img, dx) in [(a, da), (c, dc)] {
                    if let Some(start) = self.rot_index[img] {
                        for k in 0..3 {
                            let col = [
                                jp[0][0] * dx[(0, k)]
                                    + jp[0][1] * dx[(1, k)]
                                    + jp[0][2] * dx[(2, k)],
                                jp[1][0] * dx[(0, k)]
                                    + jp[1][1] * dx[(1, k)]
                                    + jp[1][2] * dx[(2, k)],
                            ];
                            cols.push((start + k, col));
                        }
                    }
                }
                for (k, colv) in intr_cols.iter().enumerate() {
                    if let Some(d) = colv[r_idx] {
                        cols.push((self.n_rot + k, d));
                    }
                }
                for &(p, jpv) in &cols {
                    g[p] += w * (jpv[0] * r[0] + jpv[1] * r[1]);
                    for &(q, jqv) in &cols {
                        h[(p, q)] += w * (jpv[0] * jqv[0] + jpv[1] * jqv[1]);
                    }
                }
            }
        }

        // Focal prior on `ln f` (parameter 0 of the intrinsics block).
        let wf = self.focal_prior_weight();
        if wf > 0.0 {
            let idx = self.n_rot;
            h[(idx, idx)] += wf;
            g[idx] += wf * (intr.f.ln() - self.ln_f0);
        }
        // Radial priors (in the solved, corner-scaled units).
        let inv_s2 = 1.0 / (self.cfg.radial_prior_sigma * self.cfg.radial_prior_sigma);
        let first_k = usize::from(self.cfg.refine_focal);
        for (k, v) in base.iter().enumerate().skip(first_k) {
            let idx = self.n_rot + k;
            h[(idx, idx)] += inv_s2;
            g[idx] += inv_s2 * v;
        }
        (h, g)
    }

    fn apply_step(
        &self,
        rots: &[Matrix3<f64>],
        intr: Intrinsics,
        delta: &DVector<f64>,
    ) -> (Vec<Matrix3<f64>>, Intrinsics) {
        let new_rots = rots
            .iter()
            .enumerate()
            .map(|(img, r)| match self.rot_index[img] {
                Some(s) => r * exp_so3(&Vector3::new(delta[s], delta[s + 1], delta[s + 2])),
                None => *r,
            })
            .collect();
        let mut p = self.intrinsics_params(intr);
        for (k, v) in p.iter_mut().enumerate() {
            *v += delta[self.n_rot + k];
        }
        (new_rots, self.with_intrinsics(intr, &p))
    }
}

/// Mean one-directional transfer error, invalid transfers counted like
/// `ba::solve_observations_v1` does.
fn mean_error(
    sizes: &[(u32, u32)],
    obs: &[Observation],
    rots: &[Matrix3<f64>],
    intr: Intrinsics,
) -> f64 {
    if obs.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0;
    for o in obs {
        let (i, j) = (o.image_i as usize, o.image_j as usize);
        let e = bearing(intr, sizes[i], o.point_i)
            .and_then(|b| project(intr, sizes[j], rots[j].transpose() * (rots[i] * b)))
            .map_or(crate::ba::INVALID_REPROJECTION_ERROR_PX, |(p, _)| {
                ((p[0] - o.point_j[0]).powi(2) + (p[1] - o.point_j[1]).powi(2)).sqrt()
            });
        sum += e;
    }
    sum / obs.len() as f64
}

/// Refine `rotations` (world ← camera, y-up, as `ba` solves them) and the
/// shared focal length over all observations. Returns `None` when the
/// problem is degenerate (fewer than two images, no usable observation).
pub fn refine_panorama(
    sizes: &[(u32, u32)],
    obs: &[Observation],
    rotations: &[Matrix3<f64>],
    focal_px: f64,
    root: usize,
    cfg: RefineConfig,
) -> Option<RefineOutput> {
    let n = sizes.len();
    if n < 2 || rotations.len() != n || !(focal_px.is_finite() && focal_px > 0.0) {
        return None;
    }
    let obs: Vec<Observation> = obs
        .iter()
        .filter(|o| (o.image_i as usize) < n && (o.image_j as usize) < n && o.image_i != o.image_j)
        .cloned()
        .collect();
    if obs.is_empty() {
        return None;
    }
    let mut rot_index = vec![None; n];
    let mut next = 0;
    for (img, slot) in rot_index.iter_mut().enumerate() {
        if img != root {
            *slot = Some(next);
            next += 3;
        }
    }
    let n_intr = usize::from(cfg.refine_focal) + cfg.radial_terms.min(2);
    let rc2 = sizes
        .iter()
        .map(|&(w, h)| {
            let (hx, hy) = ((w as f64 - 1.0) * 0.5, (h as f64 - 1.0) * 0.5);
            (hx * hx + hy * hy) / (focal_px * focal_px)
        })
        .fold(0.0f64, f64::max)
        .max(1e-6);
    let problem = Problem {
        sizes,
        obs: &obs,
        root,
        cfg: RefineConfig {
            radial_terms: cfg.radial_terms.min(2),
            ..cfg
        },
        rot_index,
        n_rot: next,
        n_intr,
        rc2,
        ln_f0: focal_px.ln(),
    };
    let _ = problem.root;

    let mut rots = rotations.to_vec();
    let mut intr = Intrinsics {
        f: focal_px,
        k1: 0.0,
        k2: 0.0,
    };
    let mut bearings = problem.bearings(intr);
    let mut residuals = problem.residuals(&rots, intr, &bearings);
    let mut cost = problem.cost(&residuals, intr);
    let mut lambda: Option<f64> = None;
    let mut iterations = 0;
    for _ in 0..cfg.max_iterations {
        iterations += 1;
        let (h, g) = problem.normal_equations(&rots, intr, &bearings, &residuals);
        let max_diag = (0..h.nrows()).map(|k| h[(k, k)]).fold(0.0f64, f64::max);
        if max_diag <= 0.0 {
            break;
        }
        let mut lam = lambda.unwrap_or(1e-3 * max_diag.min(1e6));
        let mut improved = false;
        for _ in 0..10 {
            let mut a = h.clone();
            for k in 0..a.nrows() {
                a[(k, k)] += lam * h[(k, k)].max(1e-9);
            }
            let Some(chol) = a.cholesky() else {
                lam *= 10.0;
                continue;
            };
            let delta = chol.solve(&(-&g));
            let (cand_rots, cand_intr) = problem.apply_step(&rots, intr, &delta);
            if !(cand_intr.f.is_finite() && cand_intr.f > 0.0) {
                lam *= 10.0;
                continue;
            }
            let cand_bearings = problem.bearings(cand_intr);
            let cand_res = problem.residuals(&cand_rots, cand_intr, &cand_bearings);
            let cand_cost = problem.cost(&cand_res, cand_intr);
            if cand_cost < cost {
                let rel = (cost - cand_cost) / cost.max(1e-12);
                rots = cand_rots;
                intr = cand_intr;
                bearings = cand_bearings;
                residuals = cand_res;
                cost = cand_cost;
                lambda = Some((lam / 3.0).max(1e-12));
                improved = rel > 1e-9;
                break;
            }
            lam *= 10.0;
        }
        if !improved {
            break;
        }
    }

    Some(RefineOutput {
        mean_error_px: mean_error(sizes, &obs, &rots, intr),
        rotations: rots,
        focal_px: intr.f,
        k1: intr.k1,
        k2: intr.k2,
        iterations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rot_y(deg: f64) -> Matrix3<f64> {
        let (s, c) = deg.to_radians().sin_cos();
        Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
    }

    fn rot_x(deg: f64) -> Matrix3<f64> {
        let (s, c) = deg.to_radians().sin_cos();
        Matrix3::new(1.0, 0.0, 0.0, 0.0, c, -s, 0.0, s, c)
    }

    /// Image sizes, observations, true rotations and true focal.
    type Synthetic = (Vec<(u32, u32)>, Vec<Observation>, Vec<Matrix3<f64>>, f64);

    /// Synthetic three-image sweep seen through a distorted lens.
    fn synthetic(k1: f64, k2: f64) -> Synthetic {
        let sizes = vec![(1200u32, 800u32); 3];
        let truth = vec![
            Matrix3::identity(),
            rot_y(25.0) * rot_x(2.0),
            rot_y(50.0) * rot_x(-1.5),
        ];
        let f = 1100.0;
        let intr = Intrinsics { f, k1, k2 };
        let mut obs = Vec::new();
        for i in 0..3 {
            for j in (i + 1)..3 {
                for gy in 0..9 {
                    for gx in 0..13 {
                        let p = [40.0 + gx as f64 * 87.0, 40.0 + gy as f64 * 90.0];
                        let Some(b) = bearing(intr, sizes[i], p) else {
                            continue;
                        };
                        let x = truth[j].transpose() * (truth[i] * b);
                        let Some((q, _)) = project(intr, sizes[j], x) else {
                            continue;
                        };
                        if q[0] < 0.0 || q[1] < 0.0 || q[0] > 1199.0 || q[1] > 799.0 {
                            continue;
                        }
                        obs.push(Observation {
                            image_i: i as u32,
                            image_j: j as u32,
                            point_i: p,
                            point_j: q,
                        });
                    }
                }
            }
        }
        (sizes, obs, truth, f)
    }

    #[test]
    fn recovers_rotations_focal_and_distortion() {
        let (sizes, obs, truth, f) = synthetic(-0.08, 0.02);
        // Perturbed seed: a 4% focal error and slightly wrong rotations.
        let seed = vec![truth[0], truth[1] * rot_y(0.8), truth[2] * rot_x(0.6)];
        let out = refine_panorama(
            &sizes,
            &obs,
            &seed,
            f * 1.04,
            0,
            RefineConfig {
                radial_prior_sigma: 100.0,
                focal_prior_sigma: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out.mean_error_px < 0.01, "{}", out.mean_error_px);
        assert!((out.focal_px / f - 1.0).abs() < 1e-3, "{}", out.focal_px);
        assert!(
            (out.k1 + 0.08).abs() < 2e-3 && (out.k2 - 0.02).abs() < 4e-3,
            "{} {}",
            out.k1,
            out.k2
        );
        for (a, b) in out.rotations.iter().zip(&truth) {
            assert!((a - b).norm() < 1e-4);
        }
    }

    #[test]
    fn pinhole_refine_keeps_a_pinhole_lens() {
        let (sizes, obs, truth, f) = synthetic(0.0, 0.0);
        let out = refine_panorama(
            &sizes,
            &obs,
            &truth,
            f * 0.97,
            0,
            RefineConfig {
                radial_terms: 0,
                focal_prior_sigma: 0.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out.lens_for(sizes[0]).is_none());
        assert!((out.focal_px / f - 1.0).abs() < 1e-6);
    }

    #[test]
    fn focal_prior_holds_the_seed_when_the_data_cannot_tell() {
        // Exact data at the true focal: without the prior the solve returns
        // it; a tight prior keeps the seed instead, a loose one lets the
        // data win.
        let (sizes, obs, truth, f) = synthetic(0.0, 0.0);
        let solve = |sigma: f64| {
            refine_panorama(
                &sizes,
                &obs,
                &truth,
                f * 1.05,
                0,
                RefineConfig {
                    radial_terms: 0,
                    focal_prior_sigma: sigma,
                    ..Default::default()
                },
            )
            .unwrap()
            .focal_px
                / f
        };
        assert!((solve(0.0) - 1.0).abs() < 1e-6);
        assert!(solve(1e-4) > 1.049);
        assert!((solve(10.0) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn folding_an_outlier_away_costs_more_than_keeping_it() {
        let intr = Intrinsics {
            f: 1000.0,
            k1: 0.0,
            k2: 0.0,
        };
        let problem = Problem {
            sizes: &[],
            obs: &[],
            root: 0,
            cfg: RefineConfig::default(),
            rot_index: Vec::new(),
            n_rot: 0,
            n_intr: 3,
            rc2: 1.0,
            ln_f0: intr.f.ln(),
        };
        let outlier = problem.cost(&[Some([0.0, 5000.0])], intr);
        assert!(problem.cost(&[None], intr) > outlier);
    }
}
