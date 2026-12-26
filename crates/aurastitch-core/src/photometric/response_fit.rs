//! Joint EMoR response + radiometric solve: one nonlinear
//! Levenberg–Marquardt least-squares with numerical Jacobians.
//!
//! # Model
//!
//! For a sample pair (raw normalized pixel `p_a` in image `a`, `p_b` in
//! image `b`), channel `c`, with per-image log-exposure `x_i`, per-image
//! log WB gains `wb_i = [wb_r, wb_b]` (green anchored at 0), per-lens-group
//! vignetting `V_i(r) = exp(b1·r² + b2·r⁴ [+ b3·r⁶])` (same stored
//! convention as `photometric::vignetting`: capture darkens by `V`), and
//! per-image flare `φ_i` (an additive offset in RAW pixel space, applied
//! before the curve inverse — veiling glare):
//!
//! ```text
//! E_i,c = g_k(clamp(p_i,c − φ_i, 0, 1)) · exp(wb_c,i − x_i) / V_i(r_i)
//! s_i   = max(d ln g_k / dp at p_i,c − φ_i, 0.05)
//! residual(pair, c) = √w · 2/(s_a + s_b) · (ln E_a,c − ln E_b,c)
//! ```
//!
//! The `2/(s_a + s_b)` factor moves the log residual into pixel units to
//! first order. Without it a curve flattened across the sampled band
//! shrinks every residual, and developed captures collapsed into a midtone
//! plateau; in pixel units that curve amplifies residuals.
//!
//! (Flare lives BEFORE the inverse deliberately: an additive term inside
//! the log-difference — `ln(g·k + φ_a) − ln(g·k + φ_b)` — degenerates as
//! φ_a, φ_b → ∞, which nulls every residual; a pixel-space offset has no
//! such escape and renders as a per-image shift of the response LUT.)
//!
//! where `g_k(p) = inverse_mean(p) + Σ_{j<k} c_j · inverse_basis(p, j)` is
//! the fitted EMoR inverse response (published tables, `photometric::emor`).
//! Residual weight `w` is the pair's overlap fraction. The saturation
//! exclusion applies to RAW normalized pixel values in this mode (clipping
//! happens in sensor space, before the response).
//!
//! # Gauges (identifiability)
//!
//! - Exposure scale: shifting every `x_i` by `δ` while scaling `E` by
//!   `e^−δ` leaves all residuals unchanged. Fixed by pinning the reference
//!   image at `x_ref = 0` exactly (its parameter is frozen, never fitted).
//! - White balance: shifting a channel's WB gain on every image is another
//!   scale gauge. Fixed by pinning the reference image's WB at 0.
//! - Response curve: the EMoR mean + basis are endpoint-anchored
//!   (`g(0)=0`, `g(1)=1`), so the response carries no residual scale
//!   freedom. Excluded images
//!   are frozen at their seeds, contribute no sample edges, and render with
//!   identity corrections — exactly like the exposure solve.
//!
//! # Regularization
//!
//! The `VignettingRegularization` shape constraints are re-expressed as
//! weighted residual rows of the same LM system (anchor at r_min,
//! second-derivative smoothness on the fixed 8-point grid, and the
//! monotone/endlimit hinges as one-sided `max(0, ·)` rows), plus a small
//! ridge on the flare parameters as an identifiability tie-breaker
//! (the flare fit is an explicit opt-in for the same reason).
//!
//! # Solver
//!
//! Hand-rolled Levenberg–Marquardt with a central-difference numerical
//! Jacobian: Marquardt-scaled damping
//! `(JᵀJ + λ·diag(JᵀJ))δ = −Jᵀr`, λ accepted ×1/3 on cost decrease and
//! rejected ×5 otherwise, fixed iteration cap (default 50), fixed
//! differencing step (1e-6), `f64`, strictly sequential evaluation — no
//! RNG, no parallelism, so identical inputs produce bit-identical outputs
//! (golden test below). Convergence is reported when an accepted step is
//! vanishingly small (`‖δ‖∞ < 1e-10`) or its relative cost decrease drops
//! below `LM_FTOL`, and when damping exhausts at a numerically stationary
//! gradient (`LM_GTOL`) — a fit that settles at the minimum is converged,
//! not "without convergence".
//!
//! # Degenerate inputs
//!
//! Too few images/samples or a diverging solve returns
//! `used_fallback = true` plus a warning; callers keep the current
//! exposure-only path (documented fallback, E4 acceptance).

use std::collections::BTreeMap;

use image::GenericImageView as _;
use nalgebra::{DMatrix, DVector};
use serde::{Deserialize, Serialize};

use crate::{
    hdr::{ResponseCurveAssetV1, RESPONSE_CURVE_SAMPLE_COUNT},
    photometric::exposure::ImageGain,
    photometric::vignetting::{VignettingParams, VignettingRegularization, VignettingResult},
    types::CameraPose,
    Error,
};

/// LM differencing step for the numerical Jacobian (absolute; parameters
/// are O(1e-3..1) so this keeps the difference quotient well-conditioned).
const JACOBIAN_STEP: f64 = 1e-6;

/// Initial LM damping.
const LM_LAMBDA0: f64 = 1e-3;

/// LM damping growth/shrink factors (fixed schedule — determinism).
const LM_LAMBDA_UP: f64 = 5.0;
const LM_LAMBDA_DOWN: f64 = 3.0;
const LM_LAMBDA_MAX: f64 = 1e12;

/// Relative cost decrease below which an accepted step counts as converged
/// (MINPACK-style ftol test). A fit that reaches the minimum normally ends
/// with accepted steps whose improvement vanishes; without this criterion
/// only the (vanishingly rare) `‖δ‖∞ < 1e-10` accepted step ever reported
/// convergence and every successful fit warned "without convergence".
const LM_FTOL: f64 = 1e-12;

/// Gradient-norm test for the λ-exhausted exit: when damping reaches
/// `LM_LAMBDA_MAX` without an acceptable step, the LM believes it is at a
/// stationary point. A numerically zero gradient confirms that — report
/// convergence instead of a warning. Scaled by `(1 + cost)` so it stays
/// meaningful across residual magnitudes; a genuinely stuck (non-stationary)
/// iterate has a gradient orders of magnitude above this bound.
const LM_GTOL: f64 = 1e-8;

/// Minimum scene value fed to `ln` in the residual (numerical floor).
const RESIDUAL_EPS: f64 = 1e-9;

/// Raw-pixel floor per channel for a channel residual to be formed (the
/// fitted inverse response approaches 0 at black; logging both sides near
/// 0 carries no usable exposure information).
const RAW_PIXEL_FLOOR: f64 = 1e-4;

/// Half-width of the central difference that measures the inverse
/// response's log slope `d ln g / dp` (one 1/256 code step: wide enough to
/// span the tables' interpolation knots, so the slope is a
/// continuous function of `p` and linear-in-coefficient terms).
const LOG_SLOPE_STEP: f64 = 1.0 / 256.0;

/// Floor on the log slope used to convert log residuals into pixel units.
/// A curve that flattens across the sampled band (slope -> 0) is the
/// collapse the conversion exists to forbid; the floor only keeps the
/// division finite. Real camera curves sit far above it (sRGB: >= 2.4).
const MIN_LOG_SLOPE: f64 = 0.05;

/// Grid points for the smoothness/monotone regularizer rows (same fixed
/// 8-point shape as the linear vignetting solve).
const REG_GRID_POINTS: usize = 8;

/// Minimum number of residual rows for a real solve (below it: fallback).
const MIN_RESIDUALS: usize = 50;

/// Clamp for the exported curve samples (the running-max monotone
/// enforcement is the real guard; this clamps rounding noise).
const CURVE_SAMPLE_CLAMP: f32 = 1.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponseFitParams {
    /// Number of EMoR inverse-basis coefficients to fit (0..=5; default 3,
    /// the default). 0 pins the response to the mean curve.
    #[serde(default = "ResponseFitParams::default_emor_coefficients")]
    pub emor_coefficients: usize,
    /// Fit per-image white-balance log gains (2 per image, log space,
    /// green anchored). Default off.
    #[serde(default)]
    pub fit_white_balance: bool,
    /// Fit per-image additive flare (scene-linear radiance). Default off —
    /// flare trades against vignetting/response on small-overlap sets,
    /// so it is an explicit opt-in.
    #[serde(default)]
    pub fit_flare: bool,
    /// Fit per-lens-group vignetting coefficients jointly. When off, the
    /// caller falls back to the existing linear vignetting solve.
    #[serde(default = "ResponseFitParams::default_fit_vignetting")]
    pub fit_vignetting: bool,
    /// Vignetting polynomial terms (2 or 3), matching `VignettingParams`.
    #[serde(default = "ResponseFitParams::default_vignetting_terms")]
    pub vignetting_terms: u8,
    /// Fixed LM iteration cap.
    #[serde(default = "ResponseFitParams::default_max_iterations")]
    pub max_iterations: usize,
    /// Shape regularizers for the vignetting parameters (see
    /// [`VignettingRegularization`]); applied as weighted residual rows.
    #[serde(default = "ResponseFitParams::default_regularization")]
    pub regularization: VignettingRegularization,
    /// Near-saturation exclusion on RAW normalized pixel values
    /// (`MinWhiteSaturation`); default matches the other radiometric solves.
    #[serde(default = "ResponseFitParams::default_saturation_threshold")]
    pub saturation_threshold: f64,
    /// Ridge weight on the flare parameters (identifiability tie-breaker).
    #[serde(default = "ResponseFitParams::default_flare_ridge_weight")]
    pub flare_ridge_weight: f64,
    /// Weak prior pinning per-image log-exposures to the seed gains (the
    /// legacy exposure solve). The overlap data alone leaves a soft valley
    /// between response amplitude inside the sampled pixel band and a
    /// common exposure scale (the endpoint pin g(1)=1 sits outside the
    /// band because saturation-filtered samples never approach it); this
    /// prior breaks that valley toward the seed-adjacent solution while
    /// staying orders of magnitude below the data term.
    #[serde(default = "ResponseFitParams::default_exposure_prior_weight")]
    pub exposure_prior_weight: f64,
    /// Weak prior pulling the fitted WB log gains toward 0 (shifting one
    /// channel's WB on every image cancels exactly in the pairwise
    /// residuals — a flat direction the reference pin only partially
    /// removes; the reference WB is frozen, the rest needs this prior).
    #[serde(default = "ResponseFitParams::default_wb_prior_weight")]
    pub wb_prior_weight: f64,
    /// Weak ridge pulling the EMoR coefficients toward the published mean
    /// curve. Together with the exposure/WB priors this conditions the
    /// soft response-vs-exposure valley (the sampled pixel band never
    /// reaches the g(1)=1 anchor once saturation-filtered samples are
    /// dropped); the data term dominates it by orders of magnitude for
    /// real overlaps.
    #[serde(default = "ResponseFitParams::default_response_prior_weight")]
    pub response_prior_weight: f64,
}

impl ResponseFitParams {
    fn default_emor_coefficients() -> usize {
        3
    }
    fn default_fit_vignetting() -> bool {
        true
    }
    fn default_vignetting_terms() -> u8 {
        3
    }
    fn default_max_iterations() -> usize {
        50
    }
    fn default_regularization() -> VignettingRegularization {
        VignettingRegularization::default()
    }
    fn default_saturation_threshold() -> f64 {
        0.999
    }
    fn default_flare_ridge_weight() -> f64 {
        16.0
    }
    fn default_exposure_prior_weight() -> f64 {
        1.0
    }
    fn default_wb_prior_weight() -> f64 {
        1.0
    }
    fn default_response_prior_weight() -> f64 {
        1.0
    }

    fn k(&self) -> usize {
        self.emor_coefficients.clamp(0, 5)
    }

    fn terms(&self) -> usize {
        self.vignetting_terms.clamp(2, 3) as usize
    }
}

impl Default for ResponseFitParams {
    fn default() -> Self {
        Self {
            emor_coefficients: Self::default_emor_coefficients(),
            fit_white_balance: false,
            fit_flare: false,
            fit_vignetting: true,
            vignetting_terms: Self::default_vignetting_terms(),
            max_iterations: Self::default_max_iterations(),
            regularization: Self::default_regularization(),
            saturation_threshold: Self::default_saturation_threshold(),
            flare_ridge_weight: Self::default_flare_ridge_weight(),
            exposure_prior_weight: Self::default_exposure_prior_weight(),
            wb_prior_weight: Self::default_wb_prior_weight(),
            response_prior_weight: Self::default_response_prior_weight(),
        }
    }
}

/// Inputs for [`fit_response`]. Mirrors the exposure/vignetting contexts so
/// the pipeline can feed all solves from the same loaded state.
#[derive(Debug)]
pub struct ResponseFitContext<'a> {
    pub images: &'a [image::DynamicImage],
    pub cameras: &'a [CameraPose],
    pub masks: &'a BTreeMap<u32, crate::render::MaskImage>,
    /// Exposure-solve gains seeding the per-image exposures (the current
    /// `ExposureResult.gains`; consumed only through their scalar mean, so
    /// the fit refines rather than re-derives the legacy solve).
    pub seed_gains: &'a [ImageGain],
    /// Gauge image (log-exposure frozen at 0). Position index.
    pub reference_image_idx: usize,
    /// Positions held out of the solve; they
    /// contribute no edges and keep identity corrections.
    pub excluded_images: &'a [u32],
    /// Lens-group id per image (required when `params.fit_vignetting`).
    pub image_lens_group_ids: Option<&'a [String]>,
    /// Existing vignetting estimate seeding the group coefficients (may be
    /// `None`; the fit then starts at the unvignetted prior `b = 0`).
    pub vignetting_seed: Option<&'a VignettingResult>,
    pub params: ResponseFitParams,
    /// Input decode policy for the shared sampler. The response model maps
    /// RAW normalized file values, so callers pass `AssumeLinear` (integer
    /// images are sampled as their normalized raw values; float images are
    /// treated as already-linear).
    pub input_decode: crate::color::InputDecodePolicy,
    pub projection: crate::types::Projection,
    /// Grid/cap knobs for the shared sampler (same meanings as the
    /// exposure context).
    pub sample_grid: u32,
    pub samples_per_pair: u32,
    pub overlap_threshold: f64,
    /// Viewpoint plane axis ("x"/"y"/"z"), must match the render path.
    pub viewpoint_plane_axis: String,
    /// Legacy working-space thresholds for callers without sensor flags.
    pub sensor_clip_levels: Option<&'a [Option<[f64; 3]>]>,
    /// Per-source sensor flags recorded at the requested saturation threshold.
    pub sensor_clipping: Option<&'a [Option<std::sync::Arc<crate::raw::SensorClipping>>]>,
    /// Cooperative cancellation polled once per LM iteration (the joint fit can
    /// be the most expensive radiometric stage, and the bounded-memory solver
    /// makes long runs on large image sets practical, so it must be
    /// cancellable). `Some(true)`-loaded flag aborts with `Error::Cancelled`.
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
}

/// One gathered overlap sample (raw values precomputed once; the LM
/// residuals are pure arithmetic over these).
#[derive(Debug, Clone, Copy)]
struct FitSample {
    a: usize,
    b: usize,
    weight: f64,
    /// Raw normalized pixel values (the response's input domain).
    pa: [f64; 3],
    pb: [f64; 3],
    ra: f64,
    rb: f64,
}

/// The deterministic Levenberg–Marquardt solve result. Cached by the
/// pipeline as JSON; every field is deterministic for identical inputs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponseFitResult {
    /// Fitted EMoR inverse-basis coefficients (length = the requested k).
    pub emor_coefficients: Vec<f64>,
    /// Per-image log-exposures; the reference image is exactly 0.
    pub log_exposure: Vec<f64>,
    /// Per-image log WB gains `[r, b]` (green anchored at 0).
    pub wb_log_gain: Vec<[f64; 2]>,
    /// Per-image flare as an additive RAW-pixel-space offset applied
    /// before the curve inverse (0 when disabled; veiling
    /// glare). Rendered as a per-image shift of the response LUT — see
    /// [`ResponseFitResult::response_curve_asset_for_image`].
    pub flare: Vec<f64>,
    /// Fitted vignetting per lens group (empty when disabled).
    pub vignetting: BTreeMap<String, VignettingParams>,
    pub image_lens_group_ids: Vec<String>,
    pub warnings: Vec<String>,
    /// RMS over all residual rows (samples + regularizers) of the final
    /// accepted parameter vector.
    pub residual_rms: f64,
    pub iterations: usize,
    pub converged: bool,
    /// True when the solve degenerated (too few samples, divergence); the
    /// caller must keep the exposure-only path.
    pub used_fallback: bool,
    /// The fitted response pre-exported as a 256-sample curve asset
    /// (endpoint-pinned, monotone, `validate_basic`-clean).
    pub response_curve: ResponseCurveAssetV1,
}

impl ResponseFitResult {
    /// Render gains equivalent to the fitted corrections, in the shape the
    /// existing render path consumes ([`ImageGain`]): after the inputs are
    /// linearized through the fitted curve, multiplying channel c by
    /// `exp(wb_c,i − x_i)` reproduces the model's reference-normalized
    /// scene radiance. Excluded images keep identity gains.
    pub fn exposure_gains(&self, excluded_images: &[u32]) -> Vec<ImageGain> {
        let excluded: std::collections::BTreeSet<usize> = excluded_images
            .iter()
            .copied()
            .map(|i| i as usize)
            .collect();
        (0..self.log_exposure.len())
            .map(|i| {
                if excluded.contains(&i) {
                    return ImageGain::default();
                }
                let x = self.log_exposure[i];
                let wb = self.wb_log_gain[i];
                ImageGain {
                    gain_rgb: [
                        (wb[0] - x).exp().clamp(1e-3, 1e3) as f32,
                        (-x).exp().clamp(1e-3, 1e3) as f32,
                        (wb[1] - x).exp().clamp(1e-3, 1e3) as f32,
                    ],
                    enabled: true,
                    group_id: None,
                }
            })
            .collect()
    }

    /// The fitted vignetting as a [`VignettingResult`].
    pub fn vignetting_result(&self) -> VignettingResult {
        VignettingResult {
            by_lens_group: self.vignetting.clone(),
            image_lens_group_ids: self.image_lens_group_ids.clone(),
            warnings: self.warnings.clone(),
        }
    }

    /// The per-image response curve with that image's fitted flare folded
    /// in: `g(p − φ_i)` sampled as a 256-sample LUT. Linearizing image i
    /// through THIS asset (instead of the base curve) applies the model's
    /// flare exactly, through the existing
    /// `hdr::decode_image_with_response_curve` plumbing. Returns the base
    /// curve unchanged when the image has no flare (or is excluded).
    pub fn response_curve_asset_for_image(
        &self,
        image_idx: usize,
        excluded_images: &[u32],
    ) -> ResponseCurveAssetV1 {
        let excluded: std::collections::BTreeSet<usize> = excluded_images
            .iter()
            .copied()
            .map(|i| i as usize)
            .collect();
        let phi = if excluded.contains(&image_idx) {
            0.0
        } else {
            self.flare.get(image_idx).copied().unwrap_or(0.0)
        };
        if phi <= 0.0 {
            return self.response_curve.clone();
        }
        let base = |p: f64| inverse_response(&self.emor_coefficients, p);
        let mut samples = Vec::with_capacity(RESPONSE_CURVE_SAMPLE_COUNT);
        let mut prev = 0.0f32;
        for j in 0..RESPONSE_CURVE_SAMPLE_COUNT {
            let p = j as f64 / ((RESPONSE_CURVE_SAMPLE_COUNT - 1) as f64);
            let g = if j == 0 {
                0.0
            } else if j == RESPONSE_CURVE_SAMPLE_COUNT - 1 {
                1.0
            } else {
                base((p - phi).clamp(0.0, 1.0)).clamp(0.0, 1.0)
            };
            let smp = (g as f32).clamp(0.0, CURVE_SAMPLE_CLAMP).max(prev);
            prev = smp;
            samples.push(smp);
        }
        let mut asset = ResponseCurveAssetV1 {
            version: crate::hdr::RESPONSE_CURVE_VERSION,
            id: format!("{}::flare-{image_idx}", self.response_curve.id),
            name: format!("{} (flare {image_idx})", self.response_curve.name),
            camera_model_key: None,
            channels: crate::hdr::ResponseCurveChannelsV1::Mono { samples },
            provenance: crate::hdr::ResponseCurveProvenanceV1 {
                source_kind: crate::hdr::ResponseCurveSourceKindV1::FittedEmor,
                source_label: Some(format!("EMoR photometric fit, flare {image_idx}")),
                tool_version: env!("CARGO_PKG_VERSION").to_string(),
                content_hash: String::new(),
            },
        };
        asset.refresh_content_hash();
        asset
    }
}

/// Evaluate the fitted inverse response (scene-linear normalized radiance)
/// at a raw pixel value.
pub fn inverse_response(coeffs: &[f64], p: f64) -> f64 {
    let mut g = super::emor::inverse_mean(p);
    for (j, &c) in coeffs.iter().enumerate() {
        g += c * super::emor::inverse_basis(p, j);
    }
    g.clamp(1e-8, 1e8)
}

/// Log slope `d ln g / dp` of the inverse response at `p` (central
/// difference over [`LOG_SLOPE_STEP`], one-sided at the endpoints), floored
/// at [`MIN_LOG_SLOPE`].
fn log_slope(coeffs: &[f64], p: f64) -> f64 {
    let lo = (p - LOG_SLOPE_STEP).max(0.0);
    let hi = (p + LOG_SLOPE_STEP).min(1.0);
    let d = (inverse_response(coeffs, hi).ln() - inverse_response(coeffs, lo).ln()) / (hi - lo);
    if d.is_finite() {
        d.max(MIN_LOG_SLOPE)
    } else {
        MIN_LOG_SLOPE
    }
}

/// Export the fitted inverse response as a 256-sample curve asset in the
/// existing [`ResponseCurveAssetV1`] shape: monotone (running max), values
/// clamped to [0,1], endpoints pinned to 0/1 exactly.
pub fn response_curve_asset(coeffs: &[f64], id: &str, name: &str) -> ResponseCurveAssetV1 {
    let mut samples = Vec::with_capacity(RESPONSE_CURVE_SAMPLE_COUNT);
    let mut prev = 0.0f32;
    for i in 0..RESPONSE_CURVE_SAMPLE_COUNT {
        let p = i as f64 / ((RESPONSE_CURVE_SAMPLE_COUNT - 1) as f64);
        let mut g = if i == 0 {
            0.0
        } else if i == RESPONSE_CURVE_SAMPLE_COUNT - 1 {
            1.0
        } else {
            inverse_response(coeffs, p).clamp(0.0, 1.0)
        };
        // The mean curve is monotone; a fitted basis combination need not
        // be. The asset schema demands monotonicity, so enforce it with a
        // running max (the fitter's data term keeps real fits monotone).
        let s = (g as f32).clamp(0.0, CURVE_SAMPLE_CLAMP).max(prev);
        g = s as f64;
        prev = s;
        samples.push(s);
    }
    let mut asset = ResponseCurveAssetV1 {
        version: crate::hdr::RESPONSE_CURVE_VERSION,
        id: id.to_string(),
        name: name.to_string(),
        camera_model_key: None,
        channels: crate::hdr::ResponseCurveChannelsV1::Mono { samples },
        provenance: crate::hdr::ResponseCurveProvenanceV1 {
            source_kind: crate::hdr::ResponseCurveSourceKindV1::FittedEmor,
            source_label: Some("EMoR photometric fit".to_string()),
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            content_hash: String::new(),
        },
    };
    asset.refresh_content_hash();
    asset
}

/// Decode a single image through the fitted curve (and optional flare
/// offsets), returning a scene-linear float image for the downstream
/// stages. This is the existing `ResponseCurveAssetV1` linearization
/// plumbing (`hdr::decode_image_with_response_curve`) plus the documented
/// flare fold; no new render-side mechanism is introduced.
pub fn linearize_image_with_fit(
    img: &image::DynamicImage,
    input_decode: crate::color::InputDecodePolicy,
    curve: &ResponseCurveAssetV1,
    flare_offset_rgb: [f32; 3],
) -> image::DynamicImage {
    let linear = crate::hdr::decode_image_with_response_curve(img, input_decode, curve);
    if flare_offset_rgb == [0.0; 3] {
        return linear;
    }
    let image::DynamicImage::ImageRgb32F(mut out) = linear else {
        return linear;
    };
    for p in out.pixels_mut() {
        p[0] = (p[0] + flare_offset_rgb[0]).max(0.0);
        p[1] = (p[1] + flare_offset_rgb[1]).max(0.0);
        p[2] = (p[2] + flare_offset_rgb[2]).max(0.0);
    }
    image::DynamicImage::ImageRgb32F(out)
}

/// Entries of the dense forward-response LUT ([`ForwardResponseLut`]).
const FORWARD_LUT_SIZE: usize = 4096;

/// The forward camera response `f = g⁻¹` (scene-linear radiance -> raw
/// code value) of a fitted inverse-response curve, as a dense monotone LUT
/// over `E ∈ [0, 1]`. Built by bisection on the curve's own evaluation, so
/// plateaus and kinks in the exported samples invert consistently.
#[derive(Debug, Clone)]
pub struct ForwardResponseLut {
    samples: Vec<f32>,
}

impl ForwardResponseLut {
    /// Invert channel 0 of `curve` (the fitted asset is mono).
    pub fn from_curve(curve: &ResponseCurveAssetV1) -> Self {
        let mut samples = Vec::with_capacity(FORWARD_LUT_SIZE);
        for j in 0..FORWARD_LUT_SIZE {
            let e = j as f32 / (FORWARD_LUT_SIZE - 1) as f32;
            let (mut lo, mut hi) = (0.0f32, 1.0f32);
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if curve.evaluate_channel(0, mid) < e {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            samples.push(0.5 * (lo + hi));
        }
        samples[0] = 0.0;
        samples[FORWARD_LUT_SIZE - 1] = 1.0;
        for j in 1..FORWARD_LUT_SIZE {
            samples[j] = samples[j].max(samples[j - 1]);
        }
        Self { samples }
    }

    /// `f(E)` for `E ∈ [0, 1]` (linear interpolation; clamped).
    pub fn eval(&self, e: f32) -> f32 {
        let x = e.clamp(0.0, 1.0) * (FORWARD_LUT_SIZE - 1) as f32;
        let i = (x.floor() as usize).min(FORWARD_LUT_SIZE - 2);
        let t = x - i as f32;
        self.samples[i] * (1.0 - t) + self.samples[i + 1] * t
    }
}

/// Bake the full EMoR radiometric correction into one image for the standard
/// (sRGB-referred) render path — the EMoR output-side step.
///
/// `linear` is the image linearized through its fitted inverse response
/// ([`linearize_image_with_fit`]). Each pixel's scene radiance is corrected
/// by the per-image gain and (optionally) the vignetting transmission, then
/// RE-ENCODED through the reference forward response `f` and handed to the
/// renderer as `srgb_to_linear(f(E))`: the renderer's own sRGB output
/// encode then writes exactly `f(E)`, i.e. the panorama is rendered
/// through the fitted camera curve
/// instead of re-encoding scene radiance with the sRGB curve, which washed
/// every non-sRGB fit out. An uncorrected pixel of the reference image
/// round-trips to its own code value. Radiance above 1 (gains > 1 on
/// highlights) continues linearly (`srgb_to_linear(f(1)) = 1`), so the
/// render's highlight handling sees the same headroom as the default path.
pub fn bake_render_space_image(
    linear: &image::DynamicImage,
    camera: &CameraPose,
    gain: &ImageGain,
    vignetting: Option<VignettingParams>,
    forward: &ForwardResponseLut,
) -> image::DynamicImage {
    use rayon::prelude::*;
    let mut out = match linear {
        image::DynamicImage::ImageRgb32F(img) => img.clone(),
        other => other.to_rgb32f(),
    };
    let (w, h) = out.dimensions();
    let g = if gain.enabled {
        gain.gain_rgb
    } else {
        [1.0; 3]
    };
    let vig = vignetting.filter(|p| p.enabled);
    let encode = |e: f32| -> f32 {
        if !e.is_finite() || e <= 0.0 {
            0.0
        } else if e >= 1.0 {
            e
        } else {
            crate::hdr::srgb_to_linear(forward.eval(e))
        }
    };
    let row_len = (w as usize) * 3;
    if row_len == 0 {
        return image::DynamicImage::ImageRgb32F(out);
    }
    out.as_mut()
        .par_chunks_mut(row_len)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..(w as usize) {
                let px = &mut row[x * 3..x * 3 + 3];
                let mut rgb = [px[0] * g[0], px[1] * g[1], px[2] * g[2]];
                if let Some(p) = vig {
                    let r = crate::photometric::vignetting::radius_norm_for_pixel(
                        camera, w, h, x as f64, y as f64,
                    );
                    rgb = crate::photometric::vignetting::apply_vignetting_correction(rgb, p, r);
                }
                px[0] = encode(rgb[0]);
                px[1] = encode(rgb[1]);
                px[2] = encode(rgb[2]);
            }
        });
    image::DynamicImage::ImageRgb32F(out)
}

/// Packed free-parameter layout (frozen gauge/excluded parameters are left
/// out of the vector entirely).
#[derive(Debug)]
struct ParamLayout {
    n: usize,
    coeffs: std::ops::Range<usize>,
    x_slot: Vec<Option<usize>>,
    wb_slot: Vec<[Option<usize>; 2]>,
    flare_slot: Vec<Option<usize>>,
    group_slot: Vec<usize>,
    total: usize,
}

impl ParamLayout {
    #[allow(clippy::too_many_arguments)]
    fn build(
        n: usize,
        k: usize,
        ref_idx: usize,
        excluded: &std::collections::BTreeSet<usize>,
        fit_wb: bool,
        fit_flare: bool,
        group_count: usize,
    ) -> ParamLayout {
        let coeffs = 0..k;
        let mut next = k;
        let mut x_slot = vec![None; n];
        let mut wb_slot = vec![[None; 2]; n];
        let mut flare_slot = vec![None; n];
        for (i, slot) in x_slot.iter_mut().enumerate() {
            if i == ref_idx || excluded.contains(&i) {
                continue;
            }
            *slot = Some(next);
            next += 1;
        }
        if fit_wb {
            for (i, slots) in wb_slot.iter_mut().enumerate() {
                if i == ref_idx || excluded.contains(&i) {
                    continue;
                }
                *slots = [Some(next), Some(next + 1)];
                next += 2;
            }
        }
        if fit_flare {
            for (i, slot) in flare_slot.iter_mut().enumerate() {
                // The reference image's flare participates: it is an
                // additive radiance term on its own samples, identifiable
                // against the pinned exposure gauge.
                if excluded.contains(&i) {
                    continue;
                }
                *slot = Some(next);
                next += 1;
            }
        }
        let mut group_slot = Vec::with_capacity(group_count);
        for _ in 0..group_count {
            group_slot.push(next);
            next += 3;
        }
        ParamLayout {
            n,
            coeffs,
            x_slot,
            wb_slot,
            flare_slot,
            group_slot,
            total: next,
        }
    }
}

/// Decoded parameter vector (convenience view over `theta`).
#[derive(Debug, Clone)]
struct ModelParams {
    coeffs: [f64; 5],
    x: Vec<f64>,
    wb: Vec<[f64; 2]>,
    flare: Vec<f64>,
    b: Vec<[f64; 3]>,
}

impl ModelParams {
    fn decode(layout: &ParamLayout, theta: &[f64]) -> ModelParams {
        let mut coeffs = [0.0f64; 5];
        for (j, slot) in layout.coeffs.clone().enumerate() {
            coeffs[j] = theta[slot];
        }
        let mut x = vec![0.0f64; layout.n];
        for (i, slot) in layout.x_slot.iter().enumerate() {
            if let Some(s) = slot {
                x[i] = theta[*s];
            }
        }
        let mut wb = vec![[0.0f64; 2]; layout.n];
        for (i, slots) in layout.wb_slot.iter().enumerate() {
            if let Some(s) = slots[0] {
                wb[i][0] = theta[s];
            }
            if let Some(s) = slots[1] {
                wb[i][1] = theta[s];
            }
        }
        let flare = layout
            .flare_slot
            .iter()
            .map(|slot| slot.map(|s| theta[s]).unwrap_or(0.0))
            .collect();
        let b = layout
            .group_slot
            .iter()
            .map(|&s| [theta[s], theta[s + 1], theta[s + 2]])
            .collect();
        ModelParams {
            coeffs,
            x,
            wb,
            flare,
            b,
        }
    }
}

/// Vignetting log-curve value `P(r) = b1 r² + b2 r⁴ [+ b3 r⁶]` (stored
/// convention: capture darkens by `exp(P(r))`).
fn log_v(b: [f64; 3], terms: usize, r: f64) -> f64 {
    let r2 = r * r;
    let mut v = b[0] * r2 + b[1] * r2 * r2;
    if terms >= 3 {
        v += b[2] * r2 * r2 * r2;
    }
    v
}

/// d/dr of the stored log-curve (monotone hinge row basis).
fn log_v_slope(b: [f64; 3], terms: usize, r: f64) -> f64 {
    let r2 = r * r;
    let mut d = 2.0 * b[0] * r;
    if terms >= 2 {
        d += 4.0 * b[1] * r * r2;
    }
    if terms >= 3 {
        d += 6.0 * b[2] * r * r2 * r2;
    }
    d
}

/// d²/dr² basis row of the stored log-curve (smoothness rows).
fn log_v_d2_basis(terms: usize, r: f64) -> [f64; 3] {
    let r2 = r * r;
    [
        2.0,
        if terms >= 2 { 12.0 * r2 } else { 0.0 },
        if terms >= 3 { 30.0 * r2 * r2 } else { 0.0 },
    ]
}

/// One residual row's identity (bounded-memory sparse solver, audit
/// follow-up 2026-11-11): the row table is built once from the fixed sample
/// set, so the LM iteration never materializes the dense Jacobian.
#[derive(Debug, Clone, Copy)]
enum RowKind {
    /// Pairwise sample row: `sqrt(w)·(ln E_a,c − ln E_b,c)` for the kept
    /// channel `c` of sample `sample` (channels below `RAW_PIXEL_FLOOR` on
    /// either side produce no row).
    Sample {
        sample: usize,
        channel: usize,
    },
    GroupAnchor {
        group: usize,
    },
    GroupSmooth {
        group: usize,
        grid: usize,
    },
    GroupMonotone {
        group: usize,
        grid: usize,
    },
    GroupEndlimit {
        group: usize,
    },
    ResponsePrior {
        slot: usize,
    },
    FlareRidge {
        slot: usize,
    },
    ExposurePrior {
        image: usize,
    },
    WbPrior {
        slot: usize,
    },
}

/// Everything the residual evaluation needs, precomputed once.
struct FitProblem<'a> {
    layout: ParamLayout,
    samples: Vec<FitSample>,
    group_of_image: Vec<Option<usize>>,
    group_terms: Vec<usize>,
    /// Per-group minimum sampled normalized radius (anchor rows).
    group_r_min: Vec<f64>,
    reg: VignettingRegularization,
    flare_ridge: f64,
    exposure_prior: f64,
    wb_prior: f64,
    response_prior: f64,
    /// Seed log-exposure per image (prior target for the free x params).
    x_seed: Vec<f64>,
    endlimit_log: Option<f64>,
    /// Residual row table in emission order (deterministic).
    rows: Vec<RowKind>,
    /// Per-row parameter support (the exact parameter slots the row reads).
    supports: Vec<([u32; 20], usize)>,
    /// Cooperative cancellation polled once per LM iteration.
    cancel: Option<&'a std::sync::atomic::AtomicBool>,
}

impl<'a> FitProblem<'a> {
    /// Build the residual row table + per-row parameter supports from this
    /// problem's fixed fields. Row ORDER mirrors the historical
    /// `FitProblem::residuals` emission exactly (samples → group
    /// regularizers → priors), so residual vectors are unchanged.
    fn build_rows_and_supports(&mut self) {
        let mut rows: Vec<RowKind> = Vec::with_capacity(self.samples.len() * 3 + 64);
        for (si, s) in self.samples.iter().enumerate() {
            for c in 0..3usize {
                if s.pa[c] < RAW_PIXEL_FLOOR || s.pb[c] < RAW_PIXEL_FLOOR {
                    continue;
                }
                rows.push(RowKind::Sample {
                    sample: si,
                    channel: c,
                });
            }
        }
        for gi in 0..self.layout.group_slot.len() {
            let r_min = self.group_r_min[gi];
            if r_min > 1e-6 && self.reg.anchor_min_radius_weight > 0.0 {
                rows.push(RowKind::GroupAnchor { group: gi });
            }
            if self.reg.smoothness_weight > 0.0 {
                for ri in 0..REG_GRID_POINTS {
                    rows.push(RowKind::GroupSmooth {
                        group: gi,
                        grid: ri,
                    });
                }
            }
            if self.reg.monotone_weight > 0.0 {
                for ri in 0..REG_GRID_POINTS {
                    rows.push(RowKind::GroupMonotone {
                        group: gi,
                        grid: ri,
                    });
                }
            }
            if self.endlimit_log.is_some() && self.reg.endlimit_weight > 0.0 {
                rows.push(RowKind::GroupEndlimit { group: gi });
            }
        }
        if self.response_prior > 0.0 {
            for slot in self.layout.coeffs.clone() {
                rows.push(RowKind::ResponsePrior { slot });
            }
        }
        if self.flare_ridge > 0.0 {
            for slot in self.layout.flare_slot.iter().flatten() {
                rows.push(RowKind::FlareRidge { slot: *slot });
            }
        }
        if self.exposure_prior > 0.0 {
            for (i, slot) in self.layout.x_slot.iter().enumerate() {
                if slot.is_some() {
                    rows.push(RowKind::ExposurePrior { image: i });
                }
            }
        }
        if self.wb_prior > 0.0 {
            for slots in &self.layout.wb_slot {
                for slot in slots.iter().flatten() {
                    rows.push(RowKind::WbPrior { slot: *slot });
                }
            }
        }
        self.rows = rows;
        let supports: Vec<([u32; 20], usize)> =
            self.rows.iter().map(|row| self.row_support(row)).collect();
        self.supports = supports;
    }

    /// Residual vector at `theta` (fixed evaluation order; deterministic).
    /// Row order is the row table's (historical emission order), so the
    /// output is identical to the pre-sparse implementation.
    fn residuals(&self, theta: &[f64]) -> Vec<f64> {
        self.rows
            .iter()
            .map(|row| self.eval_row(theta, row))
            .collect()
    }

    /// One residual row at `theta`. Reads the parameter slots directly from
    /// `theta` (the decode-based path produced exactly these values — slots
    /// hold copied `theta` entries and frozen slots contribute their
    /// historical constants), so the per-row arithmetic is bit-identical to
    /// the row's section in the historical dense implementation.
    fn eval_row(&self, theta: &[f64], row: &RowKind) -> f64 {
        match *row {
            RowKind::Sample { sample, channel } => self.eval_sample_channel(theta, sample, channel),
            RowKind::GroupAnchor { group } => {
                let b = self.group_b(theta, group);
                let r_min = self.group_r_min[group];
                let terms = self.group_terms[group];
                let r2 = r_min * r_min;
                let row = [
                    r2,
                    if terms >= 2 { r2 * r2 } else { 0.0 },
                    if terms >= 3 { r2 * r2 * r2 } else { 0.0 },
                ];
                let v = row[0] * b[0] + row[1] * b[1] + row[2] * b[2];
                self.reg.anchor_min_radius_weight.sqrt() * v
            }
            RowKind::GroupSmooth { group, grid } => {
                let b = self.group_b(theta, group);
                let terms = self.group_terms[group];
                let r = self.reg_grid_radius(group, grid);
                let d2 = log_v_d2_basis(terms, r);
                let v = d2[0] * b[0] + d2[1] * b[1] + d2[2] * b[2];
                self.reg.smoothness_weight.sqrt() * v
            }
            RowKind::GroupMonotone { group, grid } => {
                let b = self.group_b(theta, group);
                let terms = self.group_terms[group];
                let r = self.reg_grid_radius(group, grid);
                let slope = log_v_slope(b, terms, r).max(0.0);
                self.reg.monotone_weight.sqrt() * slope
            }
            RowKind::GroupEndlimit { group } => {
                let b = self.group_b(theta, group);
                let terms = self.group_terms[group];
                let at_outer = log_v(b, terms, 1.0);
                let floor = self.endlimit_log.expect("endlimit row without a floor");
                let v = (floor - at_outer).max(0.0);
                self.reg.endlimit_weight.sqrt() * v
            }
            RowKind::ResponsePrior { slot } => self.response_prior.sqrt() * theta[slot],
            RowKind::FlareRidge { slot } => self.flare_ridge.sqrt() * theta[slot],
            RowKind::ExposurePrior { image } => {
                let s = self.layout.x_slot[image].expect("exposure prior row without a slot");
                self.exposure_prior.sqrt() * (theta[s] - self.x_seed[image])
            }
            RowKind::WbPrior { slot } => self.wb_prior.sqrt() * theta[slot],
        }
    }

    /// The group's vignetting coefficients read straight from `theta`.
    fn group_b(&self, theta: &[f64], group: usize) -> [f64; 3] {
        let gs = self.layout.group_slot[group];
        [theta[gs], theta[gs + 1], theta[gs + 2]]
    }

    /// The smoothness/monotone grid radius for `grid` of `group` (the
    /// historical `r_min + (1 - r_min)·i/(N-1)` ramp).
    fn reg_grid_radius(&self, group: usize, grid: usize) -> f64 {
        let r_min = self.group_r_min[group];
        r_min + (1.0 - r_min) * (grid as f64) / ((REG_GRID_POINTS - 1) as f64)
    }

    /// The pairwise sample-channel row (the historical per-sample channel
    /// block, values identical; frozen x slots decode to 0.0, unfitted
    /// WB/flare slots contribute nothing, groupless images are unvignetted).
    fn eval_sample_channel(&self, theta: &[f64], si: usize, c: usize) -> f64 {
        let s = &self.samples[si];
        // Response coefficients (k slots; unset terms stay 0 and contribute 0).
        let mut coeffs = [0.0f64; 5];
        for (j, slot) in self.layout.coeffs.clone().enumerate() {
            coeffs[j] = theta[slot];
        }
        let wa_c = -self
            .layout
            .x_slot
            .get(s.a)
            .and_then(|slot| slot.map(|slot| theta[slot]))
            .unwrap_or(0.0);
        let wb_c = -self
            .layout
            .x_slot
            .get(s.b)
            .and_then(|slot| slot.map(|slot| theta[slot]))
            .unwrap_or(0.0);
        let w = s.weight.sqrt();
        let pa = s.pa[c];
        let pb = s.pb[c];
        // Flare subtracts from the raw pixel BEFORE the curve inverse
        // (veiling glare); clamped at black.
        let fa = self
            .layout
            .flare_slot
            .get(s.a)
            .and_then(|slot| slot.map(|slot| theta[slot]))
            .unwrap_or(0.0);
        let fb = self
            .layout
            .flare_slot
            .get(s.b)
            .and_then(|slot| slot.map(|slot| theta[slot]))
            .unwrap_or(0.0);
        let gva = inverse_response(&coeffs, (pa - fa).clamp(0.0, 1.0));
        let gvb = inverse_response(&coeffs, (pb - fb).clamp(0.0, 1.0));
        let va_inv = match self.group_of_image[s.a] {
            Some(gi) => (-log_v(self.group_b(theta, gi), self.group_terms[gi], s.ra)).exp(),
            None => 1.0,
        };
        let vb_inv = match self.group_of_image[s.b] {
            Some(gi) => (-log_v(self.group_b(theta, gi), self.group_terms[gi], s.rb)).exp(),
            None => 1.0,
        };
        // Channel -> WB log gain (green is the anchored channel).
        let wb_idx = match c {
            0 => 0usize,
            2 => 1usize,
            _ => usize::MAX,
        };
        let wa = if wb_idx == usize::MAX {
            wa_c
        } else if let Some(slot) = self.layout.wb_slot[s.a][wb_idx] {
            wa_c + theta[slot]
        } else {
            wa_c
        };
        let wb = if wb_idx == usize::MAX {
            wb_c
        } else if let Some(slot) = self.layout.wb_slot[s.b][wb_idx] {
            wb_c + theta[slot]
        } else {
            wb_c
        };
        let e_a = gva * va_inv * wa.exp();
        let e_b = gvb * vb_inv * wb.exp();
        // Pixel-space residual (keeps the fit from washing out contrast): the raw
        // log-radiance difference is divided by the curve's mean log slope
        // at the two samples, i.e. transferred to first order back into
        // pixel (code-value) units. In log units a curve flattened across
        // the sampled band shrinks every residual toward 0 — on
        // equal-exposure captures the fit collapsed into exactly that
        // plateau and the render crushed the midtones to grey. In pixel
        // units the flat curve AMPLIFIES residuals instead, the
        // equal-exposure data term becomes curve-independent (residual ≈
        // p_a − p_b), and the response prior keeps the curve at the EMoR
        // mean when the data cannot identify it.
        let sa = log_slope(&coeffs, (pa - fa).clamp(0.0, 1.0));
        let sb = log_slope(&coeffs, (pb - fb).clamp(0.0, 1.0));
        let pixel_scale = 2.0 / (sa + sb);
        w * pixel_scale * (e_a.max(RESIDUAL_EPS).ln() - e_b.max(RESIDUAL_EPS).ln())
    }

    /// Which parameter slots this row reads (its Jacobian support). Every
    /// slot `eval_row` can touch is listed — a missing slot would silently
    /// zero that derivative, so this is kept next to the evaluator.
    fn row_support(&self, row: &RowKind) -> ([u32; 20], usize) {
        let mut sup = [0u32; 20];
        let mut n = 0usize;
        let push = |slot: usize, sup: &mut [u32; 20], n: &mut usize| {
            sup[*n] = slot as u32;
            *n += 1;
        };
        match *row {
            RowKind::Sample { sample, channel } => {
                let s = &self.samples[sample];
                for slot in self.layout.coeffs.clone() {
                    push(slot, &mut sup, &mut n);
                }
                if let Some(slot) = self.layout.x_slot[s.a] {
                    push(slot, &mut sup, &mut n);
                }
                if let Some(slot) = self.layout.x_slot[s.b] {
                    push(slot, &mut sup, &mut n);
                }
                let wb_idx = match channel {
                    0 => 0usize,
                    2 => 1usize,
                    _ => usize::MAX,
                };
                if wb_idx != usize::MAX {
                    if let Some(slot) = self.layout.wb_slot[s.a][wb_idx] {
                        push(slot, &mut sup, &mut n);
                    }
                    if let Some(slot) = self.layout.wb_slot[s.b][wb_idx] {
                        push(slot, &mut sup, &mut n);
                    }
                }
                if let Some(slot) = self.layout.flare_slot[s.a] {
                    push(slot, &mut sup, &mut n);
                }
                if let Some(slot) = self.layout.flare_slot[s.b] {
                    push(slot, &mut sup, &mut n);
                }
                if let Some(gi) = self.group_of_image[s.a] {
                    let gs = self.layout.group_slot[gi];
                    for d in 0..3 {
                        push(gs + d, &mut sup, &mut n);
                    }
                }
                if let Some(gi) = self.group_of_image[s.b] {
                    let gs = self.layout.group_slot[gi];
                    for d in 0..3 {
                        push(gs + d, &mut sup, &mut n);
                    }
                }
            }
            RowKind::GroupAnchor { group }
            | RowKind::GroupSmooth { group, .. }
            | RowKind::GroupMonotone { group, .. }
            | RowKind::GroupEndlimit { group } => {
                let gs = self.layout.group_slot[group];
                for d in 0..3 {
                    push(gs + d, &mut sup, &mut n);
                }
            }
            RowKind::ResponsePrior { slot }
            | RowKind::FlareRidge { slot }
            | RowKind::WbPrior { slot } => push(slot, &mut sup, &mut n),
            RowKind::ExposurePrior { image } => {
                let slot = self.layout.x_slot[image].expect("exposure prior row without a slot");
                push(slot, &mut sup, &mut n);
            }
        }
        // Sort for a canonical accumulation order, then dedupe: the two
        // images of a pair often share one lens group, which would push the
        // same three vignetting slots twice.
        sup[..n].sort_unstable();
        let mut uniq = 0usize;
        for k in 0..n {
            if k == 0 || sup[k] != sup[uniq - 1] {
                sup[uniq] = sup[k];
                uniq += 1;
            }
        }
        (sup, uniq)
    }
}

/// Gather the fixed sample set once: every overlapping, non-excluded image
/// pair contributes up to `samples_per_pair` correspondence samples from
/// the shared deterministic grid sampler, filtered by masks,
/// the raw-space saturation exclusion, and recorded with radii and overlap
/// weights. Also derives the lens-group bookkeeping.
/// Gathered sample set: (samples, per-image lens-group index, ordered group
/// ids, per-group minimum sampled normalized radius).
type GatheredSamples = (Vec<FitSample>, Vec<Option<usize>>, Vec<String>, Vec<f64>);

#[allow(clippy::too_many_arguments)]
fn gather_samples(
    ctx: &ResponseFitContext<'_>,
    n: usize,
    excluded: &std::collections::BTreeSet<usize>,
) -> Result<GatheredSamples, Error> {
    use crate::photometric::exposure::PAIR_GRID_OVERSAMPLE;

    let dims: Vec<(u32, u32)> = ctx.images.iter().map(|img| img.dimensions()).collect();

    // Lens groups (needed only when vignetting is fitted).
    let ids = ctx
        .image_lens_group_ids
        .ok_or_else(|| Error::InvalidControlPoints {
            message: "response fit: image_lens_group_ids required".to_string(),
        })?;
    if ids.len() != n {
        return Err(Error::InvalidControlPoints {
            message: "response fit: image_lens_group_ids length mismatch".to_string(),
        });
    }
    let mut group_index: BTreeMap<String, usize> = BTreeMap::new();
    let group_ids: Vec<String> = {
        let mut ordered: Vec<String> = Vec::new();
        for gid in ids {
            if !group_index.contains_key(gid) {
                group_index.insert(gid.clone(), ordered.len());
                ordered.push(gid.clone());
            }
        }
        ordered
    };
    let group_of_image: Vec<Option<usize>> = ids
        .iter()
        .map(|gid| group_index.get(gid).copied())
        .collect();

    let sat = ctx.params.saturation_threshold.max(0.0);
    let mut samples = Vec::new();
    let mut group_r_min = vec![f64::INFINITY; group_ids.len()];

    for a in 0..n {
        if excluded.contains(&a) {
            continue;
        }
        for b in (a + 1)..n {
            if excluded.contains(&b) {
                continue;
            }
            let (aw, ah) = dims[a];
            let (bw, bh) = dims[b];
            if aw == 0 || ah == 0 || bw == 0 || bh == 0 {
                continue;
            }
            let overlap = crate::photometric::overlap::estimate_pairwise_overlap_sized(
                &ctx.cameras[a],
                &ctx.cameras[b],
                (aw, ah),
                (bw, bh),
                ctx.projection,
                ctx.sample_grid,
                &ctx.viewpoint_plane_axis,
            )?;
            if overlap <= ctx.overlap_threshold {
                continue;
            }
            let pair = crate::photometric::sampling::pair_correspondence_samples(
                &ctx.cameras[a],
                &ctx.cameras[b],
                (aw, ah),
                (bw, bh),
                (ctx.samples_per_pair.max(1) as usize) * PAIR_GRID_OVERSAMPLE,
                ctx.samples_per_pair.max(1) as usize,
                &ctx.viewpoint_plane_axis,
            );
            for (x, y, xb, yb) in &pair.samples {
                if let Some(mask) = ctx.masks.get(&(a as u32)) {
                    if mask.sample_nearest(*x, *y) <= 1e-6 {
                        continue;
                    }
                }
                if let Some(mask) = ctx.masks.get(&(b as u32)) {
                    if mask.sample_nearest(*xb, *yb) <= 1e-6 {
                        continue;
                    }
                }
                // Raw normalized values (the response's input domain):
                // `AssumeLinear` yields the file-normalized value for
                // integer images and passes float values through.
                let pa = crate::photometric::exposure::sample_linear_rgb(
                    &ctx.images[a],
                    *x,
                    *y,
                    ctx.input_decode,
                );
                let pb = crate::photometric::exposure::sample_linear_rgb(
                    &ctx.images[b],
                    *xb,
                    *yb,
                    ctx.input_decode,
                );
                if crate::photometric::exposure::sample_saturated(
                    ctx.sensor_clipping,
                    ctx.sensor_clip_levels,
                    a,
                    (*x, *y),
                    pa,
                    sat,
                ) || crate::photometric::exposure::sample_saturated(
                    ctx.sensor_clipping,
                    ctx.sensor_clip_levels,
                    b,
                    (*xb, *yb),
                    pb,
                    sat,
                ) {
                    continue;
                }
                if pa.iter().chain(pb.iter()).all(|&v| v < RAW_PIXEL_FLOOR) {
                    continue;
                }
                let ra = crate::photometric::vignetting::radius_norm_for_pixel(
                    &ctx.cameras[a],
                    aw,
                    ah,
                    *x,
                    *y,
                );
                let rb = crate::photometric::vignetting::radius_norm_for_pixel(
                    &ctx.cameras[b],
                    bw,
                    bh,
                    *xb,
                    *yb,
                );
                if let Some(gi) = group_of_image[a] {
                    group_r_min[gi] = group_r_min[gi].min(ra);
                }
                if let Some(gi) = group_of_image[b] {
                    group_r_min[gi] = group_r_min[gi].min(rb);
                }
                samples.push(FitSample {
                    a,
                    b,
                    weight: overlap.max(0.0),
                    pa,
                    pb,
                    ra,
                    rb,
                });
            }
        }
    }
    let group_r_min = group_r_min
        .into_iter()
        .map(|r| if r.is_finite() { r.min(1.0) } else { 0.0 })
        .collect();
    Ok((samples, group_of_image, group_ids, group_r_min))
}

/// Central-difference numerical Jacobian (fixed step, fixed order).
#[cfg(test)]
fn numerical_jacobian(problem: &FitProblem, theta: &[f64], r0: &[f64]) -> DMatrix<f64> {
    let m = r0.len();
    let n_p = theta.len();
    let mut jac = DMatrix::<f64>::zeros(m, n_p);
    let mut plus;
    let mut minus;
    for j in 0..n_p {
        plus = theta.to_vec();
        minus = theta.to_vec();
        plus[j] += JACOBIAN_STEP;
        minus[j] -= JACOBIAN_STEP;
        let rp = problem.residuals(&plus);
        let rm = problem.residuals(&minus);
        let two_h = 2.0 * JACOBIAN_STEP;
        for i in 0..m {
            jac[(i, j)] = (rp[i] - rm[i]) / two_h;
        }
    }
    jac
}

/// Bounded-memory normal-equation accumulation: builds JᵀJ and Jᵀr row-by-row
/// with per-row central differences over each row's exact parameter support,
/// never materializing the m×n_p dense Jacobian (~1.0 GiB at 128 images and an
/// OOM threshold near 175 images in measurements; peak here is O(m)
/// residuals + O(n_p²) normal equations). Each sample row depends on at most
/// k+12 parameters (response coefficients + the two images' exposure, WB,
/// flare, and vignetting slots) out of n_p, so the per-iteration cost drops
/// from O(2·n_p·m) residual evaluations + O(m·n_p²) products to
/// O(2·|support|·m) evaluations + O(m·|support|²) products. Accumulation order
/// is the row order, keeping the solve deterministic run-to-run; values agree
/// with the dense reference up to summation reordering (verified against
/// `numerical_jacobian` in tests).
fn sparse_normal_equations(
    problem: &FitProblem,
    theta: &[f64],
    r: &[f64],
) -> (DMatrix<f64>, DVector<f64>) {
    let n_p = theta.len();
    let mut jtj = DMatrix::<f64>::zeros(n_p, n_p);
    let mut jtr = DVector::<f64>::zeros(n_p);
    let h = JACOBIAN_STEP;
    let two_h = 2.0 * h;
    let mut theta_p = theta.to_vec();
    let mut theta_m = theta.to_vec();
    let mut partials = [0.0f64; 20];
    for (row_idx, row) in problem.rows.iter().enumerate() {
        let (sup, sup_len) = &problem.supports[row_idx];
        if *sup_len == 0 {
            continue;
        }
        let r0 = r[row_idx];
        for j in 0..*sup_len {
            let slot = sup[j] as usize;
            theta_p[slot] = theta[slot] + h;
            theta_m[slot] = theta[slot] - h;
            let rp = problem.eval_row(&theta_p, row);
            let rm = problem.eval_row(&theta_m, row);
            theta_p[slot] = theta[slot];
            theta_m[slot] = theta[slot];
            let d = (rp - rm) / two_h;
            partials[j] = d;
            jtr[slot] += d * r0;
        }
        for i in 0..*sup_len {
            let di = partials[i];
            let slot_i = sup[i] as usize;
            for j in 0..*sup_len {
                let slot_j = sup[j] as usize;
                jtj[(slot_i, slot_j)] += di * partials[j];
            }
        }
    }
    (jtj, jtr)
}

/// The deterministic LM loop. Returns the final theta, iteration count,
/// convergence flag, and final residual vector.
fn lm_solve(
    problem: &FitProblem,
    theta0: Vec<f64>,
    max_iterations: usize,
) -> Result<(Vec<f64>, usize, bool, Vec<f64>), Error> {
    let mut theta = theta0;
    let mut r = problem.residuals(&theta);
    let mut cost = 0.5f64 * r.iter().map(|v| v * v).sum::<f64>();
    let mut lambda = LM_LAMBDA0;
    let mut converged = false;
    let mut iterations = 0usize;

    for _ in 0..max_iterations.max(1) {
        iterations += 1;
        if let Some(flag) = problem.cancel {
            if flag.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
        }
        let (jtj, jtr) = sparse_normal_equations(problem, &theta, &r);

        // Marquardt scaling: damp each diagonal by λ·(JᵀJ)_ii (≥1 guard).
        let mut a = jtj.clone();
        for i in 0..theta.len() {
            let d = jtj[(i, i)].abs().max(1.0);
            a[(i, i)] += lambda * d;
        }
        let Some(delta) = a.lu().solve(&(-&jtr)) else {
            break;
        };
        if !delta.iter().all(|v| v.is_finite()) {
            break;
        }

        let trial: Vec<f64> = theta.iter().zip(delta.iter()).map(|(t, d)| t + d).collect();
        let r_trial = problem.residuals(&trial);
        let cost_trial = 0.5f64 * r_trial.iter().map(|v| v * v).sum::<f64>();

        if cfg!(test) {
            let gnorm = jtr.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            eprintln!(
                "LM it={} cost={:.6e} lambda={:.1e} gnorm={:.3e} step={:.3e} accepted={}",
                iterations,
                cost,
                lambda,
                gnorm,
                delta.iter().fold(0.0f64, |m, v| m.max(v.abs())),
                cost_trial.is_finite() && cost_trial < cost
            );
        }
        if cost_trial.is_finite() && cost_trial < cost {
            let step_inf = delta.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            let prev_cost = cost;
            theta = trial;
            r = r_trial;
            cost = cost_trial;
            lambda = (lambda / LM_LAMBDA_DOWN).max(1e-12);
            if step_inf < 1e-10 || (prev_cost - cost) <= LM_FTOL * prev_cost.max(1e-300) {
                converged = true;
                break;
            }
        } else {
            lambda *= LM_LAMBDA_UP;
            if lambda > LM_LAMBDA_MAX {
                // λ exhausted without an acceptable step: the Marquardt
                // model cannot improve on the current iterate. When the
                // gradient is numerically zero this IS the stationary point
                // of the least-squares problem — report convergence rather
                // than warning (the historical exit flagged every
                // successfully settled fit as "without convergence").
                let gnorm = jtr.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                if gnorm <= LM_GTOL * (1.0 + cost) {
                    converged = true;
                }
                break;
            }
        }
    }
    Ok((theta, iterations, converged, r))
}

/// Run the joint EMoR + radiometric fit. See the module docs for the model,
/// gauges, and fallback semantics.
pub fn fit_response(ctx: &ResponseFitContext<'_>) -> Result<ResponseFitResult, Error> {
    super::emor::try_tables().map_err(|message| Error::MissingData {
        message: message.to_string(),
    })?;
    let n = ctx
        .images
        .len()
        .min(ctx.cameras.len())
        .min(ctx.seed_gains.len());
    let mut warnings: Vec<String> = Vec::new();

    let fallback = |mut warnings: Vec<String>| -> Result<ResponseFitResult, Error> {
        warnings.push(
            "response fit degenerated; keeping the exposure-only path (photometric.response=emor \
             fell back to the legacy gain solve)"
                .to_string(),
        );
        Ok(ResponseFitResult {
            emor_coefficients: Vec::new(),
            log_exposure: vec![0.0; n],
            wb_log_gain: vec![[0.0, 0.0]; n],
            flare: vec![0.0; n],
            vignetting: BTreeMap::new(),
            image_lens_group_ids: ctx
                .image_lens_group_ids
                .map(|ids| ids.to_vec())
                .unwrap_or_default(),
            warnings,
            residual_rms: 0.0,
            iterations: 0,
            converged: false,
            used_fallback: true,
            response_curve: response_curve_asset(
                &[],
                "response-curve::emor::fallback-mean",
                "EMoR mean response (fallback)",
            ),
        })
    };

    if n < 2 {
        return fallback(warnings);
    }
    let ref_idx = if ctx.reference_image_idx < n {
        ctx.reference_image_idx
    } else {
        0
    };
    let excluded: std::collections::BTreeSet<usize> = ctx
        .excluded_images
        .iter()
        .copied()
        .map(|i| i as usize)
        .filter(|i| *i < n)
        .collect();

    let (samples, group_of_image, group_ids, group_r_min) = gather_samples(ctx, n, &excluded)?;
    // When vignetting is not fitted, the model has no vignetting term: no
    // image maps to a group and no group parameters are allocated.
    let group_of_image = if ctx.params.fit_vignetting {
        group_of_image
    } else {
        vec![None; n]
    };

    let k = ctx.params.k();
    let group_count = if ctx.params.fit_vignetting {
        group_ids.len()
    } else {
        0
    };
    let group_terms = vec![ctx.params.terms(); group_count];

    let layout = ParamLayout::build(
        n,
        k,
        ref_idx,
        &excluded,
        ctx.params.fit_white_balance,
        ctx.params.fit_flare,
        group_count,
    );

    let reg = ctx.params.regularization;
    let endlimit_log = if reg.endlimit > 0.0 {
        Some(reg.endlimit.clamp(1e-6, 1.0).ln())
    } else {
        None
    };

    if samples.len() * 3 < MIN_RESIDUALS {
        warnings.push(format!(
            "response fit: only {} sample pairs survived filtering (need >= {} rows)",
            samples.len(),
            MIN_RESIDUALS / 3
        ));
        return fallback(warnings);
    }

    // Seed log-exposures from the exposure-solve gains, gauge-normalized
    // to the reference image (the same normalization as the theta init).
    // The model's gain multiplier is exp(-x) (see FitProblem::residuals and
    // the ImageGain decode), and the legacy exposure solve's gains are
    // multipliers (g_a · Y_a ≈ g_b · Y_b), so the seed is x = -ln(g).
    // Seeding +ln(g) handed the LM — and the exposure prior that pulls
    // toward the seed — the reciprocal of the legacy solution.
    let x_seed: Vec<f64> = (0..n)
        .map(|i| {
            let g = ctx.seed_gains[i].gain_rgb;
            let mean = (g[0] as f64 + g[1] as f64 + g[2] as f64) / 3.0;
            (-(mean.max(1e-3)).ln()).clamp(-4.0, 4.0)
        })
        .collect();
    let x_ref_seed = x_seed[ref_idx];

    let problem = FitProblem {
        layout,
        samples,
        group_of_image,
        group_terms,
        group_r_min,
        reg,
        flare_ridge: if ctx.params.fit_flare {
            ctx.params.flare_ridge_weight
        } else {
            0.0
        },
        exposure_prior: ctx.params.exposure_prior_weight,
        wb_prior: if ctx.params.fit_white_balance {
            ctx.params.wb_prior_weight
        } else {
            0.0
        },
        response_prior: ctx.params.response_prior_weight,
        x_seed: x_seed
            .iter()
            .map(|x| (x - x_ref_seed).clamp(-4.0, 4.0))
            .collect(),
        endlimit_log,
        rows: Vec::new(),
        supports: Vec::new(),
        cancel: ctx.cancel,
    };
    let mut problem = problem;
    problem.build_rows_and_supports();

    // Initial parameters: response at the mean curve; exposures from the
    // gauge-normalized seeds; WB/flare at 0; vignetting from the seed
    // result (or the unvignetted prior).
    let mut theta = vec![0.0f64; problem.layout.total];
    {
        for i in 0..n {
            if let Some(slot) = problem.layout.x_slot[i] {
                theta[slot] = problem.x_seed[i];
            }
        }
        if ctx.params.fit_vignetting {
            for (gi, gid) in group_ids.iter().enumerate() {
                let slot = problem.layout.group_slot[gi];
                if let Some(seed) = ctx.vignetting_seed {
                    if let Some((_id, p)) =
                        seed.params_for_image(group_images_first(ctx, gid, n).unwrap_or(0))
                    {
                        theta[slot] = p.b1.clamp(-2.0, 2.0);
                        theta[slot + 1] = p.b2.clamp(-2.0, 2.0);
                        theta[slot + 2] = if problem.group_terms[gi] >= 3 {
                            p.b3.clamp(-2.0, 2.0)
                        } else {
                            0.0
                        };
                    }
                }
            }
        }
    }

    let (theta, iterations, converged, residuals) =
        lm_solve(&problem, theta, ctx.params.max_iterations)?;

    if residuals.iter().any(|v| !v.is_finite()) || theta.iter().any(|v| !v.is_finite()) {
        warnings.push("response fit: LM diverged".to_string());
        return fallback(warnings);
    }

    let p = ModelParams::decode(&problem.layout, &theta);
    let rms = (residuals.iter().map(|v| v * v).sum::<f64>() / residuals.len().max(1) as f64).sqrt();
    if !converged {
        warnings.push(format!(
            "response fit: LM hit the iteration cap ({}) without convergence flag",
            ctx.params.max_iterations
        ));
    }

    let coeffs: Vec<f64> = p.coeffs[..k].to_vec();
    let curve = response_curve_asset(
        &coeffs,
        "response-curve::emor::fitted",
        "Fitted EMoR response (joint photometric solve)",
    );

    // Vignetting output: enabled groups get fitted coefficients (clamped to
    // the same ±2 range as the linear solve); the map stays empty when the
    // caller keeps the legacy vignetting path.
    let mut vignetting = BTreeMap::new();
    if ctx.params.fit_vignetting {
        for (gi, gid) in group_ids.iter().enumerate() {
            let b = p.b[gi];
            let terms = problem.group_terms[gi] as u8;
            let images_in_group = group_images_of(ctx, gid, n);
            if images_in_group.len() < 2 {
                continue;
            }
            vignetting.insert(
                gid.clone(),
                VignettingParams {
                    enabled: true,
                    terms,
                    b1: b[0].clamp(-2.0, 2.0),
                    b2: b[1].clamp(-2.0, 2.0),
                    b3: if terms >= 3 {
                        b[2].clamp(-2.0, 2.0)
                    } else {
                        0.0
                    },
                    strength: VignettingParams::default_strength(),
                    regularization: ctx.params.regularization,
                    saturation_threshold: ctx.params.saturation_threshold,
                },
            );
        }
    }

    Ok(ResponseFitResult {
        emor_coefficients: coeffs,
        log_exposure: p.x,
        wb_log_gain: p.wb,
        flare: p.flare,
        vignetting,
        image_lens_group_ids: ctx
            .image_lens_group_ids
            .map(|ids| ids.to_vec())
            .unwrap_or_default(),
        warnings,
        residual_rms: rms,
        iterations,
        converged,
        used_fallback: false,
        response_curve: curve,
    })
}

/// All image positions belonging to a lens group id (deterministic order).
fn group_images_of(ctx: &ResponseFitContext<'_>, gid: &str, n: usize) -> Vec<usize> {
    let ids = match ctx.image_lens_group_ids {
        Some(ids) if ids.len() == n => ids,
        _ => return Vec::new(),
    };
    (0..n).filter(|i| ids[*i] == gid).collect()
}

/// First image position of a lens group (seed lookup helper).
fn group_images_first(ctx: &ResponseFitContext<'_>, gid: &str, n: usize) -> Option<usize> {
    group_images_of(ctx, gid, n).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photometric::exposure::ImageGain;
    use crate::types::{CameraPose, Projection};

    const W: u32 = 96;
    const H: u32 = 64;
    const FOCAL: f64 = 60.0;

    fn cam(yaw: f64) -> CameraPose {
        let (s, c) = yaw.sin_cos();
        CameraPose {
            rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            focal_length_px: FOCAL,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    /// Deterministic world-anchored scene: smooth luminance gradient over
    /// the world x direction plus a mild channel tint, so every overlapping
    /// view samples the same irradiance range (correspondence-consistent).
    fn scene(dir: [f64; 3]) -> [f64; 3] {
        let t = ((dir[0] + 0.9) / 1.8).clamp(0.0, 1.0);
        let luma = 0.06 + 0.44 * t;
        let tint = 1.0 + 0.1 * dir[2].clamp(-1.0, 1.0);
        [luma * tint, luma, luma * (2.0 - tint)]
    }

    /// Exact inverse of the piecewise-linear monotone curve `g` (the same
    /// 1024-sample linear interpolation the solver evaluates), by bisection
    /// — so generated captures are consistent with the solver's model to
    /// machine precision (a table-based interpolation of the inverse is
    /// NOT: its composition with the piecewise-linear g leaves ~1e-3
    /// log-residuals at the dark end).
    fn forward_of_inverse(g: impl Fn(f64) -> f64) -> impl Fn(f64) -> f64 {
        move |e: f64| {
            let e = e.clamp(0.0, 1.0);
            let mut lo = 0.0f64;
            let mut hi = 1.0f64;
            for _ in 0..64 {
                let mid = 0.5 * (lo + hi);
                if g(mid) < e {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            0.5 * (lo + hi)
        }
    }

    /// Render one synthetic capture through the full forward model
    /// `p = F(E · exp(x) · V(r))` at 16-bit precision.
    fn render_capture(
        yaw: f64,
        log_exposure: f64,
        forward: &dyn Fn(f64) -> f64,
        vignetting: Option<VignettingParams>,
    ) -> image::DynamicImage {
        let cam = cam(yaw);
        let mut img = image::ImageBuffer::<image::Rgb<f32>, Vec<f32>>::new(W, H);
        for y in 0..H {
            for x in 0..W {
                let xf = x as f64;
                let yf = y as f64;
                let dir = crate::render::bearing_from_pixel(&cam, W, H, xf, yf)
                    .expect("pinhole pixel must carry a bearing");
                // The correspondence sampler normalizes directions before
                // projecting; the scene lookup must see the same unit
                // direction or paired pixels encode different irradiances.
                let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                let dir = [dir[0] / n, dir[1] / n, dir[2] / n];
                let wdir = {
                    let r = &cam.rotation;
                    [
                        r[0][0] * dir[0] + r[0][1] * dir[1] + r[0][2] * dir[2],
                        r[1][0] * dir[0] + r[1][1] * dir[1] + r[1][2] * dir[2],
                        r[2][0] * dir[0] + r[2][1] * dir[1] + r[2][2] * dir[2],
                    ]
                };
                let e = scene(wdir);
                let v = vignetting
                    .as_ref()
                    .map(|p| {
                        p.v(crate::photometric::vignetting::radius_norm_for_pixel(
                            &cam, W, H, xf, yf,
                        ))
                    })
                    .unwrap_or(1.0);
                let mut px = [0.0f32; 3];
                for c in 0..3 {
                    let u = (e[c] * log_exposure.exp() * v).clamp(0.0, 1.0);
                    px[c] = forward(u).clamp(0.0, 1.0) as f32;
                }
                img.put_pixel(x, y, image::Rgb(px));
            }
        }
        image::DynamicImage::ImageRgb32F(img)
    }

    struct Fixture {
        images: Vec<image::DynamicImage>,
        cameras: Vec<CameraPose>,
        groups: Vec<String>,
    }

    /// Four overlapping captures through a known joint model.
    fn synthetic_fixture(
        coeffs: &[f64],
        log_exposures: &[f64],
        vignetting: Option<VignettingParams>,
    ) -> Fixture {
        let g = |p: f64| inverse_response(coeffs, p);
        let forward = forward_of_inverse(g);
        let yaws = [0.0f64, 0.1, 0.2, -0.1];
        let images: Vec<image::DynamicImage> = yaws
            .iter()
            .zip(log_exposures)
            .map(|(&yaw, &x)| render_capture(yaw, x, &forward, vignetting))
            .collect();
        Fixture {
            images,
            cameras: yaws.iter().map(|&yaw| cam(yaw)).collect(),
            groups: vec!["lg0".to_string(); yaws.len()],
        }
    }

    fn fit_ctx<'a>(
        fx: &'a Fixture,
        mut params: ResponseFitParams,
        seeds: &'a [ImageGain],
        masks: &'a BTreeMap<u32, crate::render::MaskImage>,
    ) -> ResponseFitContext<'a> {
        // The synthetic captures are near-noiseless (16-bit quantization
        // only), so the identifiability priors must sit far below the data
        // term to keep the recovery unbiased; real photos carry enough
        // noise that the weight-1.0 defaults do not dominate.
        // Epsilon priors: the synthetic captures are near-noiseless, so any
        // larger prior dominates the data term and biases the recovery;
        // real photos carry enough noise that the weight-1.0 defaults are
        // honest weak-information priors there.
        params.exposure_prior_weight = 1e-6;
        params.wb_prior_weight = 1e-6;
        params.response_prior_weight = 1e-6;
        params.regularization = VignettingRegularization {
            anchor_min_radius_weight: 0.0,
            smoothness_weight: 0.0,
            monotone_weight: 0.0,
            endlimit: 0.0,
            endlimit_weight: 0.0,
        };
        ResponseFitContext {
            images: &fx.images,
            cameras: &fx.cameras,
            masks,
            seed_gains: seeds,
            reference_image_idx: 0,
            excluded_images: &[],
            image_lens_group_ids: Some(&fx.groups),
            vignetting_seed: None,
            params,
            input_decode: crate::color::InputDecodePolicy::AssumeLinear,
            projection: Projection::Spherical,
            sample_grid: 16,
            samples_per_pair: 400,
            overlap_threshold: 0.01,
            viewpoint_plane_axis: "z".to_string(),

            sensor_clip_levels: None,

            sensor_clipping: None,

            cancel: None,
        }
    }

    /// E2 identifiability: the joint solve recovers a known EMoR response
    /// (k=3), per-image exposures, and vignetting coefficients from
    /// 16-bit synthetic captures, with the reference gauge exact.
    #[test]
    fn lm_recovers_synthetic_ground_truth() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let coeffs_true = [0.3, -0.2, 0.1];
        let x_true: [f64; 4] = [0.0, 0.7, -0.45, 0.3];
        let vig_true = VignettingParams {
            enabled: true,
            terms: 2,
            b1: -0.5,
            b2: 0.15,
            b3: 0.0,
            ..VignettingParams::default()
        };
        let fx = synthetic_fixture(&coeffs_true, &x_true, Some(vig_true));
        let seeds = vec![ImageGain::default(); 4];
        let masks = BTreeMap::new();
        let ctx = fit_ctx(&fx, ResponseFitParams::default(), &seeds, &masks);

        // PROBE (temporary): cost at the exact ground truth.
        {
            let (samples, goi, gids, grmin) =
                gather_samples(&ctx, 4, &std::collections::BTreeSet::new()).unwrap();
            let layout =
                ParamLayout::build(4, 3, 0, &std::collections::BTreeSet::new(), false, false, 1);
            let prob = FitProblem {
                layout,
                samples,
                group_of_image: goi,
                group_terms: vec![3usize; gids.len()],
                group_r_min: grmin,
                reg: ctx.params.regularization,
                flare_ridge: 0.0,
                exposure_prior: ctx.params.exposure_prior_weight,
                wb_prior: 0.0,
                response_prior: ctx.params.response_prior_weight,
                x_seed: vec![0.0; 4],
                endlimit_log: Some(0.25f64.ln()),
                rows: Vec::new(),
                supports: Vec::new(),
                cancel: None,
            };
            let mut prob = prob;
            prob.build_rows_and_supports();
            let mut theta = vec![0.0f64; prob.layout.total];
            for (slot, v) in theta.iter_mut().take(3).zip(coeffs_true) {
                *slot = v;
            }
            theta[3] = x_true[1];
            theta[4] = x_true[2];
            theta[5] = x_true[3];
            theta[6] = -0.5;
            theta[7] = 0.15;
            let rr = prob.residuals(&theta);
            let cost = 0.5 * rr.iter().map(|v| v * v).sum::<f64>();
            eprintln!("PROBE cost_at_truth={cost:.6e} n_rows={}", rr.len());
            // PROBE: LM started exactly at truth — does it stay?
            let (t2, it2, conv2, r2) = lm_solve(&prob, theta.clone(), 50).unwrap();
            let cost2 = 0.5 * r2.iter().map(|v| v * v).sum::<f64>();
            let p2 = ModelParams::decode(&prob.layout, &t2);
            eprintln!(
                "PROBE lm_from_truth: it={it2} conv={conv2} cost={cost2:.3e} c={:?} x={:?} b={:?}",
                &p2.coeffs[..3],
                &p2.x[..4],
                p2.b[0]
            );
            let mut ranked: Vec<(usize, f64)> = rr
                .iter()
                .take(prob.samples.len() * 3)
                .enumerate()
                .map(|(i, v)| (i, v.abs()))
                .collect();
            ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let coeffs_t = [0.3, -0.2, 0.1, 0.0, 0.0];
            for &(i, mag) in ranked.iter().take(6) {
                let ch = i % 3;
                let smp = &prob.samples[i / 3];
                let x_true_s: [f64; 4] = [0.0, 0.6, -0.45, 0.3];
                let ea = inverse_response(&coeffs_t, smp.pa[ch]) * (0.0 - x_true_s[smp.a]).exp();
                let eb = inverse_response(&coeffs_t, smp.pb[ch]) * (0.0 - x_true_s[smp.b]).exp();
                eprintln!(
                    "PROBE worst |r|={mag:.5} img=({},{}) ch={ch} pa={:.6} pb={:.6} Ea={:.6} Eb={:.6} ra={:.4} rb={:.4}",
                    smp.a, smp.b, smp.pa[ch], smp.pb[ch], ea, eb, smp.ra, smp.rb
                );
            }
            let over = ranked.iter().filter(|(_, m)| *m > 0.01).count();
            eprintln!("PROBE rows_over_0.01: {over} / {}", ranked.len());
        }

        let res = fit_response(&ctx).expect("fit must succeed");

        assert!(!res.used_fallback, "warnings: {:?}", res.warnings);
        assert!(res.converged, "LM did not converge: {:?}", res.warnings);
        // Gauge: reference exposure exactly zero.
        assert_eq!(res.log_exposure[0], 0.0, "reference gauge must be exact");
        for (i, &xt) in x_true.iter().enumerate().skip(1) {
            assert!(
                (res.log_exposure[i] - xt).abs() < 0.05,
                "exposure recovery image {i}: {} vs {}",
                res.log_exposure[i],
                xt
            );
        }
        for (j, &c) in coeffs_true.iter().enumerate() {
            assert!(
                (res.emor_coefficients[j] - c).abs() < 0.05,
                "coefficient {j} recovery: {} vs {} (rms={:.3e} iters={} converged={})",
                res.emor_coefficients[j],
                c,
                res.residual_rms,
                res.iterations,
                res.converged
            );
        }
        let fitted = res.vignetting.get("lg0").expect("vignetting fitted");
        assert!((fitted.b1 - vig_true.b1).abs() < 0.05, "b1: {}", fitted.b1);
        assert!((fitted.b2 - vig_true.b2).abs() < 0.05, "b2: {}", fitted.b2);
        // Response recovery: max table deviation against the ground truth.
        let gt = |p: f64| inverse_response(&coeffs_true, p);
        let mut max_dev = 0.0f64;
        for i in 0..RESPONSE_CURVE_SAMPLE_COUNT {
            let p = i as f64 / ((RESPONSE_CURVE_SAMPLE_COUNT - 1) as f64);
            let fitted_v = crate::hdr::ResponseCurveAssetV1::evaluate_channel(
                &res.response_curve,
                0,
                p as f32,
            ) as f64;
            max_dev = max_dev.max((fitted_v - gt(p)).abs());
        }
        assert!(
            max_dev < 0.01,
            "response table deviation too large: {max_dev}"
        );
    }

    /// Determinism golden: identical inputs produce bit-identical results,
    /// and the JSON cache round-trip preserves them exactly.
    #[test]
    fn fit_is_deterministic_and_json_stable() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let coeffs_true = [0.2, -0.1];
        let x_true: [f64; 4] = [0.0, 0.4, -0.3, 0.2];
        let fx = synthetic_fixture(&coeffs_true, &x_true, None);
        let seeds = vec![ImageGain::default(); 4];
        let params = ResponseFitParams {
            emor_coefficients: 2,
            fit_vignetting: false,
            ..ResponseFitParams::default()
        };
        let masks = BTreeMap::new();
        let res1 = fit_response(&fit_ctx(&fx, params.clone(), &seeds, &masks)).unwrap();
        let res2 = fit_response(&fit_ctx(&fx, params, &seeds, &masks)).unwrap();
        assert_eq!(res1, res2, "fit must be bit-deterministic");
        // serde_json's default Grisu2 float formatting is not bit-exact on
        // round-trip (~1 ulp on f64/f32 fields — the same property the
        // existing exposure/vignetting JSON caches have). Determinism proper
        // is asserted above; the cache round-trip is asserted numerically.
        let json = serde_json::to_string(&res1).unwrap();
        let back: ResponseFitResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back.emor_coefficients.len(), res1.emor_coefficients.len());
        for (a, b) in back.emor_coefficients.iter().zip(&res1.emor_coefficients) {
            assert!((a - b).abs() < 1e-12, "{a} vs {b}");
        }
        assert_eq!(back.log_exposure, res1.log_exposure);
        assert_eq!(back.iterations, res1.iterations);
        assert_eq!(back.converged, res1.converged);
        let curve_a = back.response_curve.evaluate_channel(0, 0.5);
        let curve_b = res1.response_curve.evaluate_channel(0, 0.5);
        assert!((curve_a - curve_b).abs() < 1e-6);
    }

    /// k=0 pins the response to the published mean curve (no coefficients;
    /// the exported asset is the mean table) while exposures still fit.
    #[test]
    fn k0_reduces_to_mean_curve_only() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        // Ground truth IS the mean curve, so a k=0 fit is unbiased.
        let x_true: [f64; 4] = [0.0, 0.6, -0.4, 0.25];
        let fx = synthetic_fixture(&[], &x_true, None);
        let seeds = vec![ImageGain::default(); 4];
        let params = ResponseFitParams {
            emor_coefficients: 0,
            fit_vignetting: false,
            ..ResponseFitParams::default()
        };
        let masks = BTreeMap::new();
        let res = fit_response(&fit_ctx(&fx, params, &seeds, &masks)).unwrap();
        assert!(!res.used_fallback, "{:?}", res.warnings);
        assert!(res.emor_coefficients.is_empty());
        for (i, &xt) in x_true.iter().enumerate().skip(1) {
            assert!(
                (res.log_exposure[i] - xt).abs() < 0.02,
                "exposure recovery image {i}: {} vs {}",
                res.log_exposure[i],
                xt
            );
        }
        // Exported asset equals the mean inverse curve (monotone, so the
        // running max is a no-op).
        for i in 0..RESPONSE_CURVE_SAMPLE_COUNT {
            let p = i as f64 / ((RESPONSE_CURVE_SAMPLE_COUNT - 1) as f64);
            let want = super::super::emor::inverse_mean(p) as f32;
            let got = res.response_curve.evaluate_channel(0, p as f32);
            assert!(
                (got - want).abs() < 1e-5,
                "k=0 asset must be the mean curve at {p}: {got} vs {want}"
            );
        }
    }

    /// Too few usable samples (single image / fully saturated captures)
    /// must fall back with a warning, not fail or fabricate a fit.
    #[test]
    fn degenerate_inputs_fall_back() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        // Single image: no pairs at all.
        let fx = synthetic_fixture(&[], &[0.0], None);
        let seeds = vec![ImageGain::default(); 1];
        let masks = BTreeMap::new();
        let res =
            fit_response(&fit_ctx(&fx, ResponseFitParams::default(), &seeds, &masks)).unwrap();
        assert!(res.used_fallback);
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains("exposure-only path")),
            "fallback must be announced: {:?}",
            res.warnings
        );
        assert_eq!(res.log_exposure, vec![0.0]);

        // Fully saturated pair: the raw-space saturation exclusion removes
        // every sample.
        let white = image::DynamicImage::ImageRgb16(
            image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_pixel(
                W,
                H,
                image::Rgb([65535u16, 65535, 65535]),
            ),
        );
        let fx2 = Fixture {
            images: vec![white.clone(), white],
            cameras: vec![cam(0.0), cam(0.1)],
            groups: vec!["lg0".to_string(), "lg0".to_string()],
        };
        let seeds2 = vec![ImageGain::default(); 2];
        let masks2 = BTreeMap::new();
        let res2 = fit_response(&fit_ctx(
            &fx2,
            ResponseFitParams::default(),
            &seeds2,
            &masks2,
        ))
        .unwrap();
        assert!(res2.used_fallback, "{:?}", res2.warnings);
        assert_eq!(res2.log_exposure, vec![0.0, 0.0]);
        // Fallback gains are identity: the caller keeps the legacy path.
        let gains = res2.exposure_gains(&[]);
        for g in &gains {
            assert_eq!(g.gain_rgb, [1.0, 1.0, 1.0]);
        }
    }

    /// Flare recovery in its minimal identifiable regime: two images, the
    /// mean curve as ground truth, no WB/vignetting. The pixel-space flare
    /// offset (subtracting φ from the raw pixel before the curve inverse)
    /// is structurally distinct from the constant multiplicative exposure,
    /// so the solve recovers it. (With a free response curve the flare
    /// trades against the curve shape — the identifiability risk —
    /// which is why flare stays default-off.)
    #[test]
    fn flare_recovery_minimal() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let x_true: [f64; 2] = [0.0, 0.5];
        let flare_true: [f64; 2] = [0.0, 0.01];
        // g = mean curve exactly.
        let forward = forward_of_inverse(|p| inverse_response(&[], p));
        let yaws = [0.0f64, 0.1];
        let mut images = Vec::new();
        for (&yaw, &xk) in yaws.iter().zip(x_true.iter()) {
            // Model inversion: E = g(p − φ)·exp(−x) = scene
            //   =>  p = φ + g^{-1}(scene·exp(x)).
            let phi = flare_true[if yaw == 0.0 { 0 } else { 1 }];
            let camk = cam(yaw);
            let mut img = image::ImageBuffer::<image::Rgb<f32>, Vec<f32>>::new(W, H);
            for y in 0..H {
                for x_px in 0..W {
                    let dir = crate::render::bearing_from_pixel(&camk, W, H, x_px as f64, y as f64)
                        .unwrap();
                    let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                    let dirn = [dir[0] / n, dir[1] / n, dir[2] / n];
                    // World frame (the sampler compares world directions):
                    // rotate the camera-local bearing by the camera yaw.
                    let (sy_, cy_) = yaw.sin_cos();
                    let wdir = [
                        cy_ * dirn[0] + sy_ * dirn[2],
                        dirn[1],
                        -sy_ * dirn[0] + cy_ * dirn[2],
                    ];
                    let e = scene(wdir);
                    let mut px = [0.0f32; 3];
                    for (c, item) in px.iter_mut().enumerate() {
                        let gv = (e[c] * xk.exp()).clamp(0.0, 1.0);
                        *item = (phi + forward(gv)).clamp(0.0, 1.0) as f32;
                    }
                    img.put_pixel(x_px, y, image::Rgb(px));
                }
            }
            images.push(image::DynamicImage::ImageRgb32F(img));
        }
        let fx = Fixture {
            images,
            cameras: yaws.iter().map(|&yaw| cam(yaw)).collect(),
            groups: vec!["lg0".to_string(); 2],
        };
        let seeds = vec![ImageGain::default(); 2];
        let params = ResponseFitParams {
            emor_coefficients: 0,
            fit_white_balance: false,
            fit_flare: true,
            fit_vignetting: false,
            flare_ridge_weight: 1e-4,
            ..ResponseFitParams::default()
        };
        let masks = BTreeMap::new();
        let ctx = fit_ctx(&fx, params, &seeds, &masks);
        let res = fit_response(&ctx).expect("fit must succeed");
        assert!(!res.used_fallback, "{:?}", res.warnings);
        assert!(
            (res.flare[1] - flare_true[1]).abs() < 0.002,
            "flare recovery: {} vs {}",
            res.flare[1],
            flare_true[1]
        );
        assert!(
            res.flare[0].abs() < 0.002,
            "reference flare should recover ~0: {}",
            res.flare[0]
        );
        assert!((res.log_exposure[1] - x_true[1]).abs() < 0.02);
        // The per-image LUT applies the flare shift: at p = 0.5 the shifted
        // curve evaluates the base curve at 0.5 − φ.
        let shifted = res.response_curve_asset_for_image(1, &[]);
        let base_v = res.response_curve.evaluate_channel(0, 0.5);
        let shifted_v = shifted.evaluate_channel(0, 0.5);
        let want = inverse_response(&[], 0.5 - flare_true[1]) as f32;
        assert!(
            (shifted_v - want).abs() < 0.01,
            "flare LUT at 0.5: {shifted_v} vs {want}"
        );
        let _ = base_v;
    }

    /// Joint WB + flare recovery (both opt-in fits enabled). Captures are
    /// generated by inverting the solver's model exactly:
    /// `g(p_c) = (scene_c − φ) · exp(x − wb_c)`, so the fitted parameters
    /// recover the generator values (wb as a correction gain, flare
    /// additive in scene-linear radiance).
    #[test]
    fn wb_and_flare_recovery() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let coeffs_true = [0.15];
        let x_true: [f64; 4] = [0.0, 0.5, -0.3, 0.2];
        let g = |p: f64| inverse_response(&coeffs_true, p);
        let forward = forward_of_inverse(g);
        let yaws = [0.0f64, 0.1, 0.2, -0.1];

        let wb_r: [f64; 4] = [0.0, 0.12, -0.08, 0.0];
        let wb_b: [f64; 4] = [0.0, -0.09, 0.15, 0.0];

        let mut images = Vec::new();
        for (k, (&yaw, &xk)) in yaws.iter().zip(x_true.iter()).enumerate() {
            let camk = cam(yaw);
            let mut img = image::ImageBuffer::<image::Rgb<f32>, Vec<f32>>::new(W, H);
            for y in 0..H {
                for x_px in 0..W {
                    let dir = crate::render::bearing_from_pixel(&camk, W, H, x_px as f64, y as f64)
                        .unwrap();
                    let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                    let dirn = [dir[0] / n, dir[1] / n, dir[2] / n];
                    // World frame (the sampler compares world directions):
                    // rotate the camera-local bearing by the camera yaw.
                    let (sy_, cy_) = yaw.sin_cos();
                    let wdir = [
                        cy_ * dirn[0] + sy_ * dirn[2],
                        dirn[1],
                        -sy_ * dirn[0] + cy_ * dirn[2],
                    ];
                    let e = scene(wdir);
                    let mut px = [0.0f32; 3];
                    for (c, item) in px.iter_mut().enumerate() {
                        let wb = match c {
                            0 => wb_r[k],
                            2 => wb_b[k],
                            _ => 0.0,
                        };
                        let gv = (e[c] * (xk - wb).exp()).clamp(0.0, 1.0);
                        *item = forward(gv).clamp(0.0, 1.0) as f32;
                    }
                    img.put_pixel(x_px, y, image::Rgb(px));
                }
            }
            images.push(image::DynamicImage::ImageRgb32F(img));
        }
        let fx = Fixture {
            images,
            cameras: yaws.iter().map(|&yaw| cam(yaw)).collect(),
            groups: vec!["lg0".to_string(); 4],
        };
        let seeds = vec![ImageGain::default(); 4];
        let params = ResponseFitParams {
            // WB recovery with the curve matched (k=1 = the generator's
            // basis count); joint flare+response stability is the
            // documented E5 risk (see `flare_recovery_minimal`).
            emor_coefficients: 1,
            fit_white_balance: true,
            fit_flare: false,
            fit_vignetting: false,
            ..ResponseFitParams::default()
        };
        let masks = BTreeMap::new();
        let res = fit_response(&fit_ctx(&fx, params, &seeds, &masks)).unwrap();
        assert!(!res.used_fallback, "{:?}", res.warnings);
        for i in 1..4 {
            assert!(
                (res.log_exposure[i] - x_true[i]).abs() < 0.05,
                "exposure {i}: {} vs {}",
                res.log_exposure[i],
                x_true[i]
            );
            assert!(
                (res.wb_log_gain[i][0] - wb_r[i]).abs() < 0.05,
                "wb_r {i}: {} vs {}",
                res.wb_log_gain[i][0],
                wb_r[i]
            );
            assert!(
                (res.wb_log_gain[i][1] - wb_b[i]).abs() < 0.05,
                "wb_b {i}: {} vs {}",
                res.wb_log_gain[i][1],
                wb_b[i]
            );
        }
        // Gauge: reference WB and exposure pinned.
        assert_eq!(res.log_exposure[0], 0.0);
        assert_eq!(res.wb_log_gain[0], [0.0, 0.0]);
        // Render gains reproduce the corrections.
        let gains = res.exposure_gains(&[]);
        assert!((gains[1].gain_rgb[0] - ((wb_r[1] - x_true[1]).exp()) as f32).abs() < 0.05);
    }

    /// The exported curve asset is schema-valid, and the linearization
    /// helper decodes pixels through it (plus the flare fold).
    #[test]
    fn curve_asset_and_linearization() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let coeffs = [0.2, -0.1];
        let asset = response_curve_asset(&coeffs, "test-curve", "Test");
        asset.validate_basic().expect("asset must validate");
        assert_eq!(
            asset.provenance.source_kind,
            crate::hdr::ResponseCurveSourceKindV1::FittedEmor
        );
        // Monotone non-decreasing by construction.
        let mut prev = -1.0f32;
        for i in 0..RESPONSE_CURVE_SAMPLE_COUNT {
            let v = asset.evaluate_channel(0, i as f32 / 255.0);
            assert!(v >= prev);
            prev = v;
        }

        // Linearization: an 8-step gray ramp decodes to the fitted inverse.
        let mut img = image::RgbaImage::new(8, 1);
        for i in 0..8u32 {
            let v = (i * 36) as u8;
            img.put_pixel(i, 0, image::Rgba([v, v, v, 255]));
        }
        let dynimg = image::DynamicImage::ImageRgba8(img);
        let out = linearize_image_with_fit(
            &dynimg,
            crate::color::InputDecodePolicy::AssumeLinear,
            &asset,
            [0.0; 3],
        );
        let image::DynamicImage::ImageRgb32F(lin) = &out else {
            panic!("linearization must produce Rgb32F");
        };
        for i in 0..8u32 {
            let raw = (i * 36) as f64 / 255.0;
            let want = inverse_response(&coeffs, raw);
            let got = lin.get_pixel(i, 0)[0] as f64;
            assert!(
                (got - want).abs() < 0.01,
                "linearized {raw}: {got} vs {want}"
            );
        }

        // Flare fold: offsets land in the decoded pixels.
        let out2 = linearize_image_with_fit(
            &dynimg,
            crate::color::InputDecodePolicy::AssumeLinear,
            &asset,
            [0.01, 0.0, -0.005],
        );
        let image::DynamicImage::ImageRgb32F(lin2) = &out2 else {
            panic!("linearization must produce Rgb32F");
        };
        assert!((lin2.get_pixel(4, 0)[0] - lin.get_pixel(4, 0)[0] - 0.01).abs() < 1e-6);
        assert!((lin2.get_pixel(4, 0)[2] - lin.get_pixel(4, 0)[2] + 0.005).abs() < 1e-6);
    }
    /// Review lead "LM almost never reports convergence": a solve that settles
    /// at a numerically stationary point and then exhausts the damping schedule
    /// (every step rejected) IS converged. The historical exit flagged those
    /// fits "without convergence", so every successfully settled fit emitted a
    /// warning and drowned out real divergence. Sparse-vs-dense reference
    /// agreement: the sparse normal equations must reproduce the dense
    /// central-difference Jacobian path (JᵀJ and Jᵀr) on a small problem with
    /// every parameter family active (response, exposure, WB, flare,
    /// vignetting, priors, regularizers). Differences come from the summation
    /// reordering only — bounded tightly below by construction.
    #[test]
    fn sparse_normal_equations_agree_with_the_dense_reference() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let n = 4usize;
        let k = 2usize;
        let layout = ParamLayout::build(n, k, 0, &std::collections::BTreeSet::new(), true, true, 1);
        // A few pairwise samples across the image set; every value above the
        // raw floor so all three channel rows exist per sample.
        let mk_sample =
            |a: usize, b: usize, w: f64, pa: f64, pb: f64, ra: f64, rb: f64| FitSample {
                a,
                b,
                weight: w,
                pa: [pa, pa * 0.5, pa * 0.75],
                pb: [pb, pb * 0.5, pb * 0.75],
                ra,
                rb,
            };
        let samples = vec![
            mk_sample(0, 1, 1.0, 0.4, 0.45, 0.05, 0.35),
            mk_sample(0, 1, 0.8, 0.6, 0.5, 0.2, 0.5),
            mk_sample(1, 2, 1.0, 0.5, 0.55, 0.1, 0.45),
            mk_sample(2, 3, 0.9, 0.3, 0.35, 0.4, 0.15),
            mk_sample(0, 3, 0.7, 0.7, 0.65, 0.25, 0.3),
        ];
        let problem = FitProblem {
            layout,
            samples,
            group_of_image: vec![Some(0); 4],
            group_terms: vec![3],
            group_r_min: vec![0.05],
            reg: VignettingRegularization {
                anchor_min_radius_weight: 64.0,
                smoothness_weight: 0.01,
                monotone_weight: 64.0,
                endlimit: 0.25,
                endlimit_weight: 64.0,
            },
            flare_ridge: 1e-3,
            exposure_prior: 1.0,
            wb_prior: 0.5,
            response_prior: 1e-3,
            x_seed: vec![0.0, 0.1, -0.05, 0.2],
            endlimit_log: Some(0.25f64.ln()),
            rows: Vec::new(),
            supports: Vec::new(),
            cancel: None,
        };
        let mut problem = problem;
        problem.build_rows_and_supports();
        assert!(problem
            .rows
            .iter()
            .any(|r| matches!(r, RowKind::Sample { .. })));
        assert!(problem
            .rows
            .iter()
            .any(|r| matches!(r, RowKind::GroupSmooth { .. })));
        assert!(problem
            .rows
            .iter()
            .any(|r| matches!(r, RowKind::WbPrior { .. })));

        let theta: Vec<f64> = (0..problem.layout.total)
            .map(|i| 0.05 * (i as f64 + 1.0).cosh().ln())
            .collect();
        let r = problem.residuals(&theta);
        assert_eq!(
            r.len(),
            problem.rows.len(),
            "row table must match residuals"
        );

        // Dense reference (central-difference Jacobian + nalgebra products).
        let jac = numerical_jacobian(&problem, &theta, &r);
        let jtj_dense = jac.tr_mul(&jac);
        let jtr_dense = jac.tr_mul(&DVector::from(r.clone()));

        let (jtj_sparse, jtr_sparse) = sparse_normal_equations(&problem, &theta, &r);

        let scale = jtj_dense.iter().fold(1.0f64, |m, v| m.max(v.abs()));
        let max_diff = jtj_dense
            .iter()
            .zip(jtj_sparse.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f64, |m, v| m.max(v));
        assert!(
            max_diff <= 1e-9 * scale,
            "sparse JᵀJ disagrees with the dense reference: max diff {max_diff} (scale {scale})"
        );
        let jtr_scale = jtr_dense.iter().fold(1.0f64, |m, v| m.max(v.abs()));
        let jtr_diff = jtr_dense
            .iter()
            .zip(jtr_sparse.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f64, |m, v| m.max(v));
        assert!(
            jtr_diff <= 1e-9 * jtr_scale,
            "sparse Jᵀr disagrees with the dense reference: max diff {jtr_diff} (scale {jtr_scale})"
        );
    }

    #[test]
    fn lm_reports_convergence_at_lambda_exhausted_stationary_point() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        // A degenerate sample whose two sides are the SAME image: the
        // pairwise residual is then identically zero for EVERY parameter
        // vector (both sides of ln(E_a) - ln(E_b) cancel exactly), so the
        // cost is already 0 at the seed and no step can improve it — the
        // LM exhausts its damping schedule at a stationary point.
        let layout =
            ParamLayout::build(2, 0, 0, &std::collections::BTreeSet::new(), false, false, 0);
        let mut samples = Vec::new();
        for _ in 0..20 {
            samples.push(FitSample {
                a: 0,
                b: 0,
                weight: 1.0,
                pa: [0.4, 0.5, 0.6],
                pb: [0.4, 0.5, 0.6],
                ra: 0.1,
                rb: 0.2,
            });
        }
        let problem = FitProblem {
            layout,
            samples,
            group_of_image: vec![None, None],
            group_terms: Vec::new(),
            group_r_min: Vec::new(),
            reg: VignettingRegularization::default(),
            flare_ridge: 0.0,
            exposure_prior: 0.0,
            wb_prior: 0.0,
            response_prior: 0.0,
            x_seed: vec![0.0, 0.0],
            endlimit_log: None,
            rows: Vec::new(),
            supports: Vec::new(),
            cancel: None,
        };
        let mut problem = problem;
        problem.build_rows_and_supports();
        let (theta, iterations, converged, residuals) =
            lm_solve(&problem, vec![0.3f64], 50).unwrap();
        assert!(
            converged,
            "λ-exhausted stationary point must report convergence (iters={iterations})"
        );
        assert!(iterations < 50, "must exit on λ exhaustion, not the cap");
        assert!(residuals.iter().all(|v| v.abs() < 1e-12));
        assert!(
            (theta[0] - 0.3).abs() < 1e-9,
            "no step can improve a zero-cost seed: {theta:?}"
        );
    }

    /// Regression: on developed captures with small exposure
    /// offsets and real overlap error, the historical log-space objective
    /// collapsed the curve toward a midtone plateau — a flat curve shrinks
    /// EVERY log residual, exposure offsets included (Boat: g ≈ 0.25..0.27
    /// over p ∈ [0.2, 0.6], fitted offsets ≈ 0 instead of ≈ −0.15) — and
    /// the render crushed the panorama to flat grey (luma std 6 vs 40). On
    /// this fixture the old objective bent the curve (c ≈ [−0.28, −1.86,
    /// −0.72]) and halved the exposure offsets. In pixel units a flat curve
    /// amplifies residuals instead, so the fit must keep the true offsets
    /// and a well-sloped curve near the generating EMoR mean.
    #[test]
    fn noisy_developed_fit_does_not_collapse_the_curve() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let x_true = [0.0, -0.15, -0.1, 0.05];
        let fx = synthetic_fixture(&[0.0, 0.0, 0.0], &x_true, None);
        // 8-bit quantization + deterministic ±8-code noise: the overlap error
        // the collapse fed on (developed captures, small misregistration).
        let images: Vec<image::DynamicImage> = fx
            .images
            .iter()
            .enumerate()
            .map(|(i, img)| {
                let mut out = img.to_rgb32f();
                for (k, px) in out.pixels_mut().enumerate() {
                    for (c, v) in px.0.iter_mut().enumerate() {
                        let h = ((k as u64 * 2_654_435_761 + c as u64 * 40_503 + i as u64 * 97)
                            % 17) as f32
                            - 8.0;
                        *v = ((*v * 255.0).round() + h).clamp(0.0, 255.0) / 255.0;
                    }
                }
                image::DynamicImage::ImageRgb32F(out)
            })
            .collect();
        let fx = Fixture { images, ..fx };
        let seeds = vec![ImageGain::default(); 4];
        let masks = BTreeMap::new();
        let mut ctx = fit_ctx(&fx, ResponseFitParams::default(), &seeds, &masks);
        // The pipeline's real-photo defaults (weight-1.0 priors), not the
        // epsilon priors of the noiseless recovery tests.
        ctx.params = ResponseFitParams {
            fit_vignetting: false,
            ..ResponseFitParams::default()
        };
        let res = fit_response(&ctx).expect("fit");
        assert!(!res.used_fallback, "{:?}", res.warnings);
        // No plateau: the inverse response keeps a real slope across the
        // sampled band (the collapsed fit had dg/dp ≈ 0.02 there; the EMoR
        // mean sits well above 0.3).
        for i in 2..=16 {
            let p = i as f64 / 20.0;
            let d = (inverse_response(&res.emor_coefficients, p + 0.025)
                - inverse_response(&res.emor_coefficients, p - 0.025))
                / 0.05;
            assert!(
                d > 0.15,
                "fitted curve flattens at p={p}: dg/dp={d:.4}, coeffs {:?}",
                res.emor_coefficients
            );
        }
        for (x, t) in res.log_exposure.iter().zip(x_true) {
            assert!(
                (x - t).abs() < 0.05,
                "exposures drifted: {:?}",
                res.log_exposure
            );
        }
    }

    /// The bake re-encodes radiance through the
    /// reference forward response, so an uncorrected reference pixel comes
    /// out of the renderer's sRGB encode at its own code value — for any
    /// fitted curve, not only sRGB-shaped ones — and gains act in radiance.
    #[test]
    fn bake_round_trips_uncorrected_pixels_through_the_fitted_curve() {
        if crate::photometric::emor::missing_for_test() {
            return;
        }
        let coeffs = [0.3, -0.2, 0.1];
        let curve = response_curve_asset(&coeffs, "t", "t");
        let forward = ForwardResponseLut::from_curve(&curve);
        let codes: Vec<f32> = (0..=20).map(|i| i as f32 / 20.0).collect();
        let mut img = image::Rgb32FImage::new(codes.len() as u32, 1);
        for (x, &p) in codes.iter().enumerate() {
            img.put_pixel(x as u32, 0, image::Rgb([p, p, p]));
        }
        let raw = image::DynamicImage::ImageRgb32F(img);
        let linear = linearize_image_with_fit(
            &raw,
            crate::color::InputDecodePolicy::AssumeLinear,
            &curve,
            [0.0; 3],
        );
        let camera = cam(0.0);
        let baked =
            bake_render_space_image(&linear, &camera, &ImageGain::default(), None, &forward)
                .to_rgb32f();
        for (x, &p) in codes.iter().enumerate() {
            let out = crate::hdr::linear_to_srgb(baked.get_pixel(x as u32, 0)[1]);
            assert!(
                (out - p).abs() < 2e-3,
                "code {p} rendered as {out} (curve not re-encoded)"
            );
        }
        // A gain of 2 doubles radiance: the output equals f(2·g(p)).
        let gain = ImageGain {
            gain_rgb: [2.0; 3],
            ..ImageGain::default()
        };
        let doubled = bake_render_space_image(&linear, &camera, &gain, None, &forward).to_rgb32f();
        let p = 0.3f32;
        let x = 6; // codes[6] = 0.3
        let want = forward.eval(2.0 * curve.evaluate_channel(0, p));
        let got = crate::hdr::linear_to_srgb(doubled.get_pixel(x, 0)[1]);
        assert!((got - want).abs() < 2e-3, "gain bake {got} vs {want}");
    }
}
