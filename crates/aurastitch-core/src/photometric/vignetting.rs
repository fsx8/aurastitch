use std::collections::BTreeMap;

use image::GenericImageView;
use serde::{Deserialize, Serialize};

use crate::{
    photometric::{exposure::PAIR_GRID_OVERSAMPLE, LumaCoefficients},
    types::CameraPose,
    Error,
};

fn decode_u8(v: u8, input_decode: crate::color::InputDecodePolicy) -> f32 {
    match input_decode {
        crate::color::InputDecodePolicy::AssumeSRGB => crate::photometric::srgb_u8_to_linear_f32(v),
        crate::color::InputDecodePolicy::AssumeLinear => (v as f32) / 255.0,
    }
}

/// Shape regularizers for the vignetting log-polynomial solve, applied as extra
/// weighted least-squares rows on `log V(r) = b1·r² + b2·r⁴ [+ b3·r⁶]`:
///
/// 1. `anchor_min_radius_weight` — `log V(r_min) ≈ 0` where `r_min` is the
///    smallest normalized radius sampled in the lens group (the fisheye-safe
///    "center is unvignetted" anchor, evaluated at `r_min` rather than 0; for
///    `r_min ≈ 0` the row is a numerical no-op because the polynomial has no
///    constant term).
/// 2. `smoothness_weight` — `d²/dr² log V ≈ 0` at a fixed 8-point grid in
///    `[r_min, 1]`.
/// 3. `monotone_weight` — physically non-increasing vignetting (corners at
///    most as bright as the center), enforced as a deterministic hinge on the
///    same grid: after each solve, violated grid points gain a row driving
///    their derivative to 0, then the system re-solves (max 3 passes).
/// 4. `endlimit` + `endlimit_weight` — floor the physical curve at the outer
///    radius, `V(1) ≥ endlimit` (same hinge treatment). `endlimit ≤ 0`
///    disables the floor.
///
/// Sign convention: the stored coefficients parametrize the log of the
/// transmission (divisor) curve, `P(r) = ln T(r)` with `T = 1/V_capture` — a
/// uniformly lit scene darkened by `V = exp(0.8 r²)` fits `b1 = -0.8`, a
/// FALLING transmission. The hinges follow the same convention
/// (transmission non-increasing with radius; outer floor on the
/// transmission), so a normal, well-conditioned fit never violates them.
/// The anchor and smoothness rows are sign-symmetric.
///
/// # Default weights
///
/// Weights are per-equation least-squares weights, calibrated so that
/// well-conditioned fits (radius variety covering the usual pinhole
/// `[0, 1]` range, thousands of samples, data diagonal entries
/// `O(10²..10³)`) are left essentially unchanged, while ill-conditioned fits
/// (fisheye annuli where every sample lives in a narrow outer radius band,
/// or near-singular systems the ridge would otherwise collapse to `V ≡ 1`)
/// get a sane shape:
///
/// - anchor 64: a single row, contributes `64·r_min⁴` to the `b1` diagonal —
///   a no-op near the center (`r_min⁴ ≤ 1e-4` for pinhole grid samples) and
///   `O(10)` exactly in the fisheye cases that need it;
/// - smoothness 0.01: 8 rows with second-derivative basis `[2, 12r², 30r⁴]`
///   add `O(20)` to the `b2` diagonal, i.e. ≲2% shrinkage of the `r⁴`
///   curvature against weak data and nothing against strong data, but they
///   dominate the `λ=0.1` ridge on rank-deficient systems so the curve
///   collapses to a smooth compromise instead of flat zero;
/// - monotone/endlimit 64: hinge rows are only added on an actual violation,
///   where they must outweigh the (noise-driven) data pulling the wrong way.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VignettingRegularization {
    #[serde(default = "VignettingRegularization::default_anchor_min_radius_weight")]
    pub anchor_min_radius_weight: f64,
    #[serde(default = "VignettingRegularization::default_smoothness_weight")]
    pub smoothness_weight: f64,
    #[serde(default = "VignettingRegularization::default_monotone_weight")]
    pub monotone_weight: f64,
    #[serde(default = "VignettingRegularization::default_endlimit")]
    pub endlimit: f64,
    #[serde(default = "VignettingRegularization::default_endlimit_weight")]
    pub endlimit_weight: f64,
}

impl VignettingRegularization {
    fn default_anchor_min_radius_weight() -> f64 {
        64.0
    }
    fn default_smoothness_weight() -> f64 {
        0.01
    }
    fn default_monotone_weight() -> f64 {
        64.0
    }
    fn default_endlimit() -> f64 {
        0.25
    }
    fn default_endlimit_weight() -> f64 {
        64.0
    }
}

impl Default for VignettingRegularization {
    fn default() -> Self {
        Self {
            anchor_min_radius_weight: Self::default_anchor_min_radius_weight(),
            smoothness_weight: Self::default_smoothness_weight(),
            monotone_weight: Self::default_monotone_weight(),
            endlimit: Self::default_endlimit(),
            endlimit_weight: Self::default_endlimit_weight(),
        }
    }
}

/// Fixed radius grid for the smoothness and monotone regularizers
/// (deterministic: 8 evenly spaced points in `[r_min, 1]`).
const REG_GRID_POINTS: usize = 8;

/// Maximum number of hinge re-solve passes (monotone + endlimit). Fixed, so
/// the iteration is deterministic.
const REG_MAX_HINGE_PASSES: usize = 3;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct VignettingParams {
    pub enabled: bool,
    pub terms: u8, // 2 or 3 (uses r^2,r^4,(r^6))
    pub b1: f64,
    pub b2: f64,
    pub b3: f64,
    #[serde(default = "VignettingParams::default_strength")]
    pub strength: f32,
    /// Shape regularizers for the vignetting solve (see
    /// [`VignettingRegularization`]); carried here so project files and the
    /// CLI can express them alongside `terms`.
    #[serde(default = "VignettingRegularization::default_regularization")]
    pub regularization: VignettingRegularization,
    /// Near-saturation exclusion for radiometric sampling: samples with any linear-RGB
    /// channel >= this are skipped by the exposure and vignetting samplers.
    /// Default 0.999 (the previously hard-coded exposure-sampler value).
    /// Use >= 1.0 (e.g. 2.0) to disable the exclusion entirely.
    #[serde(default = "VignettingParams::default_saturation_threshold")]
    pub saturation_threshold: f64,
}

impl Default for VignettingParams {
    fn default() -> Self {
        Self {
            enabled: false,
            terms: 3,
            b1: 0.0,
            b2: 0.0,
            b3: 0.0,
            strength: Self::default_strength(),
            regularization: VignettingRegularization::default(),
            saturation_threshold: Self::default_saturation_threshold(),
        }
    }
}

impl VignettingRegularization {
    fn default_regularization() -> Self {
        Self::default()
    }
}

impl VignettingParams {
    pub fn default_strength() -> f32 {
        1.0
    }

    pub fn default_saturation_threshold() -> f64 {
        0.999
    }

    pub fn log_v(&self, r: f64) -> f64 {
        let r = r.clamp(0.0, 1.5);
        let r2 = r * r;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let mut v = self.b1 * r2 + self.b2 * r4;
        if self.terms >= 3 {
            v += self.b3 * r6;
        }
        v
    }

    pub fn v(&self, r: f64) -> f64 {
        self.log_v(r).exp().clamp(1e-3, 1e3)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VignettingResult {
    pub by_lens_group: BTreeMap<String, VignettingParams>,
    pub image_lens_group_ids: Vec<String>,
    pub warnings: Vec<String>,
}

impl VignettingResult {
    /// Vignetting parameters for one image, without cloning its lens-group
    /// id. Render loops call this per output pixel and image.
    pub fn vignetting_for_image(&self, image_idx: usize) -> Option<VignettingParams> {
        let gid = self.image_lens_group_ids.get(image_idx)?;
        self.by_lens_group.get(gid).copied()
    }

    pub fn params_for_image(&self, image_idx: usize) -> Option<(String, VignettingParams)> {
        let gid = self.image_lens_group_ids.get(image_idx)?.clone();
        let p = *self.by_lens_group.get(&gid)?;
        Some((gid, p))
    }
}

fn sample_linear_rgb(
    img: &image::RgbaImage,
    x: f64,
    y: f64,
    input_decode: crate::color::InputDecodePolicy,
) -> [f64; 3] {
    let w = img.width() as f64;
    let h = img.height() as f64;
    if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
        return [0.0, 0.0, 0.0];
    }
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(w - 1.0);
    let y1 = (y0 + 1.0).min(h - 1.0);
    let tx = x - x0;
    let ty = y - y0;

    let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
    let p10 = img.get_pixel(x1 as u32, y0 as u32).0;
    let p01 = img.get_pixel(x0 as u32, y1 as u32).0;
    let p11 = img.get_pixel(x1 as u32, y1 as u32).0;

    let lerp = |a: f64, b: f64, t: f64| a * (1.0 - t) + b * t;
    let mut out = [0.0f64; 3];
    for c in 0..3 {
        let a0 = lerp(
            decode_u8(p00[c], input_decode) as f64,
            decode_u8(p10[c], input_decode) as f64,
            tx,
        );
        let a1 = lerp(
            decode_u8(p01[c], input_decode) as f64,
            decode_u8(p11[c], input_decode) as f64,
            tx,
        );
        out[c] = lerp(a0, a1, ty);
    }
    out
}

fn luma(rgb: [f64; 3]) -> f64 {
    let k = LumaCoefficients::default();
    (rgb[0] * k.r as f64) + (rgb[1] * k.g as f64) + (rgb[2] * k.b as f64)
}

/// Match the renderer: apply per-channel gains to the actual sample before
/// measuring luma. The luma of the gains alone gives the same answer only
/// for a neutral sample; colored foliage, sky and water can otherwise bias
/// the fitted radial transmission.
fn corrected_luma(rgb: [f64; 3], gain: &crate::photometric::exposure::ImageGain) -> f64 {
    if !gain.enabled {
        return luma(rgb);
    }
    let [r, g, b] = gain.gain_rgb.map(f64::from);
    luma([rgb[0] * r, rgb[1] * g, rgb[2] * b])
}

pub fn radius_norm_for_pixel(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
    x_px: f64,
    y_px: f64,
) -> f64 {
    RadiusNorm::new(cam, img_w, img_h).at(x_px, y_px)
}

/// The per-image constants of [`radius_norm_for_pixel`] (centre and corner
/// radius), so per-pixel callers do not recompute them.
#[derive(Debug, Clone, Copy)]
pub struct RadiusNorm {
    cx: f64,
    cy: f64,
    r_max: f64,
}

impl RadiusNorm {
    pub fn new(cam: &CameraPose, img_w: u32, img_h: u32) -> Self {
        let (w, h) = ((img_w as f64).max(1.0), (img_h as f64).max(1.0));
        let (cx, cy) = cam
            .lens
            .as_ref()
            .map(|p| (p.cx, p.cy))
            .unwrap_or(((w - 1.0) * 0.5, (h - 1.0) * 0.5));
        let r_max = ((cx.max(w - 1.0 - cx)).powi(2) + (cy.max(h - 1.0 - cy)).powi(2)).sqrt();
        Self { cx, cy, r_max }
    }

    #[inline]
    pub fn at(&self, x_px: f64, y_px: f64) -> f64 {
        let dx = x_px - self.cx;
        let dy = y_px - self.cy;
        let r = (dx * dx + dy * dy).sqrt();
        if self.r_max > 1e-9 {
            (r / self.r_max).clamp(0.0, 2.0)
        } else {
            0.0
        }
    }
}

#[derive(Debug)]
pub struct VignettingEstimationContext<'a> {
    pub images: &'a [image::DynamicImage],
    pub cameras: &'a [CameraPose],
    pub masks: &'a BTreeMap<u32, crate::render::MaskImage>,
    pub gains: &'a [crate::photometric::exposure::ImageGain],
    pub image_lens_group_ids: Vec<String>,
    pub enabled: bool,
    pub terms: u8,
    pub lambda: f64,
    pub samples_per_pair: u32,
    pub input_decode: crate::color::InputDecodePolicy,
    /// Viewpoint plane axis ("x"/"y"/"z") used to map world directions back
    /// to pixels; must match the axis the render itself uses. Only matters
    /// for translated (viewpoint-corrected) cameras — translation-free
    /// cameras ignore it.
    pub viewpoint_plane_axis: String,
    /// Shape regularizers for the solve (see [`VignettingRegularization`]).
    pub regularization: VignettingRegularization,
    /// Near-saturation exclusion threshold: pairwise samples where either
    /// image has a linear-RGB channel >= this are skipped
    /// (`MinWhiteSaturation`). `>= 1.0` disables the exclusion.
    pub saturation_threshold: f64,
    /// Legacy working-space thresholds for callers without sensor flags.
    pub sensor_clip_levels: Option<&'a [Option<[f64; 3]>]>,
    /// Per-source sensor flags recorded at the requested saturation threshold.
    pub sensor_clipping: Option<&'a [Option<std::sync::Arc<crate::raw::SensorClipping>>]>,
}

/// One extra weighted least-squares row for the log-polynomial coefficients:
/// `coeffs` are the row's `[r², r⁴, r⁶]` linear-form coefficients, `rhs` the
/// target value, `weight` the per-equation weight.
#[derive(Debug, Clone, Copy)]
struct RegularizerRow {
    coeffs: [f64; 3],
    rhs: f64,
    weight: f64,
}

fn solve_vignetting_system(
    ata: &nalgebra::DMatrix<f64>,
    atb: &nalgebra::DVector<f64>,
    rows: &[RegularizerRow],
    k: usize,
    lambda: f64,
) -> Option<nalgebra::DVector<f64>> {
    let mut a = ata.clone();
    let mut b = atb.clone();
    let l = lambda.max(0.0);
    for i in 0..k {
        a[(i, i)] += l;
    }
    for row in rows {
        for i in 0..k {
            b[i] += row.weight * row.coeffs[i] * row.rhs;
            for j in 0..k {
                a[(i, j)] += row.weight * row.coeffs[i] * row.coeffs[j];
            }
        }
    }
    a.lu().solve(&b)
}

/// Polynomial basis `[r², r⁴, r⁶]` truncated to `k` terms.
fn reg_basis(r: f64, k: usize) -> [f64; 3] {
    let r2 = r * r;
    let r4 = r2 * r2;
    [
        r2,
        if k >= 2 { r4 } else { 0.0 },
        if k >= 3 { r4 * r2 } else { 0.0 },
    ]
}

/// d/dr of the log-polynomial at `r` for coefficients `(b1, b2, b3)`.
fn reg_slope(b: [f64; 3], k: usize, r: f64) -> f64 {
    let r2 = r * r;
    let mut d = 2.0 * b[0] * r;
    if k >= 2 {
        d += 4.0 * b[1] * r * r2;
    }
    if k >= 3 {
        d += 6.0 * b[2] * r * r2 * r2;
    }
    d
}

/// d²/dr² of the log-polynomial basis row at `r` (`[2, 12r², 30r⁴]`).
fn reg_d2_basis(r: f64, k: usize) -> [f64; 3] {
    let r2 = r * r;
    let r4 = r2 * r2;
    [
        2.0,
        if k >= 2 { 12.0 * r2 } else { 0.0 },
        if k >= 3 { 30.0 * r4 } else { 0.0 },
    ]
}

/// Solve one lens group's accumulated data system with the shape
/// regularizers applied. Returns the (clamped) `[b1, b2, b3]` coefficients.
///
/// Deterministic: the smoothness/anchor rows are fixed, and the monotone and
/// endlimit hinges add rows in a fixed order with at most
/// [`REG_MAX_HINGE_PASSES`] re-solves.
fn solve_group_with_regularizers(
    ata: &nalgebra::DMatrix<f64>,
    atb: &nalgebra::DVector<f64>,
    k: usize,
    lambda: f64,
    reg: &VignettingRegularization,
    r_min: f64,
) -> Result<[f64; 3], Error> {
    let mut rows: Vec<RegularizerRow> = Vec::new();

    // 1. Min-radius anchor: log V(r_min) ≈ 0. For r_min ≈ 0 the basis row is
    //    ~zero (no constant term) and the row is a numerical no-op, which is
    //    exactly the intended behavior for pinhole coverage.
    if r_min > 1e-6 && reg.anchor_min_radius_weight > 0.0 {
        rows.push(RegularizerRow {
            coeffs: reg_basis(r_min, k),
            rhs: 0.0,
            weight: reg.anchor_min_radius_weight,
        });
    }

    // 2. Second-derivative smoothness on the fixed grid.
    let grid: Vec<f64> = (0..REG_GRID_POINTS)
        .map(|i| r_min + (1.0 - r_min) * (i as f64) / ((REG_GRID_POINTS - 1) as f64))
        .collect();
    if reg.smoothness_weight > 0.0 {
        for &r in &grid {
            rows.push(RegularizerRow {
                coeffs: reg_d2_basis(r, k),
                rhs: 0.0,
                weight: reg.smoothness_weight,
            });
        }
    }

    let mut monotone_added = [false; REG_GRID_POINTS];
    let mut endlimit_added = false;
    // Transmission floor T(1) = exp(P(1)) >= endlimit  <=>  P(1) >= ln(endlimit)
    // (see the sign-convention note on the hinge loop below). `endlimit <= 0`
    // disables the floor.
    let floor = if reg.endlimit > 0.0 {
        Some(reg.endlimit.clamp(1e-6, 1.0).ln())
    } else {
        None
    };

    let mut sol = solve_vignetting_system(ata, atb, &rows, k, lambda).ok_or_else(|| {
        Error::InvalidControlPoints {
            message: "vignetting solve failed".to_string(),
        }
    })?;

    // 3./4. Inequality hinges: add penalty rows for violations, re-solve.
    //
    // Sign convention (verified empirically): the stored coefficients solve
    // P(r) = ln T(r), where T = 1/V_capture is the transmission (divisor)
    // curve — a uniformly lit scene darkened by V = exp(0.8 r²) fits
    // b1 = -0.8, i.e. a falling transmission. A physically sane vignetting
    // curve is non-increasing transmission, so the monotone hinge penalizes
    // POSITIVE stored slopes (a curve that brightens toward the corners), and
    // the endlimit floors the transmission at r = 1: T(1) >= endlimit. A
    // normal, well-conditioned fit never violates either hinge, so the
    // defaults leave it untouched.
    for _ in 0..REG_MAX_HINGE_PASSES {
        let b = [sol[0], sol[1], if k >= 3 { sol[2] } else { 0.0 }];
        let mut changed = false;
        if reg.monotone_weight > 0.0 {
            for (i, &r) in grid.iter().enumerate() {
                if !monotone_added[i] && reg_slope(b, k, r) > 0.0 {
                    monotone_added[i] = true;
                    // d/dr log V = 2·b1·r + 4·b2·r³ + 6·b3·r⁵
                    //             = [2r, 4·r·r², 6·r·r⁴]·(b1, b2, b3)
                    rows.push(RegularizerRow {
                        coeffs: [
                            2.0 * r,
                            if k >= 2 { 4.0 * r * r * r } else { 0.0 },
                            if k >= 3 { 6.0 * r * r * r * r * r } else { 0.0 },
                        ],
                        rhs: 0.0,
                        weight: reg.monotone_weight,
                    });
                    changed = true;
                }
            }
        }
        if let Some(f) = floor {
            // Stored P(1) = b1 + b2 + b3 (b3 is zeroed for terms=2 above).
            let at_outer = b[0] + b[1] + b[2];
            if !endlimit_added && at_outer < f {
                endlimit_added = true;
                rows.push(RegularizerRow {
                    coeffs: reg_basis(1.0, k),
                    rhs: f,
                    weight: reg.endlimit_weight,
                });
                changed = true;
            }
        }
        if !changed {
            break;
        }
        sol = solve_vignetting_system(ata, atb, &rows, k, lambda).ok_or_else(|| {
            Error::InvalidControlPoints {
                message: "vignetting solve failed (regularized)".to_string(),
            }
        })?;
    }

    let b1 = sol[0].clamp(-2.0, 2.0);
    let b2 = sol[1].clamp(-2.0, 2.0);
    let b3 = if k == 3 { sol[2].clamp(-2.0, 2.0) } else { 0.0 };
    Ok([b1, b2, b3])
}

pub fn estimate_vignetting(ctx: &VignettingEstimationContext) -> Result<VignettingResult, Error> {
    estimate_vignetting_impl(ctx, false)
}

/// Estimate an automatic correction only when it predicts the brightness of
/// correspondences that did not participate in the fit.
pub fn estimate_validated_vignetting(
    ctx: &VignettingEstimationContext,
) -> Result<VignettingResult, Error> {
    estimate_vignetting_impl(ctx, true)
}

fn estimate_vignetting_impl(
    ctx: &VignettingEstimationContext,
    validate_fit: bool,
) -> Result<VignettingResult, Error> {
    let n = ctx.images.len().min(ctx.cameras.len()).min(ctx.gains.len());
    if !ctx.enabled || n == 0 {
        return Ok(VignettingResult {
            by_lens_group: BTreeMap::new(),
            image_lens_group_ids: ctx.image_lens_group_ids.clone(),
            warnings: Vec::new(),
        });
    }
    if ctx.image_lens_group_ids.len() != n {
        return Err(Error::InvalidControlPoints {
            message: "vignetting: image_lens_group_ids length mismatch".to_string(),
        });
    }

    // Preserve float/16-bit radiometry. Keep the historical RGBA8 sampler's
    // f64 interpolation for byte-stable existing RGBA8 inputs.
    let sample = |idx: usize, x, y| match &ctx.images[idx] {
        image::DynamicImage::ImageRgba8(rgba) => sample_linear_rgb(rgba, x, y, ctx.input_decode),
        img => super::exposure::sample_linear_rgb(img, x, y, ctx.input_decode),
    };
    let sample_area = |idx: usize, x: f64, y: f64| {
        crate::photometric::sampling::sample_area(ctx.images[idx].dimensions(), x, y, |x, y| {
            sample(idx, x, y)
        })
    };

    let mut images_by_group: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        images_by_group
            .entry(ctx.image_lens_group_ids[i].clone())
            .or_default()
            .push(i);
    }

    let mut by_lens_group: BTreeMap<String, VignettingParams> = BTreeMap::new();
    let mut warnings = Vec::new();

    for (gid, imgs) in images_by_group {
        if imgs.len() < 2 {
            by_lens_group.insert(gid, VignettingParams::default());
            continue;
        }

        let terms = ctx.terms.clamp(2, 3);
        let k = terms as usize;
        let mut ata = nalgebra::DMatrix::<f64>::zeros(k, k);
        let mut atb = nalgebra::DVector::<f64>::zeros(k);
        // Per-image log-gain offsets, solved jointly with the curve and
        // eliminated before the regularized solve (see `eliminate_offsets`).
        // The exposure gains were fitted without any falloff model, so their
        // error appears as a level step in every overlap; free offsets take
        // that step and leave the curve to explain only how brightness
        // varies with radius across the overlap.
        let n_img = imgs.len();
        let mut avd = nalgebra::DMatrix::<f64>::zeros(k, n_img);
        let mut add = nalgebra::DMatrix::<f64>::zeros(n_img, n_img);
        let mut bd = nalgebra::DVector::<f64>::zeros(n_img);
        let mut validation = Vec::new();

        let mut total_eq = 0u64;
        // Smallest normalized radius sampled in this group; anchors the
        // min-radius regularizer row.
        let mut r_min = f64::INFINITY;
        let sat_thr = ctx.saturation_threshold.max(0.0);
        for ai in 0..imgs.len() {
            for bi in (ai + 1)..imgs.len() {
                let a = imgs[ai];
                let b = imgs[bi];
                let (aw, ah) = ctx.images[a].dimensions();
                let (bw, bh) = ctx.images[b].dimensions();

                // Shared deterministic grid sampler:
                // even grid over image A, sphere-direction
                // reprojection into B, capped by stride thinning to
                // `samples_per_pair`. No RNG anywhere; fisheye
                // out-of-circle points are skipped before any cap is spent.
                // Masks and the saturation filter below still run per kept
                // sample. The plane axis matches the render path (only
                // translated cameras consult it).
                let pair = crate::photometric::sampling::pair_correspondence_samples(
                    ctx.cameras.get(a).unwrap(),
                    &ctx.cameras[b],
                    (aw, ah),
                    (bw, bh),
                    (ctx.samples_per_pair.max(1) as usize) * PAIR_GRID_OVERSAMPLE,
                    ctx.samples_per_pair.max(1) as usize,
                    &ctx.viewpoint_plane_axis,
                );

                for (idx, (x, y, xb, yb)) in pair.samples.iter().enumerate() {
                    if let Some(mask) = ctx.masks.get(&(a as u32)) {
                        if mask.sample_nearest(*x, *y) <= 0.01 {
                            continue;
                        }
                    }
                    if let Some(mask) = ctx.masks.get(&(b as u32)) {
                        if mask.sample_nearest(*xb, *yb) <= 0.01 {
                            continue;
                        }
                    }

                    let (ca, ca_peak) = sample_area(a, *x, *y);
                    let (cb, cb_peak) = sample_area(b, *xb, *yb);
                    // Near-saturation exclusion:
                    // clipped samples would bias the vignetting fit bright.
                    // With per-image sensor clip levels (RAW decode) the
                    // threshold scales per channel; without them the
                    // historical global test applies unchanged.
                    if crate::photometric::exposure::sample_saturated(
                        ctx.sensor_clipping,
                        ctx.sensor_clip_levels,
                        a,
                        (*x, *y),
                        ca_peak,
                        sat_thr,
                    ) || crate::photometric::exposure::sample_saturated(
                        ctx.sensor_clipping,
                        ctx.sensor_clip_levels,
                        b,
                        (*xb, *yb),
                        cb_peak,
                        sat_thr,
                    ) {
                        continue;
                    }
                    let la = corrected_luma(ca, &ctx.gains[a]);
                    let lb = corrected_luma(cb, &ctx.gains[b]);
                    if !la.is_finite() || !lb.is_finite() || la <= 1e-6 || lb <= 1e-6 {
                        continue;
                    }
                    let y_rhs = la.ln() - lb.ln();

                    let ra = radius_norm_for_pixel(&ctx.cameras[a], aw, ah, *x, *y);
                    let rb = radius_norm_for_pixel(&ctx.cameras[b], bw, bh, *xb, *yb);
                    r_min = r_min.min(ra).min(rb);

                    let ra2 = ra * ra;
                    let rb2 = rb * rb;
                    let ra4 = ra2 * ra2;
                    let rb4 = rb2 * rb2;
                    let ra6 = ra4 * ra2;
                    let rb6 = rb4 * rb2;

                    let row = [ra2 - rb2, ra4 - rb4, if k == 3 { ra6 - rb6 } else { 0.0 }];
                    if validate_fit && idx % 5 == 0 {
                        validation.push(HeldOutSample {
                            row,
                            rhs: y_rhs,
                            a: ai,
                            b: bi,
                        });
                        continue;
                    }

                    for i in 0..k {
                        atb[i] += row[i] * y_rhs;
                        for j in 0..k {
                            ata[(i, j)] += row[i] * row[j];
                        }
                        avd[(i, ai)] += row[i];
                        avd[(i, bi)] -= row[i];
                    }
                    add[(ai, ai)] += 1.0;
                    add[(bi, bi)] += 1.0;
                    add[(ai, bi)] -= 1.0;
                    add[(bi, ai)] -= 1.0;
                    bd[ai] += y_rhs;
                    bd[bi] -= y_rhs;
                    total_eq += 1;
                }
            }
        }

        if total_eq < 50 {
            warnings.push(format!(
                "vignetting: insufficient overlap samples for lens group {gid} ({total_eq} eq)"
            ));
            by_lens_group.insert(gid, VignettingParams::default());
            continue;
        }

        let r_min = if r_min.is_finite() {
            r_min.min(1.0)
        } else {
            0.0
        };
        let offsets = OffsetSystem::new(avd, add, bd);
        let (ata, atb) = offsets.eliminate(&ata, &atb);
        let mut coefficients =
            solve_group_with_regularizers(&ata, &atb, k, ctx.lambda, &ctx.regularization, r_min)?;

        if validate_fit && !validate_radial_correction(&mut coefficients, &validation, &offsets) {
            continue;
        }
        let [b1, b2, b3] = coefficients;
        by_lens_group.insert(
            gid,
            VignettingParams {
                enabled: true,
                terms,
                b1,
                b2,
                b3,
                strength: VignettingParams::default_strength(),
                regularization: ctx.regularization,
                saturation_threshold: ctx.saturation_threshold,
            },
        );
    }

    Ok(VignettingResult {
        by_lens_group,
        image_lens_group_ids: ctx.image_lens_group_ids.clone(),
        warnings,
    })
}

/// One held-out correspondence: curve-basis row, log-luma difference, and
/// the group-local indices of its two images.
struct HeldOutSample {
    row: [f64; 3],
    rhs: f64,
    a: usize,
    b: usize,
}

/// Normal-equation blocks of the per-image log-gain offsets for one lens
/// group: `avd` couples curve coefficients and offsets, `add` is the offset
/// block (a graph Laplacian, regularized here), `bd` its right-hand side.
struct OffsetSystem {
    avd: nalgebra::DMatrix<f64>,
    add_inv: nalgebra::DMatrix<f64>,
    bd: nalgebra::DVector<f64>,
}

impl OffsetSystem {
    fn new(
        avd: nalgebra::DMatrix<f64>,
        mut add: nalgebra::DMatrix<f64>,
        bd: nalgebra::DVector<f64>,
    ) -> Self {
        // Only offset differences are observable. A ridge far below the
        // per-image sample weight fixes the gauge (offsets sum to ~zero)
        // without pulling the differences towards zero.
        let n = add.nrows();
        let scale = (0..n).map(|i| add[(i, i)]).fold(0.0f64, f64::max).max(1.0);
        for i in 0..n {
            add[(i, i)] += 1e-6 * scale;
        }
        let add_inv = add
            .clone()
            .try_inverse()
            .unwrap_or_else(|| nalgebra::DMatrix::zeros(n, n));
        Self { avd, add_inv, bd }
    }

    /// Schur complement: the curve-only normal equations with the offsets
    /// solved out.
    fn eliminate(
        &self,
        ata: &nalgebra::DMatrix<f64>,
        atb: &nalgebra::DVector<f64>,
    ) -> (nalgebra::DMatrix<f64>, nalgebra::DVector<f64>) {
        let coupling = &self.avd * &self.add_inv;
        (
            ata - &coupling * self.avd.transpose(),
            atb - &coupling * &self.bd,
        )
    }

    /// Offsets that best explain the data for the given curve coefficients.
    fn offsets(&self, coefficients: &[f64; 3]) -> nalgebra::DVector<f64> {
        let k = self.avd.nrows();
        let v = nalgebra::DVector::from_iterator(k, coefficients.iter().copied().take(k));
        &self.add_inv * (&self.bd - self.avd.transpose() * v)
    }
}

fn validate_radial_correction(
    coefficients: &mut [f64; 3],
    validation: &[HeldOutSample],
    offsets: &OffsetSystem,
) -> bool {
    if validation.len() < 300 || coefficients.iter().any(|c| !c.is_finite()) {
        return false;
    }
    // Bound automatic correction to two stops at all sampled radii, with
    // no positive transmission above the optical center. Explicit fits
    // continue to follow their own configured regularizers.
    let mut darkest = 0.0f64;
    for step in 1..=16 {
        let r = f64::from(step) / 16.0;
        let powers = [r.powi(2), r.powi(4), r.powi(6)];
        let value: f64 = powers.iter().zip(*coefficients).map(|(p, b)| p * b).sum();
        if value > 0.03 {
            return false;
        }
        darkest = darkest.min(value);
    }
    if darkest < -4.0_f64.ln() {
        let scale = -4.0_f64.ln() / darkest;
        for b in coefficients.iter_mut() {
            *b *= scale;
        }
    }
    // Compare against the best gains-only model (offsets, no curve), so the
    // curve must earn its place beyond a per-image level correction. It must
    // improve the held-out loss both with the wide clamp and with residuals
    // clipped at 0.3 (about 0.4 EV): a curve that only helps the outliers
    // (parallax, motion, uneven lighting) and hurts the well-registered
    // samples is not a lens falloff.
    let base_offsets = offsets.offsets(&[0.0; 3]);
    let fit_offsets = offsets.offsets(coefficients);
    [0.7f64, 0.3].into_iter().all(|clamp| {
        let loss = |residual: f64| residual.clamp(-clamp, clamp).powi(2);
        let (base, with_fit) = validation.iter().fold((0.0, 0.0), |(base, fit), s| {
            let predicted: f64 = s.row.iter().zip(*coefficients).map(|(r, b)| r * b).sum();
            let base_level = base_offsets[s.a] - base_offsets[s.b];
            let fit_level = fit_offsets[s.a] - fit_offsets[s.b];
            (
                base + loss(s.rhs - base_level),
                fit + loss(s.rhs - predicted - fit_level),
            )
        });
        base > 1e-9 && with_fit < 0.95 * base
    })
}

pub fn apply_vignetting_correction(
    rgb_linear: [f32; 3],
    params: VignettingParams,
    r_norm: f64,
) -> [f32; 3] {
    if !params.enabled {
        return rgb_linear;
    }
    let v_raw = params.v(r_norm).max(1e-6);
    // Interpolate between 1.0 (no correction) and v_raw based on strength
    let v = 1.0 + (v_raw - 1.0) * (params.strength as f64);
    let v_f32 = v.max(1e-6) as f32;
    [
        (rgb_linear[0] / v_f32).max(0.0),
        (rgb_linear[1] / v_f32).max(0.0),
        (rgb_linear[2] / v_f32).max(0.0),
    ]
}

pub fn apply_vignetting_correction_rgba8(
    img: &image::RgbaImage,
    cam: &CameraPose,
    params: VignettingParams,
    input_decode: crate::color::InputDecodePolicy,
) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel(x, y).0;
            let rgb_linear = [
                decode_u8(p[0], input_decode),
                decode_u8(p[1], input_decode),
                decode_u8(p[2], input_decode),
            ];
            let r_norm = radius_norm_for_pixel(cam, w, h, x as f64, y as f64);
            let corrected = apply_vignetting_correction(rgb_linear, params, r_norm);
            out.put_pixel(
                x,
                y,
                image::Rgba([
                    crate::photometric::linear_to_srgb_u8(corrected[0]),
                    crate::photometric::linear_to_srgb_u8(corrected[1]),
                    crate::photometric::linear_to_srgb_u8(corrected[2]),
                    p[3],
                ]),
            );
        }
    }
    out
}

/// Renders a small visualization of the vignetting correction curve.
/// x-axis: normalized radius (0.0 to 1.5)
/// y-axis: correction factor (intensity multiplier)
pub fn render_vignetting_curve_preview(params: &VignettingParams) -> image::RgbaImage {
    let w = 256u32;
    let h = 64u32;
    let mut img = image::RgbaImage::new(w, h);

    // The desktop app's plot colors: neutral, because the accent is the user's choice.
    for p in img.pixels_mut() {
        *p = image::Rgba([22, 22, 22, 255]);
    }

    if !params.enabled {
        return img;
    }

    // Correction factor is 1.0 / v(r).
    // We want to visualize the multiplier applied to pixels.
    let mut values = Vec::with_capacity(w as usize);
    let mut max_corr = 1.0f64;
    for x in 0..w {
        let r = (x as f64 / (w as f64 - 1.0)) * 1.5;
        let v = params.v(r);
        let corr = 1.0 / v;
        values.push(corr);
        max_corr = max_corr.max(corr);
    }

    let y_scale = (h as f64 - 10.0) / max_corr.max(1.1);

    for x in 0..w {
        let corr = values[x as usize];
        let py = (h as f64 - 5.0 - corr * y_scale) as i32;
        if py >= 0 && py < h as i32 {
            img.put_pixel(x, py as u32, image::Rgba([224, 224, 224, 255]));
        }

        // Draw baseline (1.0)
        let b_py = (h as f64 - 5.0 - 1.0 * y_scale) as i32;
        if b_py >= 0 && b_py < h as i32 {
            img.put_pixel(x, b_py as u32, image::Rgba([100, 100, 100, 255]));
        }
    }

    img
}

#[cfg(test)]
mod tests {
    #[test]
    fn automatic_vignetting_checks_held_out_error_and_bounds_gain() {
        // No training rows: the gains-only baseline predicts no level step.
        let offsets = super::OffsetSystem::new(
            nalgebra::DMatrix::zeros(3, 2),
            nalgebra::DMatrix::zeros(2, 2),
            nalgebra::DVector::zeros(2),
        );
        let held = |rhs| super::HeldOutSample {
            row: [0.3, 0.0, 0.0],
            rhs,
            a: 0,
            b: 1,
        };
        let mut fit = [-2.0, 0.0, 0.0];
        let good: Vec<_> = (0..320).map(|_| held(-0.42)).collect();
        assert!(super::validate_radial_correction(&mut fit, &good, &offsets));
        assert!((fit[0] + 4.0_f64.ln()).abs() < 1e-9);
        let opposite: Vec<_> = (0..320).map(|_| held(0.42)).collect();
        assert!(!super::validate_radial_correction(
            &mut fit, &opposite, &offsets
        ));
        assert!(!super::validate_radial_correction(
            &mut fit,
            &good[..30],
            &offsets
        ));
    }

    /// Two overlapping frames of one scene: `falloff` is the true log
    /// transmission coefficient on r^2, `brightness_b` scales frame B as a
    /// mis-solved exposure gain would.
    fn two_frame_fit(falloff: f64, brightness_b: f64) -> VignettingParams {
        let (w, h) = (96u32, 64u32);
        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        let rmax = (cx * cx + cy * cy).sqrt();
        let frame = |scale: f64| {
            image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(w, h, |x, y| {
                let r = (x as f64 - cx).hypot(y as f64 - cy) / rmax;
                let v = (0.2 * scale * (falloff * r * r).exp()) as f32;
                image::Rgb([v, v, v])
            }))
        };
        let images = vec![frame(1.0), frame(brightness_b)];
        let camera = |yaw: f64| {
            let (s, c) = yaw.sin_cos();
            CameraPose {
                rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
                focal_length_px: 80.0,
                lens: Some(
                    crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(80.0),
                ),
                ca: None,
                translation: None,
            }
        };
        let cameras = vec![camera(0.0), camera(0.45)];
        let gains = vec![crate::photometric::exposure::ImageGain::default(); 2];
        let ctx = VignettingEstimationContext {
            images: &images,
            cameras: &cameras,
            masks: &BTreeMap::new(),
            gains: &gains,
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            enabled: true,
            terms: 2,
            lambda: 0.0,
            samples_per_pair: 4000,
            input_decode: crate::color::InputDecodePolicy::AssumeLinear,
            viewpoint_plane_axis: "z".to_string(),
            regularization: VignettingRegularization {
                anchor_min_radius_weight: 0.0,
                smoothness_weight: 0.0,
                monotone_weight: 0.0,
                endlimit: 0.0,
                endlimit_weight: 0.0,
            },
            saturation_threshold: 0.999,
            sensor_clip_levels: None,
            sensor_clipping: None,
        };
        estimate_vignetting(&ctx).unwrap().by_lens_group["lg0"]
    }

    #[test]
    fn a_frame_level_error_is_not_absorbed_as_falloff() {
        // Flat scene, frame B 25% brighter: an exposure-gain error, not
        // vignetting. Without per-image offsets the curve took the step.
        let p = two_frame_fit(0.0, 1.25);
        assert!(p.b1.abs() < 0.02 && p.b2.abs() < 0.02, "{p:?}");
        // A real falloff is still recovered under the same level error.
        let p = two_frame_fit(-0.6, 1.25);
        assert!((p.b1 + 0.6).abs() < 0.05, "{p:?}");
    }

    use super::*;

    fn lcg_next(state: &mut u64) -> u64 {
        *state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        *state
    }

    fn rand_f64(state: &mut u64) -> f64 {
        let v = lcg_next(state);
        let u = v >> 11;
        (u as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    #[test]
    fn vignetting_params_default_is_identity() {
        let p = VignettingParams::default();
        assert!(!p.enabled);
        assert_eq!(p.v(0.0), 1.0);
        assert_eq!(p.v(1.0), 1.0);
    }

    #[test]
    fn estimate_vignetting_recovers_simple_radial_falloff_sign() {
        let w = 64u32;
        let h = 64u32;
        let mut a = image::RgbaImage::new(w, h);
        let mut b = image::RgbaImage::new(w, h);
        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        let rmax = (cx * cx + cy * cy).sqrt();
        for y in 0..h {
            for x in 0..w {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                let r = ((dx * dx + dy * dy).sqrt()) / rmax;
                let v = (0.0_f64 + 0.8 * r * r).exp();
                let lin = (0.2 / v).clamp(0.0, 1.0) as f32;
                let u = crate::photometric::linear_to_srgb_u8(lin);
                a.put_pixel(x, y, image::Rgba([u, u, u, 255]));
                b.put_pixel(x, y, image::Rgba([u, u, u, 255]));
            }
        }

        let images = vec![
            image::DynamicImage::ImageRgba8(a),
            image::DynamicImage::ImageRgba8(b),
        ];
        let cam0 = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 80.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(80.0)),
            ca: None,
            translation: None,
        };
        let yaw = 0.2f64;
        let (s, c) = yaw.sin_cos();
        let cam1 = CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: 80.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(80.0)),
            ca: None,
            translation: None,
        };
        let cameras = vec![cam0, cam1];
        let gains = vec![crate::photometric::exposure::ImageGain::default(); 2];
        let ctx = VignettingEstimationContext {
            images: &images,
            cameras: &cameras,
            masks: &BTreeMap::new(),
            gains: &gains,
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            enabled: true,
            terms: 2,
            lambda: 0.1,
            samples_per_pair: 2000,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            viewpoint_plane_axis: "z".to_string(),
            regularization: VignettingRegularization::default(),
            saturation_threshold: 0.999,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };

        let res = estimate_vignetting(&ctx).unwrap();
        let p = res.by_lens_group.get("lg0").copied().unwrap();
        assert!(p.enabled);
        assert!(p.b1.abs() > 0.01);

        // Encoding the exact same scene as linear float must produce the
        // same radiometric solve. Previously floats were quantized and
        // sRGB-decoded a second time, roughly doubling the correction.
        let linear: Vec<image::DynamicImage> = images
            .iter()
            .map(|img| {
                let rgb = img.to_rgb8();
                image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(w, h, |x, y| {
                    image::Rgb(
                        rgb.get_pixel(x, y)
                            .0
                            .map(crate::photometric::srgb_u8_to_linear_f32),
                    )
                }))
            })
            .collect();
        let linear_ctx = VignettingEstimationContext {
            images: &linear,
            sensor_clip_levels: None,
            sensor_clipping: None,
            ..ctx
        };
        let linear_res = estimate_vignetting(&linear_ctx).unwrap();
        let linear_p = linear_res.by_lens_group["lg0"];
        assert!(
            (linear_p.b1 - p.b1).abs() < 1e-4,
            "encoded={p:?}, linear={linear_p:?}"
        );
        assert!(
            (linear_p.b2 - p.b2).abs() < 1e-4,
            "encoded={p:?}, linear={linear_p:?}"
        );
    }

    /// Two camera white balances give identical corrected colored radiance.
    /// Fitting transmission must agree with the neutral-gain control.
    #[test]
    fn vignetting_rhs_uses_luma_of_corrected_colored_sample() {
        use crate::photometric::exposure::ImageGain;

        let (w, h) = (80u32, 60u32);
        let mut a = image::Rgb32FImage::new(w, h);
        let mut b = image::Rgb32FImage::new(w, h);
        let cx = (w as f64 - 1.0) * 0.5;
        let cy = (h as f64 - 1.0) * 0.5;
        let rmax = (cx * cx + cy * cy).sqrt();
        for y in 0..h {
            for x in 0..w {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                let r = ((dx * dx + dy * dy).sqrt()) / rmax;
                let t = (-0.8 * r * r).exp() as f32;
                a.put_pixel(x, y, image::Rgb([0.35 * t, 0.12 * t, 0.05 * t]));
                b.put_pixel(x, y, image::Rgb([0.175 * t, 0.24 * t, 0.05 * t]));
            }
        }
        let a = image::DynamicImage::ImageRgb32F(a);
        let images = [a.clone(), a.clone()];
        let different_wb = [a, image::DynamicImage::ImageRgb32F(b)];
        let cam0 = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 80.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(80.0)),
            ca: None,
            translation: None,
        };
        let yaw = 0.2f64;
        let (s, c) = yaw.sin_cos();
        let cam1 = CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: 80.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(80.0)),
            ca: None,
            translation: None,
        };
        let cameras = vec![cam0, cam1];
        let group_ids = vec!["lg0".to_string(), "lg0".to_string()];
        let masks = BTreeMap::new();
        let uniform_gains = vec![ImageGain::default(), ImageGain::default()];
        let chromatic_gains = vec![
            ImageGain::default(),
            ImageGain {
                gain_rgb: [2.0, 0.5, 1.0],
                enabled: true,
                group_id: None,
            },
        ];
        let uniform_ctx = VignettingEstimationContext {
            images: &images,
            cameras: &cameras,
            masks: &masks,
            gains: &uniform_gains,
            image_lens_group_ids: group_ids.clone(),
            enabled: true,
            terms: 2,
            lambda: 0.1,
            samples_per_pair: 2000,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            viewpoint_plane_axis: "z".to_string(),
            regularization: VignettingRegularization::default(),
            saturation_threshold: 0.999,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        let uniform = estimate_vignetting(&uniform_ctx).unwrap().by_lens_group["lg0"];
        let chromatic_ctx = VignettingEstimationContext {
            images: &different_wb,
            cameras: &cameras,
            masks: &masks,
            gains: &chromatic_gains,
            image_lens_group_ids: group_ids.clone(),
            enabled: true,
            terms: 2,
            lambda: 0.1,
            samples_per_pair: 2000,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            viewpoint_plane_axis: "z".to_string(),
            regularization: VignettingRegularization::default(),
            saturation_threshold: 0.999,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        let chromatic = estimate_vignetting(&chromatic_ctx).unwrap().by_lens_group["lg0"];
        // The corrected samples are the same by construction.
        assert!(
            (chromatic.b1 - uniform.b1).abs() < 1e-6,
            "corrected luma must keep the fit stable: chromatic={chromatic:?} uniform={uniform:?}"
        );
        assert!(
            (chromatic.b2 - uniform.b2).abs() < 1e-6,
            "corrected luma must keep the fit stable: chromatic={chromatic:?} uniform={uniform:?}"
        );
        // And the recovered coefficients still match the scene's stored
        // log-transmission polynomial (the scene darkens by exp(0.8 r^2),
        // so the stored convention fits b1 = -0.8).
        assert!((chromatic.b1 + 0.8).abs() < 0.15, "chromatic={chromatic:?}");
    }

    /// Accumulate the same normal equations the image sampler builds, from
    /// synthetic `(ra, rb)` radius pairs and a known stored polynomial
    /// `P(r) = p0·r² + p1·r⁴` (stored P = ln transmission, so
    /// `y_rhs = P(ra) - P(rb)` for a uniform scene, matching the sampler's
    /// `ln(ga·la) - ln(gb·lb)`). Deterministic LCG noise.
    fn synthetic_system(
        n: usize,
        r_lo: f64,
        r_hi: f64,
        p_true: [f64; 2],
        noise_amp: f64,
        mut seed: u64,
    ) -> (nalgebra::DMatrix<f64>, nalgebra::DVector<f64>) {
        let k = 2usize;
        let mut ata = nalgebra::DMatrix::zeros(k, k);
        let mut atb = nalgebra::DVector::zeros(k);
        let p = |r: f64| p_true[0] * r * r + p_true[1] * r.powi(4);
        for _ in 0..n {
            let ra = r_lo + rand_f64(&mut seed) * (r_hi - r_lo);
            let rb = r_lo + rand_f64(&mut seed) * (r_hi - r_lo);
            let y = p(ra) - p(rb) + noise_amp * (2.0 * rand_f64(&mut seed) - 1.0);
            let row = [ra * ra - rb * rb, ra.powi(4) - rb.powi(4)];
            for i in 0..k {
                atb[i] += row[i] * y;
                for j in 0..k {
                    ata[(i, j)] += row[i] * row[j];
                }
            }
        }
        (ata, atb)
    }

    fn stored_p(b: [f64; 3], r: f64) -> f64 {
        let r2 = r * r;
        b[0] * r2 + b[1] * r2 * r2 + b[2] * r2 * r2 * r2
    }

    fn max_abs_grid_slope(b: [f64; 3], r_min: f64) -> f64 {
        (0..REG_GRID_POINTS)
            .map(|i| {
                let r = r_min + (1.0 - r_min) * (i as f64) / ((REG_GRID_POINTS - 1) as f64);
                reg_slope(b, 3, r).abs()
            })
            .fold(0.0, f64::max)
    }

    /// Well-conditioned recovery (full pinhole radius range, decent sample
    /// count): the default regularizers must leave the fit essentially
    /// unchanged and the recovery must hold with and without noise.
    #[test]
    fn regularizers_keep_well_conditioned_fit_unchanged() {
        let lambda = 0.1;
        let r_min = 0.0;
        let clean = synthetic_system(2000, 0.0, 1.0, [-0.8, 0.0], 0.0, 42);
        let noisy = synthetic_system(2000, 0.0, 1.0, [-0.8, 0.0], 0.15, 43);
        let off = VignettingRegularization {
            anchor_min_radius_weight: 0.0,
            smoothness_weight: 0.0,
            monotone_weight: 0.0,
            endlimit: 0.0,
            endlimit_weight: 0.0,
        };
        for (name, (ata, atb)) in [("clean", clean), ("noisy", noisy)] {
            let b_off = solve_group_with_regularizers(&ata, &atb, 2, lambda, &off, r_min).unwrap();
            let b_def = solve_group_with_regularizers(
                &ata,
                &atb,
                2,
                lambda,
                &VignettingRegularization::default(),
                r_min,
            )
            .unwrap();
            // Recovery: stored b ~ (-0.8, 0) (transmission exp(-0.8 r^2)).
            assert!(
                (b_off[0] + 0.8).abs() < 0.1,
                "{name}: unregularized b0={} not near -0.8",
                b_off[0]
            );
            // Defaults move a well-conditioned fit only marginally.
            assert!(
                (b_def[0] - b_off[0]).abs() < 0.02 && (b_def[1] - b_off[1]).abs() < 0.02,
                "{name}: default reg moved the fit: off={b_off:?} def={b_def:?}"
            );
        }
    }

    /// A fit that brightens toward the corners (positive stored slope on the
    /// outer part of the curve — physically impossible vignetting) is pulled
    /// back to monotone by the hinge, deterministically.
    #[test]
    fn monotone_hinge_fixes_non_monotone_fit() {
        // Stored P(r) = -1.2 r^2 + 2.2 r^4: falling to r~0.52 then rising;
        // slope at r=1 is +6.4. Samples restricted to the outer band
        // (fisheye-like annulus).
        let lambda = 0.1;
        let r_min = 0.55;
        let (ata, atb) = synthetic_system(400, r_min, 1.0, [-1.2, 2.2], 0.0, 7);
        let off = VignettingRegularization {
            anchor_min_radius_weight: 0.0,
            smoothness_weight: 0.0,
            monotone_weight: 0.0,
            endlimit: 0.0,
            endlimit_weight: 0.0,
        };
        let b_off = solve_group_with_regularizers(&ata, &atb, 2, lambda, &off, r_min).unwrap();
        assert!(
            stored_p(b_off, 1.0) - stored_p(b_off, 0.7) > 0.5,
            "fixture broken: expected a clearly rising outer segment, P={b_off:?}"
        );
        let b_def = solve_group_with_regularizers(
            &ata,
            &atb,
            2,
            lambda,
            &VignettingRegularization::default(),
            r_min,
        )
        .unwrap();
        let slope_off = max_abs_grid_slope(b_off, r_min);
        let slope_def = max_abs_grid_slope(b_def, r_min);
        assert!(
            slope_def < slope_off * 0.2,
            "hinge did not flatten the rising segment: off={slope_off} def={slope_def}"
        );
        assert!(
            slope_def < 0.75,
            "residual positive slope too large: {slope_def}"
        );
    }

    /// Fisheye-like case: samples only exist in an outer annulus, so the
    /// unregularized fit freely places T(r_min) far from 1; the min-radius
    /// anchor pins the curve at the innermost sampled radius (T = 1 there).
    #[test]
    fn min_radius_anchor_pins_fisheye_center() {
        let lambda = 0.0; // isolate the anchor from the ridge
        let r_min = 0.55;
        let (ata, atb) = synthetic_system(12, r_min, 0.75, [-1.0, 0.0], 0.0, 11);
        let no_anchor = VignettingRegularization {
            anchor_min_radius_weight: 0.0,
            smoothness_weight: 0.0,
            monotone_weight: 0.0,
            endlimit: 0.0,
            endlimit_weight: 0.0,
        };
        let b_off =
            solve_group_with_regularizers(&ata, &atb, 2, lambda, &no_anchor, r_min).unwrap();
        assert!(
            stored_p(b_off, r_min) < -0.25,
            "fixture broken: expected the unanchored fit to sit well below T=1 at r_min, P={b_off:?}"
        );
        let b_def = solve_group_with_regularizers(
            &ata,
            &atb,
            2,
            lambda,
            &VignettingRegularization::default(),
            r_min,
        )
        .unwrap();
        assert!(
            stored_p(b_def, r_min).abs() < 0.05,
            "anchor did not pin T(r_min)~=1: P(r_min)={}",
            stored_p(b_def, r_min)
        );
    }

    /// The endlimit floor: a fit claiming less than quarter-brightness
    /// transmission at the corner is lifted back toward the floor.
    #[test]
    fn endlimit_floor_enforced() {
        // Stored P(1) = -1.9 < ln(0.25) = -1.386 (T(1) ~ 0.15 < 0.25), and
        // inside the solver's +-2.0 coefficient clamp.
        let lambda = 0.0;
        let (ata, atb) = synthetic_system(600, 0.0, 1.0, [-1.9, 0.0], 0.0, 5);
        let off = VignettingRegularization {
            anchor_min_radius_weight: 0.0,
            smoothness_weight: 0.0,
            monotone_weight: 0.0,
            endlimit: 0.0,
            endlimit_weight: 0.0,
        };
        let b_off = solve_group_with_regularizers(&ata, &atb, 2, lambda, &off, 0.0).unwrap();
        assert!(
            stored_p(b_off, 1.0) < -1.8,
            "fixture broken: expected T(1) below the floor, P={b_off:?}"
        );
        let b_def = solve_group_with_regularizers(
            &ata,
            &atb,
            2,
            lambda,
            &VignettingRegularization::default(),
            0.0,
        )
        .unwrap();
        let floor = 0.25f64.ln();
        assert!(
            stored_p(b_def, 1.0) > floor - 0.2,
            "endlimit did not lift the outer transmission: P(1)={} (floor {floor})",
            stored_p(b_def, 1.0)
        );
        assert!(
            stored_p(b_def, 1.0) > stored_p(b_off, 1.0) + 0.3,
            "endlimit had no measurable effect"
        );
    }

    /// The near-saturation exclusion threshold: at the default 0.999 a fully
    /// white image pair yields no usable samples (all skipped), while a
    /// disabled threshold (>= 1) lets the solve proceed.
    #[test]
    fn saturation_threshold_skips_clipped_samples() {
        let w = 32u32;
        let h = 32u32;
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
        let images = vec![
            image::DynamicImage::ImageRgba8(img.clone()),
            image::DynamicImage::ImageRgba8(img),
        ];
        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 40.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(40.0)),
            ca: None,
            translation: None,
        };
        let yaw = 0.2f64;
        let (s, c) = yaw.sin_cos();
        let cam1 = CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: 40.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(40.0)),
            ca: None,
            translation: None,
        };
        let cameras = vec![cam, cam1];
        let gains = vec![crate::photometric::exposure::ImageGain::default(); 2];
        let empty_masks = BTreeMap::new();
        let mk_ctx = |sat: f64| VignettingEstimationContext {
            images: &images,
            cameras: &cameras,
            masks: &empty_masks,
            gains: &gains,
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            enabled: true,
            terms: 2,
            lambda: 0.1,
            samples_per_pair: 300,
            input_decode: crate::color::InputDecodePolicy::AssumeSRGB,
            viewpoint_plane_axis: "z".to_string(),
            regularization: VignettingRegularization::default(),
            saturation_threshold: sat,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        let skipped = estimate_vignetting(&mk_ctx(0.999)).unwrap();
        assert!(
            skipped
                .warnings
                .iter()
                .any(|wn| wn.contains("insufficient overlap samples")),
            "expected all-white samples to be excluded at the default threshold: {:?}",
            skipped.warnings
        );
        let allowed = estimate_vignetting(&mk_ctx(2.0)).unwrap();
        assert!(allowed.warnings.is_empty(), "{:?}", allowed.warnings);
        assert!(allowed.by_lens_group["lg0"].enabled);
    }

    /// A bright RAW scene whose post-WB channel clip levels sit above 1.0 ([2.0, 1.0, 1.5]) has a
    /// large radius-correlated band of VALID samples above the historical
    /// global 0.999 threshold — excluding them destroys the vignetting fit
    /// (measured b1 0.0 vs truth −0.8). With the
    /// per-channel clip levels from the RAW decode the exclusion scales per
    /// channel and the fit recovers the truth.
    #[test]
    fn sensor_clip_levels_rescue_the_bright_raw_vignetting_fit() {
        let w = 48u32;
        let h = 48u32;
        // Post-WB sensor clip levels for the synthetic RAW decode
        // (green-normalized WB factors; daylight red > 1).
        let clips = [2.0f64, 1.0, 1.5];
        let truth_b1 = -0.8f64;
        // Scene radiance that puts red/blue inside the bright band the
        // global threshold would exclude (above 0.999, below the sensor
        // clip): red 1.4 < 0.999*2.0, blue 1.05 < 0.999*1.5, green 0.6.
        let scene = [1.4f32, 0.6, 1.05];
        let vignette = |r: f64| (truth_b1 * r * r).exp();

        let mk_img = |cam: &CameraPose| {
            let mut buf = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    let r = radius_norm_for_pixel(cam, w, h, x as f64, y as f64);
                    let t = vignette(r) as f32;
                    buf.push(scene[0] * t);
                    buf.push(scene[1] * t);
                    buf.push(scene[2] * t);
                }
            }
            image::DynamicImage::ImageRgb32F(
                image::ImageBuffer::<image::Rgb<f32>, Vec<f32>>::from_raw(w, h, buf).unwrap(),
            )
        };

        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 40.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(40.0)),
            ca: None,
            translation: None,
        };
        let yaw = 0.2f64;
        let (s, c) = yaw.sin_cos();
        let cam1 = CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: 40.0,
            lens: Some(crate::lens::LensParams::from_image_size_default(w, h).with_focal_px(40.0)),
            ca: None,
            translation: None,
        };
        let images = vec![mk_img(&cam), mk_img(&cam1)];
        let cameras = vec![cam, cam1];
        let gains = vec![crate::photometric::exposure::ImageGain::default(); 2];
        let empty_masks = BTreeMap::new();

        macro_rules! mk_ctx {
            ($levels:expr, $clipping:expr) => {
                VignettingEstimationContext {
                    images: &images,
                    cameras: &cameras,
                    masks: &empty_masks,
                    gains: &gains,
                    image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
                    enabled: true,
                    terms: 2,
                    lambda: 0.1,
                    // Few enough that the dark corners alone cannot carry the fit.
                    samples_per_pair: 60,
                    input_decode: crate::color::InputDecodePolicy::AssumeLinear,
                    viewpoint_plane_axis: "z".to_string(),
                    regularization: VignettingRegularization::default(),
                    saturation_threshold: 0.999,
                    sensor_clip_levels: $levels,
                    sensor_clipping: $clipping,
                }
            };
        }

        // Without the clip levels the default threshold excludes every
        // bright-band sample: the solve cannot see the vignetting signal.
        let legacy = estimate_vignetting(&mk_ctx!(None, None)).unwrap();
        assert!(
            legacy
                .warnings
                .iter()
                .any(|wn| wn.contains("insufficient overlap samples")),
            "expected the global 0.999 threshold to exclude the bright band: {:?}",
            legacy.warnings
        );

        // With the RAW clip levels the bright band survives exclusion and
        // the truth b1 is recovered.
        let levels = vec![Some(clips), Some(clips)];
        let fixed = estimate_vignetting(&mk_ctx!(Some(levels.as_slice()), None)).unwrap();
        assert!(
            fixed.warnings.is_empty(),
            "clip-aware exclusion should keep the bright band: {:?}",
            fixed.warnings
        );
        let unclipped = std::sync::Arc::new(crate::raw::SensorClipping(
            image::GrayImage::new(w, h),
            false,
        ));
        let maps = [Some(unclipped.clone()), Some(unclipped)];
        let sensor_fit = estimate_vignetting(&mk_ctx!(None, Some(&maps))).unwrap();
        assert!(sensor_fit.warnings.is_empty());
        assert_eq!(
            sensor_fit.by_lens_group["lg0"].b1,
            fixed.by_lens_group["lg0"].b1
        );
        let b1 = fixed.by_lens_group["lg0"].b1;
        println!(
            "bright-RAW vignetting rescue: legacy warnings={:?} clip-aware b1={b1} (truth {truth_b1})",
            legacy.warnings
        );
        assert!(
            (b1 - truth_b1).abs() < 0.1,
            "clip-aware fit should recover b1={truth_b1}, got {b1}"
        );
    }
}
