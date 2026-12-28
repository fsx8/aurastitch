use serde::{Deserialize, Serialize};

/// Exposure-fusion algorithm selector (`algorithm`).
///
/// [`FusionAlgorithm::Default`] is the recommended recipe.
/// [`FusionAlgorithm::ExposureWeighted`] is a simpler legacy variant; its
/// serialized value stays `"ptgui12"` so saved projects keep loading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FusionAlgorithm {
    /// The default fusion recipe; its constants were fitted to measured
    /// reference renders. The per-pixel score is the well-exposedness Gaussian
    /// `exp(-(v - 0.5)² / (2σ²))` on the **sRGB-encoded** luma `v` — σ =
    /// [`FusionScoreParams::sigma`]; center 0.5 = the
    /// `targetbrightness` default, a fixed constant (no knob) — times a weak
    /// contrast term `C̃^DEFAULT_FUSION_WC` with `C̃` the 9×9 box-blurred
    /// encoded luma plus a tiny floor. The fusion itself runs **in
    /// gamma (code) space**: the blend site is the pinned multi-res
    /// operator ([`crate::blend::fusion_multires::FusionMultiResBlender`],
    /// the render's fusion override) and the 0.925 gain is a CODE-space
    /// constant applied by the recipe's code-space plumbing
    /// ([`fusion_tiles_linear_to_code_space`] before the blend,
    /// [`fusion_output_code_space_to_linear`] after), NOT at the
    /// `ExposureWeighted` linear-gain sites. No saturation term (the
    /// grayscale calibration fixture cannot measure one). Applies wherever exposure
    /// fusion runs, including fusion-single composites.
    /// GPU parity-eligible: the pinned pyramid has a faithful GPU port
    /// (`aurastitch_gpu::fusion_multires`); see
    /// [`crate::final_render_quality::QualityRenderParams::
    /// fusion_gpu_parity`].
    #[default]
    Default,
    /// Legacy variant (serialized as `"ptgui12"`): the
    /// per-pixel score is the pure exposure weight `exp(EXPOSURE_WEIGHT_BETA · L)`
    /// on scene-linear luma — no contrast, no saturation terms — the fusion
    /// runs in linear light, and the fused output carries the arm's
    /// `EXPOSURE_WEIGHT_GAIN` linear-light output gain (applied post-blend in the
    /// quality render inners, not through the score). `sigma` is unused by
    /// this arm (it belongs to the default recipe's
    /// well-exposedness Gaussian). The ONLY fusion algorithm refused on the
    /// GPU blend path:
    /// [`crate::final_render_quality::QualityRenderParams::fusion_gpu_parity`].
    #[serde(rename = "ptgui12")]
    ExposureWeighted,
}

impl FusionAlgorithm {
    /// True for the default (fitted) fusion recipe.
    pub fn is_default(&self) -> bool {
        matches!(self, FusionAlgorithm::Default)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FusionScoreParams {
    /// Well-exposedness Gaussian width (`sigma`, UI default
    /// 0.2): the width of the well-exposedness Gaussian **evaluated on
    /// sRGB-ENCODED luma**. Low sigma narrows the weight peak onto the
    /// best-exposed pixels while higher sigma merges more gradually at
    /// slightly lower contrast. f64 (not f32) so the default is bit-exact
    /// with [`WELL_EXPOSED_SIGMA`]. Must be > 0 (project-level validation
    /// enforces 0 < sigma <= 1; a zero sigma would divide by zero).
    /// Unused by [`FusionAlgorithm::ExposureWeighted`], which has no Gaussian.
    /// The HDR midtone weight in `hdr.rs` intentionally keeps the pinned
    /// value and does not follow this knob.
    pub sigma: f64,
    /// Algorithm selector; [`FusionAlgorithm::Default`] is the fitted
    /// recipe.
    pub algorithm: FusionAlgorithm,
}

impl Default for FusionScoreParams {
    fn default() -> Self {
        Self {
            sigma: WELL_EXPOSED_SIGMA,
            algorithm: FusionAlgorithm::Default,
        }
    }
}

/// `ExposureWeighted` weight coefficient: the per-pixel score is the pure
/// exposure weight `exp(EXPOSURE_WEIGHT_BETA · L)` on the scene-linear luma.
/// Fitted ±0.01 on a two-shot bracket set.
pub const EXPOSURE_WEIGHT_BETA: f64 = 0.890;

/// `ExposureWeighted` output gain: the arm's
/// fused result is scaled by this factor in linear light (≈ 0.877 as a
/// gamma-domain multiplier). With the gain forced to 1 the fit degrades from
/// 1.37 to 14.0 codes rms. Applied post-blend at the fusion output sites in
/// `final_render_quality` (the earliest shared point where the fused result
/// exists as a whole), NOT through the score: the weight is scale-free for
/// the Σw·I/Σw blend, and a pre-gain on the tiles would change the score
/// input instead of scaling the output. Default-recipe renders never touch
/// it (their gain is the code-space [`DEFAULT_FUSION_GAIN`]).
pub const EXPOSURE_WEIGHT_GAIN: f64 = 0.730;

/// Safety clamp on the `ExposureWeighted` score exponent:
/// `exp(EXPOSURE_WEIGHT_BETA · L)` is unbounded in L while the score tile is
/// f32, so an extreme float-radiance input would saturate to inf (and NaN the
/// Σw·I/Σw blend). Clamping the exponent keeps the score finite; the fitted
/// range (scene-linear luminance 0.003..0.66) never approaches it. exp(88) ≈
/// 1.65e38 < f32::MAX ≈ 3.4e38.
const EXPOSURE_WEIGHT_MAX_EXP: f64 = 88.0;

/// Default fusion recipe contrast exponent: the recipe's weight carries a weak
/// blurred-contrast factor `C̃^DEFAULT_FUSION_WC`. Fitted ±0.05 on a
/// two-shot bracket set; without it the fit degrades from
/// 0.607 to 1.763 codes rms — the term is real but weak.
pub const DEFAULT_FUSION_WC: f64 = 0.35;

/// Default fusion recipe output gain: the fused result is scaled by this
/// factor **in gamma (code) space** before the sRGB decode back to linear
/// (≈ 0.856 as a linear-light multiplier at typical codes). With
/// the gain forced to 1 the fit degrades from 0.607 to 8.42 codes rms.
/// A code-space constant: applying it as a linear-light post-gain is NOT
/// equivalent, so unlike `EXPOSURE_WEIGHT_GAIN` it is folded into the recipe's
/// code-space post-step ([`fusion_output_code_space_to_linear`]), never
/// applied in linear light. `ExposureWeighted` renders never touch it.
pub const DEFAULT_FUSION_GAIN: f64 = 0.925;

/// Largest fused code before [`DEFAULT_FUSION_GAIN`]: it becomes white.
pub const DEFAULT_FUSION_MAX_CODE: f64 = 1.0 / DEFAULT_FUSION_GAIN;

/// Floor of the default fusion recipe's blurred-contrast term `C̃`:
/// the fit used `box9(code) + 1e-3`
/// on 0..255 code values; in this module's normalized [0, 1] encoded-luma
/// domain that is `1e-3 / 255`. Negligible except where the blurred luma is
/// near black. pub(crate) so the render-level tests can pin the analytic
/// score.
pub(crate) const DEFAULT_FUSION_CONTRAST_FLOOR: f64 = 1e-3 / 255.0;

/// Half-width of the default fusion recipe's 9×9 box blur (the blurred
/// image itself is `C̃`, not a Laplacian of it).
const DEFAULT_FUSION_BLUR_HALF: usize = 4;

/// Validity-aware 9×9 box blur with edge-replicate padding (mirrors the
/// analysis' `box9`: `np.pad(img, 4, mode="edge")` + a 9×9 mean; the
/// `None`-validity path IS that pinned operator, bit-exactly). A 9×9 mean
/// is exactly a horizontal 9-tap mean followed by a vertical 9-tap mean, so
/// the separable form is equivalent to the analysis' integral image while
/// staying O(w·h). The `Some` variant extends it: with a per-pixel validity mask
/// (`Some`), every IN-RANGE tap whose validity is 0 is replaced by the
/// center pixel's value ("replicate center for missing" — the coverage
/// convention, see the `blend` module docs), so a covered pixel's blurred
/// contrast does not see the zero-filled margin beyond the image's
/// footprint. Out-of-range taps keep the pinned edge-replicate padding
/// (tile-local canvas edge, regardless of that edge pixel's validity).
/// `None` (or an all-valid mask) IS the pinned operator bit-exactly: same
/// passes, same tap order, same stores.
pub(crate) fn box_blur9_valid(
    field: &[f64],
    validity: Option<&[u8]>,
    w: usize,
    h: usize,
) -> Vec<f64> {
    let k = 2 * DEFAULT_FUSION_BLUR_HALF + 1;
    let half = DEFAULT_FUSION_BLUR_HALF as i64;
    let wi = w as i64;
    let hi = h as i64;
    // Horizontal pass into tmp; vertical pass into out. Each tap: pinned
    // edge-replicate for out-of-range coordinates; with a validity mask,
    // in-range invalid taps replicate the center pixel's value.
    let mut tmp = vec![0.0f64; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let center = row + x;
            let mut acc = 0.0;
            for t in 0..k {
                let raw = x as i64 + t as i64 - half;
                if raw < 0 || raw >= wi {
                    acc += field[row + raw.clamp(0, wi - 1) as usize];
                } else {
                    let idx = row + raw as usize;
                    acc += match validity {
                        Some(v) if v[idx] == 0 => field[center],
                        _ => field[idx],
                    };
                }
            }
            tmp[center] = acc / k as f64;
        }
    }
    let mut out = vec![0.0f64; w * h];
    for y in 0..h {
        for x in 0..w {
            let center = y * w + x;
            let mut acc = 0.0;
            for t in 0..k {
                let raw = y as i64 + t as i64 - half;
                if raw < 0 || raw >= hi {
                    acc += tmp[raw.clamp(0, hi - 1) as usize * w + x];
                } else {
                    let idx = raw as usize * w + x;
                    acc += match validity {
                        Some(v) if v[idx] == 0 => tmp[center],
                        _ => tmp[idx],
                    };
                }
            }
            out[center] = acc / k as f64;
        }
    }
    out
}

/// Default fusion recipe render plumbing, pre-blend half: sRGB-encode the
/// linear image tiles **in place** so the blender's Σw·I/Σw runs in gamma
/// (code) space (code-space mixing fits 0.607 codes rms vs 1.884 for a
/// linear-space variant). Call AFTER the score tiles are computed (the score
/// arm encodes internally and needs the linear tiles), and pair with
/// [`fusion_output_code_space_to_linear`] on the blended output.
/// Algorithm-gated by the caller (only `FusionAlgorithm::Default` renders
/// encode); `ExposureWeighted` tiles are untouched. The GPU blend path runs the
/// same plumbing: the kernels are domain-agnostic weighted averages, so the
/// encoded tiles + CPU-computed scores blend identically there.
pub fn fusion_tiles_linear_to_code_space(image_tiles_rgb: &mut [Vec<f32>]) {
    use crate::color::transfer::linear_f32_to_srgb_f32;
    for tile in image_tiles_rgb.iter_mut() {
        for px in tile.as_chunks_mut::<3>().0 {
            for v in px {
                *v = linear_f32_to_srgb_f32(*v);
            }
        }
    }
}

/// Default fusion recipe render plumbing, post-blend half: the fused result
/// left the blender in gamma (code) space; apply the recipe's
/// [`DEFAULT_FUSION_GAIN`] there and sRGB-decode back to linear for the
/// rest of the pipeline (hole fill, patches, tonemap, encode).
/// `F = srgb_decode(min(DEFAULT_FUSION_GAIN · code, 1))`, limited after the
/// gain so that white stays white. RGB channels only — alpha
/// is coverage, not fused content. Pair with
/// [`fusion_tiles_linear_to_code_space`].
pub fn fusion_output_code_space_to_linear(rgba: &mut [f32]) {
    use crate::color::transfer::srgb_f32_to_linear_f32;
    for px in rgba.as_chunks_mut::<4>().0 {
        for v in &mut px[..3] {
            *v = srgb_f32_to_linear_f32((*v * DEFAULT_FUSION_GAIN as f32).min(1.0));
        }
    }
}
/// Well-exposedness Gaussian center/width. DELIBERATE: the HDR midtone
/// weight applies this to *scene-linear* values (0.5 linear ≈ sRGB 187),
/// skewing preference toward brighter content; pinned for render stability
/// rather than re-tuned per call site. This constant doubles as the default
/// of [`FusionScoreParams::sigma`] (the exposure-fusion knob);
/// the HDR midtone weight in `hdr.rs` intentionally keeps the pinned value
/// and does not follow the knob. The default fusion recipe
/// ([`FusionAlgorithm::Default`]) applies the SAME center/width to
/// *sRGB-encoded* luma instead (where center 0.5 is sRGB code 128), via
/// [`channel_well_exposure`].
pub const WELL_EXPOSED_MEAN: f64 = 0.5;
pub const WELL_EXPOSED_SIGMA: f64 = 0.2;

/// The well-exposedness Gaussian `exp(-(ch - center)² / (2σ²))`. pub(crate)
/// so the render-level tests can compute their analytic expectations with
/// the exact same function the score uses.
pub(crate) fn channel_well_exposure(ch: f64, sigma: f64) -> f64 {
    let d = ch - WELL_EXPOSED_MEAN;
    (-(d * d) / (2.0 * sigma * sigma)).exp()
}

pub fn fusion_score_tile(image_rgb: &[f32], weight: &[f32], w: u32, h: u32) -> Vec<f32> {
    fusion_score_tile_with_params(image_rgb, weight, w, h, FusionScoreParams::default())
}

pub fn fusion_score_tile_with_params(
    image_rgb: &[f32],
    weight: &[f32],
    w: u32,
    h: u32,
    params: FusionScoreParams,
) -> Vec<f32> {
    fusion_score_tile_with_params_and_validity(image_rgb, weight, w, h, params, None)
}

/// [`fusion_score_tile_with_params`] with the coverage convention's
/// per-pixel validity mask (see the `blend` module docs): the default
/// recipe's blurred-contrast term averages only valid taps, replicating the
/// center value for in-range missing ones, so a covered pixel's contrast is
/// not contaminated by the zero-filled margin beyond the image's footprint.
/// `None` is the legacy unmasked behavior. The `ExposureWeighted` arm has no spatial
/// term and ignores the mask.
pub fn fusion_score_tile_with_params_and_validity(
    image_rgb: &[f32],
    weight: &[f32],
    w: u32,
    h: u32,
    params: FusionScoreParams,
    validity: Option<&[u8]>,
) -> Vec<f32> {
    let w = w as usize;
    let h = h as usize;
    let px = w * h;
    let mut out = vec![0.0f32; px];
    if px == 0 {
        return out;
    }
    let p_avail = px.min(weight.len()).min(image_rgb.len() / 3);
    use crate::color::transfer::linear_f32_to_srgb_f32;
    let mut lum = vec![0.0f64; px];
    for (p, slot) in lum.iter_mut().enumerate().take(p_avail) {
        let b = p * 3;
        *slot = 0.299 * image_rgb[b] as f64
            + 0.587 * image_rgb[b + 1] as f64
            + 0.114 * image_rgb[b + 2] as f64;
    }
    match params.algorithm {
        FusionAlgorithm::Default => {
            // The default fusion recipe: the weight is the well-exposedness
            // Gaussian on the sRGB-ENCODED luma `v` (NOT the linear `lum`
            // computed above — encoding happens here) times the weak
            // blurred-contrast factor `C̃^wc`, where `C̃` is the 9×9
            // box-blurred encoded luma plus a tiny floor. No
            // saturation term. The weight
            // is scale-free for the Σw·I/Σw blend; the recipe's
            // `DEFAULT_FUSION_GAIN` is a code-space constant applied by the
            // render's code-space plumbing, not through the score.
            let sigma = params.sigma;
            let wc = DEFAULT_FUSION_WC;
            // Encoded luma field v over the whole tile. The blur reads
            // neighbours through `box_blur9_valid`: with a validity mask the
            // in-range missing taps replicate the center ("sample present"
            // convention), so a covered pixel's C̃ near a coverage boundary
            // sees the replicated center instead of the zero-filled margin
            // (the historical footprint-edge score dip); without a mask the
            // pinned edge-replicate behavior is kept (legacy callers).
            let mut v = vec![0.0f64; px];
            for (p, slot) in v.iter_mut().enumerate().take(px.min(image_rgb.len() / 3)) {
                let b = p * 3;
                *slot = 0.299 * f64::from(linear_f32_to_srgb_f32(image_rgb[b]))
                    + 0.587 * f64::from(linear_f32_to_srgb_f32(image_rgb[b + 1]))
                    + 0.114 * f64::from(linear_f32_to_srgb_f32(image_rgb[b + 2]));
            }
            let blurred = box_blur9_valid(&v, validity, w, h);
            for y in 0..h {
                for x in 0..w {
                    let p = y * w + x;
                    if p >= p_avail || weight[p] <= 0.0 {
                        continue;
                    }
                    let gaussian = channel_well_exposure(v[p], sigma);
                    let contrast = (blurred[p] + DEFAULT_FUSION_CONTRAST_FLOOR).powf(wc);
                    out[p] = (gaussian * contrast) as f32;
                }
            }
        }
        FusionAlgorithm::ExposureWeighted => {
            // The per-pixel score is
            // the pure exposure weight `exp(BETA · L)` on the scene-linear
            // luma computed above — no contrast, no saturation terms.
            // `params.sigma` is deliberately unused here: it
            // belongs to the default recipe's well-exposedness Gaussian.
            // The weight is scale-free for the Σw·I/Σw
            // blend, so the cross-tile max normalization upstream stays
            // harmless; the arm's output gain (`EXPOSURE_WEIGHT_GAIN`) is applied
            // post-blend in the render inners, not through the score.
            for y in 0..h {
                for x in 0..w {
                    let p = y * w + x;
                    if p >= p_avail || weight[p] <= 0.0 {
                        continue;
                    }
                    out[p] = ((EXPOSURE_WEIGHT_BETA * lum[p])
                        .min(EXPOSURE_WEIGHT_MAX_EXP)
                        .exp()) as f32;
                }
            }
        }
    }
    out
}

pub fn fusion_score_tiles(
    image_tiles_rgb: &[Vec<f32>],
    weight_tiles: &[Vec<f32>],
    w: u32,
    h: u32,
) -> Vec<Vec<f32>> {
    fusion_score_tiles_with_params(
        image_tiles_rgb,
        weight_tiles,
        w,
        h,
        FusionScoreParams::default(),
    )
}

pub fn fusion_score_tiles_with_params(
    image_tiles_rgb: &[Vec<f32>],
    weight_tiles: &[Vec<f32>],
    w: u32,
    h: u32,
    params: FusionScoreParams,
) -> Vec<Vec<f32>> {
    fusion_score_tiles_with_params_and_validity(image_tiles_rgb, weight_tiles, w, h, params, None)
}

/// [`fusion_score_tiles_with_params`] with the coverage convention's
/// per-image validity masks (see [`fusion_score_tile_with_params_and_validity`]).
pub fn fusion_score_tiles_with_params_and_validity(
    image_tiles_rgb: &[Vec<f32>],
    weight_tiles: &[Vec<f32>],
    w: u32,
    h: u32,
    params: FusionScoreParams,
    validity_tiles: Option<&[Vec<u8>]>,
) -> Vec<Vec<f32>> {
    let mut tiles: Vec<Vec<f32>> = image_tiles_rgb
        .iter()
        .zip(weight_tiles.iter())
        .enumerate()
        .map(|(i, (img, wt))| {
            fusion_score_tile_with_params_and_validity(
                img,
                wt,
                w,
                h,
                params,
                validity_tiles.and_then(|v| v.get(i).map(|t| t.as_slice())),
            )
        })
        .collect();
    let mut max = 0.0f32;
    for tile in &tiles {
        for &s in tile {
            if s > max {
                max = s;
            }
        }
    }
    if max > 0.0 {
        for tile in &mut tiles {
            for s in tile.iter_mut() {
                *s /= max;
            }
        }
    }
    tiles
}

// ---- Fusion-single (`exposurefusesinglebrackets`) ----
//
// Exposure fusion on unbracketed sets: every image is joined by artificial
// darker and brighter copies of itself, which brings out shadow and highlight
// detail much like tone mapping does.

/// Symmetric EV spacing of the artificial fusion-single variants: each real
/// image is joined by copies at `-FUSION_SINGLE_EV_STEP` and
/// `+FUSION_SINGLE_EV_STEP` (i.e. 0/-1/+1 EV at the default), applied as a
/// linear-light scale of `2^EV`. Changing it is a
/// render-visible change for fusion-single users and must be called out.
pub const FUSION_SINGLE_EV_STEP: f64 = 1.0;

/// Linear-light multipliers of the fusion-single variants for one image, in
/// parent / darker / brighter order: `[1, 2^-ev, 2^+ev]`. Power-of-two
/// factors so scaling a linear tile is exact in f32.
pub fn fusion_single_variant_scales(ev_step: f64) -> [f32; 3] {
    [1.0, 2f64.powf(-ev_step) as f32, 2f64.powf(ev_step) as f32]
}

/// Fusion-single per-image variant fusing (in place, one tile assembly).
///
/// For every image this synthesizes the ±EV variant tiles, scores all
/// `3 * n` candidate tiles with the fusion score (`params.algorithm` — the
/// default recipe, or the `ExposureWeighted` arm; the recipe applies wherever
/// fusion runs, fusion-single included) — the variants share their parent's
/// blend-weight footprint exactly, so they can never extend the parent's
/// coverage or move a seam — applies the same cross-tile normalization as
/// [`fusion_score_tiles_with_params`] over the full variant set, then
/// collapses each image's three candidates back into ONE blend input: the
/// score-weighted mean of the variant colors (written back into
/// `image_tiles_rgb`) and the summed normalized score (returned).
/// Algebraically identical to appending the variants as extra per-image
/// blend candidates (`sum_v w_i * s_v * rgb_v / sum_v w_i * s_v`), but it
/// keeps the tile/weight arrays real-image-indexed so every downstream
/// consumer (seam owner lookup, winning-source `image_index`, GPU phase
/// allocation) is untouched. The collapse stays in LINEAR space; the
/// default recipe's code-space encode happens after it (the render's shared
/// plumbing), so the fused composite fuses in code space exactly like plain
/// fusion does.
///
/// Pixels whose three variant scores all vanish (no blend weight) keep the
/// original color and a zero score — the blend contribution is unchanged.
pub fn fusion_single_fuse_tiles(
    image_tiles_rgb: &mut [Vec<f32>],
    weight_tiles: &[Vec<f32>],
    w: u32,
    h: u32,
    params: FusionScoreParams,
) -> Vec<Vec<f32>> {
    fusion_single_fuse_tiles_and_validity(image_tiles_rgb, weight_tiles, None, w, h, params)
}

/// [`fusion_single_fuse_tiles`] with the coverage convention's per-image
/// validity masks (see [`fusion_score_tile_with_params_and_validity`]).
pub fn fusion_single_fuse_tiles_and_validity(
    image_tiles_rgb: &mut [Vec<f32>],
    weight_tiles: &[Vec<f32>],
    validity_tiles: Option<&[Vec<u8>]>,
    w: u32,
    h: u32,
    params: FusionScoreParams,
) -> Vec<Vec<f32>> {
    let n = image_tiles_rgb.len().min(weight_tiles.len());
    let px = (w as usize) * (h as usize);
    let scales = fusion_single_variant_scales(FUSION_SINGLE_EV_STEP);
    let dim = f64::from(scales[1]);
    let bright = f64::from(scales[2]);

    // 1. Raw (unnormalized) scores for every variant of every image; the
    //    variants reuse their parent's weight tile verbatim. Each variant is
    //    scaled from the pristine parent (never accumulated in place).
    let mut variant_scores: Vec<Vec<f32>> = Vec::with_capacity(n * scales.len());
    for (i, image) in image_tiles_rgb.iter().enumerate().take(n) {
        let weight = &weight_tiles[i];
        let validity = validity_tiles.and_then(|v| v.get(i).map(|t| t.as_slice()));
        for &k in &scales {
            let mut scaled = image.clone();
            if k != 1.0 {
                for v in scaled.iter_mut() {
                    *v *= k;
                }
            }
            variant_scores.push(fusion_score_tile_with_params_and_validity(
                &scaled, weight, w, h, params, validity,
            ));
        }
    }

    // 2. Cross-tile normalization: identical rule to
    //    `fusion_score_tiles_with_params`, applied over the whole variant set
    //    so overlap cross-image score ratios stay on the same scale as plain
    //    fusion.
    let mut max = 0.0f32;
    for tile in &variant_scores {
        for &s in tile {
            if s > max {
                max = s;
            }
        }
    }
    let inv_max = if max > 0.0 { 1.0 / max } else { 0.0 };

    // 3. Collapse each image's three candidates into one blend input: the
    //    score-weighted mean of the variant colors goes back into the image
    //    tile, the summed normalized score becomes the image's score tile.
    let mut out_scores: Vec<Vec<f32>> = Vec::with_capacity(n);
    for i in 0..n {
        let s0 = &variant_scores[i * 3];
        let s_dim = &variant_scores[i * 3 + 1];
        let s_bright = &variant_scores[i * 3 + 2];
        let mut score = vec![0.0f32; px];
        let img = &mut image_tiles_rgb[i];
        for p in 0..px.min(s0.len()).min(img.len() / 3) {
            let a = f64::from(s0[p]) * f64::from(inv_max);
            let d = f64::from(s_dim[p]) * f64::from(inv_max);
            let b = f64::from(s_bright[p]) * f64::from(inv_max);
            let total = a + d + b;
            score[p] = total as f32;
            if total > 0.0 {
                let base = p * 3;
                for c in 0..3 {
                    let v = f64::from(img[base + c]);
                    img[base + c] = ((a * v + d * (v * dim) + b * (v * bright)) / total) as f32;
                }
            }
        }
        out_scores.push(score);
    }
    out_scores
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 4;
    const H: u32 = 4;
    const PX: usize = (W * H) as usize;

    fn solid(rgb: [f32; 3]) -> Vec<f32> {
        (0..PX).flat_map(|_| rgb).collect()
    }

    fn all_ones() -> Vec<f32> {
        vec![1.0f32; PX]
    }

    #[test]
    fn mid_gray_scores_higher_than_black_and_white() {
        let weight = all_ones();
        let gray = fusion_score_tile(&solid([0.5, 0.5, 0.5]), &weight, W, H);
        let black = fusion_score_tile(&solid([0.0, 0.0, 0.0]), &weight, W, H);
        let white = fusion_score_tile(&solid([1.0, 1.0, 1.0]), &weight, W, H);
        for p in 0..PX {
            assert!(
                gray[p] > black[p],
                "p={p} gray={} black={}",
                gray[p],
                black[p]
            );
            assert!(
                gray[p] > white[p],
                "p={p} gray={} white={}",
                gray[p],
                white[p]
            );
        }
    }

    #[test]
    fn zero_weight_pixels_get_zero_score() {
        let mut weight = all_ones();
        weight[0] = 0.0;
        weight[5] = -1.0;
        let score = fusion_score_tile(&solid([0.5, 0.5, 0.5]), &weight, W, H);
        assert_eq!(score[0], 0.0);
        assert_eq!(score[5], 0.0);
        for (p, &s) in score.iter().enumerate() {
            if p == 0 || p == 5 {
                continue;
            }
            assert!(s > 0.0, "p={p} s={s}");
        }
    }

    #[test]
    fn score_is_deterministic() {
        let mut image = vec![0.0f32; PX * 3];
        for p in 0..PX {
            let v = (p % 7) as f32 * 0.125;
            image[p * 3] = v;
            image[p * 3 + 1] = v * 0.5;
            image[p * 3 + 2] = 1.0 - v;
        }
        let weight = all_ones();
        let a = fusion_score_tile(&image, &weight, W, H);
        let b = fusion_score_tile(&image, &weight, W, H);
        assert_eq!(a, b);
    }

    /// The default fusion recipe has NO saturation term: two pixels with
    /// identical sRGB-encoded luma but very different chroma spread score
    /// identically. (The encoded-luma convention itself is pinned by
    /// `default_score_is_encoded_luma_gaussian_times_blurred_contrast`.)
    #[test]
    fn default_recipe_score_has_no_saturation_term() {
        let weight = all_ones();
        // [0.5, 0.2, 0.1] vs the gray whose per-channel encoded value has the
        // same luma-weighted encoded luma. Saturated vs neutral, identical
        // score.
        let color_enc_luma = 0.299 * f64::from(crate::color::transfer::linear_f32_to_srgb_f32(0.5))
            + 0.587 * f64::from(crate::color::transfer::linear_f32_to_srgb_f32(0.2))
            + 0.114 * f64::from(crate::color::transfer::linear_f32_to_srgb_f32(0.1));
        let gray_lin = crate::color::transfer::srgb_f32_to_linear_f32(color_enc_luma as f32);
        let sat = fusion_score_tile(&solid([0.5, 0.2, 0.1]), &weight, W, H);
        let gray = fusion_score_tile(&solid([gray_lin; 3]), &weight, W, H);
        for p in 0..PX {
            assert!(
                (sat[p] - gray[p]).abs() < 1e-4,
                "p={p} sat={} gray={} (no saturation term expected)",
                sat[p],
                gray[p]
            );
        }
    }

    #[test]
    fn fusion_score_tiles_uses_min_image_and_weight_count() {
        let images = [
            solid([0.5, 0.5, 0.5]),
            solid([0.0, 0.0, 0.0]),
            solid([1.0, 1.0, 1.0]),
        ];
        let weights = [all_ones(), all_ones()];
        let tiles = fusion_score_tiles(&images, &weights, W, H);
        assert_eq!(tiles.len(), 2);
        let raw0 = fusion_score_tile(&images[0], &weights[0], W, H);
        let raw1 = fusion_score_tile(&images[1], &weights[1], W, H);
        let shared_max = raw0[0].max(raw1[0]);
        for p in 0..PX {
            assert_eq!(tiles[0][p], raw0[p] / shared_max);
            assert_eq!(tiles[1][p], raw1[p] / shared_max);
        }
    }

    // ---- Fusion sigma + algorithm parity ----

    /// The default sigma/algorithm params produce the default recipe's
    /// score, pinned analytically: Gaussian(encoded luma, σ) · (box9(encoded
    /// luma) + floor)^wc on a nontrivial pattern.
    #[test]
    fn default_params_score_is_the_encoded_luma_recipe_analytically() {
        let mut image = vec![0.0f32; PX * 3];
        for p in 0..PX {
            let v = (p % 11) as f32 * 0.09 + 0.02;
            image[p * 3] = v;
            image[p * 3 + 1] = v * 0.7;
            image[p * 3 + 2] = 1.0 - v;
        }
        let weight = all_ones();
        let with_params =
            fusion_score_tile_with_params(&image, &weight, W, H, FusionScoreParams::default());
        // Analytic expectation: per-pixel encoded luma, one 9×9 box blur over
        // the whole field, Gaussian × blurred contrast.
        use crate::color::transfer::linear_f32_to_srgb_f32;
        let enc = |x: f32| f64::from(linear_f32_to_srgb_f32(x));
        let mut v = vec![0.0f64; PX];
        for p in 0..PX {
            v[p] = 0.299 * enc(image[p * 3])
                + 0.587 * enc(image[p * 3 + 1])
                + 0.114 * enc(image[p * 3 + 2]);
        }
        let blurred = box_blur9_valid(&v, None, W as usize, H as usize);
        let sigma = FusionScoreParams::default().sigma;
        for p in 0..PX {
            let expect = (channel_well_exposure(v[p], sigma)
                * (blurred[p] + DEFAULT_FUSION_CONTRAST_FLOOR).powf(DEFAULT_FUSION_WC))
                as f32;
            assert!((with_params[p] - expect).abs() < 1e-5, "p={p}");
        }
        // The params defaults are the module constants (guards against an
        // accidental f32 narrowing of sigma).
        assert_eq!(FusionScoreParams::default().sigma, WELL_EXPOSED_SIGMA);
        assert_eq!(
            FusionScoreParams::default().algorithm,
            FusionAlgorithm::Default
        );
    }

    /// (c) Low sigma concentrates weight on best-exposed
    /// pixels — evaluated on sRGB-ENCODED luma (the recipe's Gaussian
    /// domain, center 0.5 ≈ sRGB code 128). On a near-center tile (linear
    /// 0.21 encodes to ~0.5) vs a far-from-center tile (linear 0.8 encodes
    /// to ~0.92), a smaller sigma must widen the score gap; a larger sigma
    /// must narrow it.
    #[test]
    fn low_sigma_concentrates_weight_on_well_exposed_pixels() {
        let weight = all_ones();
        let near_center = solid([0.21, 0.21, 0.21]);
        let far = solid([0.8, 0.8, 0.8]);
        let low_sigma = FusionScoreParams {
            sigma: 0.1,
            ..FusionScoreParams::default()
        };
        let high_sigma = FusionScoreParams {
            sigma: 0.6,
            ..FusionScoreParams::default()
        };
        let low_gap = fusion_score_tile_with_params(&near_center, &weight, W, H, low_sigma)[0]
            - fusion_score_tile_with_params(&far, &weight, W, H, low_sigma)[0];
        let high_gap = fusion_score_tile_with_params(&near_center, &weight, W, H, high_sigma)[0]
            - fusion_score_tile_with_params(&far, &weight, W, H, high_sigma)[0];
        assert!(low_gap > 0.0);
        assert!(high_gap > 0.0);
        assert!(
            low_gap > high_gap,
            "low sigma ({low_gap}) must dominate best-exposed pixels more than high sigma ({high_gap})"
        );
        // A different sigma must actually change the raw score values. Use
        // an off-center tile: at the exact Gaussian center (d = 0) sigma is
        // a no-op (exp(0) = 1 for any sigma).
        let default_score =
            fusion_score_tile_with_params(&far, &weight, W, H, FusionScoreParams::default());
        let changed = fusion_score_tile_with_params(&far, &weight, W, H, high_sigma);
        assert_ne!(default_score, changed);
    }

    /// (c, continued) The sigma change also survives the cross-tile
    /// normalization in `fusion_score_tiles_with_params` on a synthetic
    /// tile set.
    #[test]
    fn sigma_changes_normalized_tiles() {
        let images = [solid([0.21, 0.21, 0.21]), solid([0.8, 0.8, 0.8])];
        let weights = [all_ones(), all_ones()];
        let defaults =
            fusion_score_tiles_with_params(&images, &weights, W, H, FusionScoreParams::default());
        let shifted = fusion_score_tiles_with_params(
            &images,
            &weights,
            W,
            H,
            FusionScoreParams {
                sigma: 0.4,
                ..FusionScoreParams::default()
            },
        );
        assert_ne!(defaults, shifted);
        // Normalization preserved: the best tile still scores 1.0.
        assert_eq!(shifted[0][0], 1.0);
    }

    /// The serialized algorithm values are pinned; unknown strings are
    /// rejected.
    #[test]
    fn algorithm_serde_values_and_dispatch() {
        let weight = all_ones();
        let image = solid([0.4, 0.6, 0.2]);
        let default_recipe = fusion_score_tile(&image, &weight, W, H);
        let explicit =
            fusion_score_tile_with_params(&image, &weight, W, H, FusionScoreParams::default());
        assert_eq!(default_recipe, explicit);
        assert!(FusionAlgorithm::Default.is_default());
        assert!(!FusionAlgorithm::ExposureWeighted.is_default());
        let json = serde_json::to_string(&FusionAlgorithm::Default).unwrap();
        assert_eq!(json, "\"default\"");
        let back: FusionAlgorithm = serde_json::from_str(&json).unwrap();
        assert_eq!(back, FusionAlgorithm::Default);
        let json = serde_json::to_string(&FusionAlgorithm::ExposureWeighted).unwrap();
        assert_eq!(json, "\"ptgui12\"");
        let back: FusionAlgorithm = serde_json::from_str(&json).unwrap();
        assert_eq!(back, FusionAlgorithm::ExposureWeighted);
        let err = serde_json::from_str::<FusionAlgorithm>("\"ptgui13\"").unwrap_err();
        assert!(format!("{err}").contains("unknown variant"));
        let err = serde_json::from_str::<FusionAlgorithm>("\"ptgui11\"").unwrap_err();
        assert!(format!("{err}").contains("unknown variant"));
    }

    /// `ExposureWeighted`: the score is exactly
    /// `exp(EXPOSURE_WEIGHT_BETA · L)` on the scene-linear luma, and `sigma` (the
    /// default arm's Gaussian width) must not influence it.
    #[test]
    fn exposure_weighted_score_is_pure_exposure_weight_and_ignores_sigma() {
        let weight = all_ones();
        let image = solid([0.3, 0.5, 0.7]);
        let luma = 0.299f64 * 0.3 + 0.587 * 0.5 + 0.114 * 0.7;
        let expected = (0.890f64 * luma).exp() as f32;
        let score = fusion_score_tile_with_params(&image, &weight, W, H, {
            FusionScoreParams {
                algorithm: FusionAlgorithm::ExposureWeighted,
                ..FusionScoreParams::default()
            }
        });
        for (p, &s) in score.iter().enumerate() {
            assert_eq!(s, expected, "p={p}");
        }
        let sigma_variant = FusionScoreParams {
            sigma: 0.7,
            algorithm: FusionAlgorithm::ExposureWeighted,
        };
        assert_eq!(
            fusion_score_tile_with_params(&image, &weight, W, H, sigma_variant),
            score,
            "sigma must be inert for the exposure-weighted arm"
        );
        // Brighter linear content scores strictly higher (monotone exposure
        // weight — the arm has no mid-centered preference).
        let bright = fusion_score_tile_with_params(&solid([0.8, 0.8, 0.8]), &weight, W, H, {
            FusionScoreParams {
                algorithm: FusionAlgorithm::ExposureWeighted,
                ..FusionScoreParams::default()
            }
        });
        let dim = fusion_score_tile_with_params(&solid([0.2, 0.2, 0.2]), &weight, W, H, {
            FusionScoreParams {
                algorithm: FusionAlgorithm::ExposureWeighted,
                ..FusionScoreParams::default()
            }
        });
        assert!(bright[0] > dim[0]);
    }

    /// `ExposureWeighted` has no contrast term: two pixels with identical luma but
    /// different local structure must score identically (the default
    /// recipe's contrast term is spatially smeared — see
    /// `default_contrast_term_is_blurred_not_pixel_level`).
    #[test]
    fn exposure_weighted_score_has_no_contrast_term() {
        let weight = all_ones();
        // Row 0 = [0.5, 0.5, 0.6, 0.4], every other pixel 0.5. Pixels (0,0)
        // and (1,0) share luma 0.5; (0,0) is flat while (1,0) sits next to
        // the 0.6 spike.
        let mut image = vec![0.5f32; PX * 3];
        for x in 0..W as usize {
            let v = match x {
                2 => 0.6,
                3 => 0.4,
                _ => 0.5,
            };
            image[x * 3] = v;
            image[x * 3 + 1] = v;
            image[x * 3 + 2] = v;
        }
        let params = FusionScoreParams {
            algorithm: FusionAlgorithm::ExposureWeighted,
            ..FusionScoreParams::default()
        };
        let score = fusion_score_tile_with_params(&image, &weight, W, H, params);
        assert_eq!(score[0], score[1], "same luma must score identically");
    }

    /// Default fusion recipe: the score is exactly
    /// `Gaussian(v, σ) · (box9(v) + floor)^wc` on the sRGB-ENCODED luma, and
    /// the two-tile score RATIO equals the fitted weight-ratio model
    /// `r = exp(((v_d−0.5)² − (v_b−0.5)²)/(2σ²)) · ((C̃_b)/(C̃_d))^wc` —
    /// which is what makes the Σw·I/Σw blend reproduce
    /// `F_code = gain · (r·v_b + v_d)/(r + 1)` on a bracket pair.
    #[test]
    fn default_score_is_encoded_luma_gaussian_times_blurred_contrast() {
        let weight = all_ones();
        // Solid tiles: blur of a solid field is the field itself, so the
        // analytic model is exact. The tiles are LINEAR (the render feeds
        // linear tiles); the recipe encodes internally, so the analytic v is
        // the luma of the sRGB-ENCODED channels.
        let bright = solid([0.8, 0.8, 0.8]);
        let dark = solid([0.2, 0.2, 0.2]);
        let sigma = FusionScoreParams::default().sigma;
        let enc = |lin: f64| f64::from(crate::color::transfer::linear_f32_to_srgb_f32(lin as f32));
        let v_b = 0.299 * enc(0.8) + 0.587 * enc(0.8) + 0.114 * enc(0.8);
        let v_d = 0.299 * enc(0.2) + 0.587 * enc(0.2) + 0.114 * enc(0.2);
        let c_b = (box_blur9_valid(&[v_b; PX], None, W as usize, H as usize)[0]
            + DEFAULT_FUSION_CONTRAST_FLOOR)
            .powf(DEFAULT_FUSION_WC);
        let c_d = (box_blur9_valid(&[v_d; PX], None, W as usize, H as usize)[0]
            + DEFAULT_FUSION_CONTRAST_FLOOR)
            .powf(DEFAULT_FUSION_WC);
        let g_b = channel_well_exposure(v_b, sigma);
        let g_d = channel_well_exposure(v_d, sigma);
        let score_b = fusion_score_tile_with_params(&bright, &weight, W, H, {
            FusionScoreParams {
                algorithm: FusionAlgorithm::Default,
                ..FusionScoreParams::default()
            }
        });
        let score_d = fusion_score_tile_with_params(&dark, &weight, W, H, {
            FusionScoreParams {
                algorithm: FusionAlgorithm::Default,
                ..FusionScoreParams::default()
            }
        });
        for p in 0..PX {
            assert!((score_b[p] - (g_b * c_b) as f32).abs() < 1e-5, "p={p}");
            assert!((score_d[p] - (g_d * c_d) as f32).abs() < 1e-5, "p={p}");
        }
        // Weight-ratio identity vs the fitted contract form.
        let r_scores = f64::from(score_b[0]) / f64::from(score_d[0]);
        let r_model = (g_b * c_b) / (g_d * c_d);
        assert!((r_scores - r_model).abs() < 1e-4);
        let r_contract = ((v_d - WELL_EXPOSED_MEAN) * (v_d - WELL_EXPOSED_MEAN)
            - (v_b - WELL_EXPOSED_MEAN) * (v_b - WELL_EXPOSED_MEAN))
            / (2.0 * sigma * sigma);
        let r_expected = r_contract.exp()
            * ((v_b + DEFAULT_FUSION_CONTRAST_FLOOR) / (v_d + DEFAULT_FUSION_CONTRAST_FLOOR))
                .powf(DEFAULT_FUSION_WC);
        assert!((r_model - r_expected).abs() < 1e-9);
    }

    /// The default recipe uses sigma: changing it must
    /// change the score on off-center content — unlike `ExposureWeighted`,
    /// which is inert.
    #[test]
    fn default_score_respects_sigma() {
        let weight = all_ones();
        let image = solid([0.3, 0.3, 0.3]);
        let defaults = fusion_score_tile_with_params(&image, &weight, W, H, {
            FusionScoreParams {
                algorithm: FusionAlgorithm::Default,
                ..FusionScoreParams::default()
            }
        });
        let shifted = fusion_score_tile_with_params(
            &image,
            &weight,
            W,
            H,
            FusionScoreParams {
                algorithm: FusionAlgorithm::Default,
                sigma: 0.4,
            },
        );
        assert_ne!(
            defaults, shifted,
            "sigma must be live for the default recipe"
        );
        // Monotone: a wider sigma lifts off-center values toward 1.
        assert!(shifted[0] > defaults[0]);
    }

    /// The default recipe's contrast term is a BLURRED value (not a pixel
    /// Laplacian): the influence of a spike on the score decays with
    /// distance from the structure (its 9-px window).
    #[test]
    fn default_contrast_term_is_blurred_not_pixel_level() {
        const W2: usize = 16;
        const H2: usize = 4;
        let px2 = W2 * H2;
        // A single 0.9 spike at x=2 in an otherwise flat 0.5 tile.
        let mut image = vec![0.5f32; px2 * 3];
        image[2 * 3] = 0.9;
        image[2 * 3 + 1] = 0.9;
        image[2 * 3 + 2] = 0.9;
        let weight = vec![1.0f32; px2];
        let score = fusion_score_tile_with_params(&image, &weight, W2 as u32, H2 as u32, {
            FusionScoreParams {
                algorithm: FusionAlgorithm::Default,
                ..FusionScoreParams::default()
            }
        });
        // Adjacent to the spike (its window includes it) scores higher than
        // a pixel far away (window clear of it): the term is spatially
        // smeared, not edge-localized.
        let near = score[1];
        let far = score[7];
        assert!(
            near > far,
            "blur must decay the spike influence with distance: near={near} far={far}"
        );
        // The term is live: a fully flat tile scores strictly below the
        // near-spike pixel (blurred value 0.5 vs pulled toward the spike).
        let flat =
            fusion_score_tile_with_params(&vec![0.5f32; px2 * 3], &weight, W2 as u32, H2 as u32, {
                FusionScoreParams {
                    algorithm: FusionAlgorithm::Default,
                    ..FusionScoreParams::default()
                }
            });
        assert!(near > flat[1]);
    }

    /// The default recipe's box blur reproduces the analysis' `box9` (9×9
    /// mean with edge-replicate padding) on a nontrivial pattern.
    /// Coverage convention (blend::mod docs): the default recipe's blurred
    /// contrast must not see the zero-filled margin beyond an image's
    /// footprint. On a plate that is constant 0.5 over its valid region and
    /// zero beyond (the pre-fix plate shape at true coverage edges), the
    /// masked score at the last valid column equals the deep-interior score
    /// exactly (invalid taps replicate the center), while the legacy
    /// unmasked blur dips.
    #[test]
    fn contrast_blur_replicates_invalid_neighbours() {
        const W2: usize = 32;
        const H2: usize = 8;
        let px2 = W2 * H2;
        let k = 20usize; // validity ends before x=k
        let mut image = vec![0.0f32; px2 * 3];
        let mut validity = vec![0u8; px2];
        for y in 0..H2 {
            for x in 0..W2 {
                let p = y * W2 + x;
                if x < k {
                    image[p * 3] = 0.5;
                    image[p * 3 + 1] = 0.5;
                    image[p * 3 + 2] = 0.5;
                    validity[p] = 1;
                }
            }
        }
        let weight = vec![1.0f32; px2]; // score gate is weight>0; validity
                                        // drives the blur
        let masked = fusion_score_tile_with_params_and_validity(
            &image,
            &weight,
            W2 as u32,
            H2 as u32,
            FusionScoreParams::default(),
            Some(&validity),
        );
        let legacy = fusion_score_tile_with_params(
            &image,
            &weight,
            W2 as u32,
            H2 as u32,
            FusionScoreParams::default(),
        );
        let interior = 4 * W2 + 4;
        let boundary = 4 * W2 + (k - 1);
        // Masked: constant field => every valid pixel scores identically.
        assert!(
            (masked[boundary] - masked[interior]).abs() < 1e-6,
            "masked boundary {} vs interior {}",
            masked[boundary],
            masked[interior]
        );
        // Legacy: the zero-filled margin dips the blurred contrast at the
        // boundary (the artifact the convention removes).
        assert!(
            legacy[boundary] < legacy[interior] - 1e-4,
            "legacy boundary {} must dip below interior {}",
            legacy[boundary],
            legacy[interior]
        );
        // None validity stays bit-identical to the legacy entry point.
        let none = fusion_score_tile_with_params_and_validity(
            &image,
            &weight,
            W2 as u32,
            H2 as u32,
            FusionScoreParams::default(),
            None,
        );
        assert_eq!(none, legacy);
    }

    #[test]
    fn box_blur9_valid_matches_edge_replicate_mean() {
        const BW: usize = 13;
        const BH: usize = 11;
        let field: Vec<f64> = (0..BW * BH)
            .map(|p| ((p * 37) % 91) as f64 / 91.0)
            .collect();
        let got = box_blur9_valid(&field, None, BW, BH);
        // Naive reference: clamp indices into range, sum 81 taps.
        let k = 2 * DEFAULT_FUSION_BLUR_HALF + 1;
        for y in 0..BH {
            for x in 0..BW {
                let mut acc = 0.0;
                for dy in 0..k {
                    let sy = (y + dy)
                        .saturating_sub(DEFAULT_FUSION_BLUR_HALF)
                        .min(BH - 1);
                    for dx in 0..k {
                        let sx = (x + dx)
                            .saturating_sub(DEFAULT_FUSION_BLUR_HALF)
                            .min(BW - 1);
                        acc += field[sy * BW + sx];
                    }
                }
                assert!((got[y * BW + x] - acc / (k * k) as f64).abs() < 1e-12);
            }
        }
    }

    /// The code-space plumbing pair: encoding tiles then decoding the fused
    /// output with the gain reproduces `srgb_decode(0.925 · code)` — NOT a
    /// linear-light scaling — and the helpers touch RGB only.
    #[test]
    fn fusion_code_space_plumbing_applies_gain_in_code_space() {
        let x = 0.25f32; // linear
        let mut tiles = vec![vec![x, x, x, 0.7, 0.7, 0.7, 2.0, 2.0, 2.0]];
        fusion_tiles_linear_to_code_space(&mut tiles);
        let code = tiles[0][0];
        let enc_expected = crate::color::transfer::linear_f32_to_srgb_f32(x);
        assert_eq!(code, enc_expected, "encode must be the plain sRGB encode");
        // Simulate the blend passing the encoded tile through untouched.
        let mut rgba = vec![code, code, code, 1.0];
        fusion_output_code_space_to_linear(&mut rgba);
        let expected = {
            let c = code * DEFAULT_FUSION_GAIN as f32;
            crate::color::transfer::srgb_f32_to_linear_f32(c)
        };
        assert_eq!(rgba[0], expected);
        // Code-space gain is NOT expressible as a linear-light gain (the
        // sign of the difference depends on the luminance region — encode
        // curvature); here it lands strictly below.
        let linear_gain = x * DEFAULT_FUSION_GAIN as f32;
        assert!(
            (rgba[0] - linear_gain).abs() > 1e-6,
            "decode(0.925·enc(x)) must differ from the linear gain 0.925·x"
        );
        // White is reachable and is the limit.
        for code in [DEFAULT_FUSION_MAX_CODE as f32, 1.3] {
            let mut white = vec![code, code, code, 1.0];
            fusion_output_code_space_to_linear(&mut white);
            assert!((white[0] - 1.0).abs() < 1e-6, "{white:?}");
        }
        // Alpha untouched, HDR-range inputs clamp at code 1.0 (LDR fusion
        // domain; the encode's top end is
        // 1.0 within f32 rounding, like the sibling u8/u16 encoders).
        assert_eq!(rgba[3], 1.0);
        assert!(tiles[0][6] > 0.999);
    }

    #[test]
    fn variant_scales_are_symmetric_powers_of_two() {
        let scales = fusion_single_variant_scales(FUSION_SINGLE_EV_STEP);
        assert_eq!(scales, [1.0, 0.5, 2.0]);
        // Any step must keep parent = 1 and dim*bright ≈ 1 (exact powers of
        // two in f32 for whole-EV steps keep the linear-light rescale
        // rounding-free).
        for step in [0.5f64, 1.0, 1.5, 2.0] {
            let s = fusion_single_variant_scales(step);
            assert_eq!(s[0], 1.0);
            assert!((f64::from(s[1]) * f64::from(s[2]) - 1.0).abs() < 1e-6);
        }
        let one = fusion_single_variant_scales(1.0);
        assert_eq!(one[1] * one[2], 1.0f32);
    }

    /// The core fusion-single recovery property (epic handover §3 item 3):
    /// on a tile with one blown-highlight half and one crushed-shadow half,
    /// the fused composite value must land strictly closer to the
    /// correctly-exposed brightness than the plain 0EV-only path (which, for
    /// a single image, just passes the original pixel through).
    #[test]
    fn fusion_single_recovers_blown_highlight_and_crushed_shadow() {
        // Left half 0.9 (blown, correct exposure 0.45 = the -1EV copy),
        // right half 0.15 (crushed, correct exposure 0.3 = the +1EV copy).
        // Flat halves keep the blurred-contrast score term identical
        // across variants, so well-exposedness alone drives the fusion.
        const W: u32 = 8;
        const H: u32 = 4;
        let px = (W * H) as usize;
        let mut image = vec![0.0f32; px * 3];
        for p in 0..px {
            let x = p % W as usize;
            let v = if x < W as usize / 2 { 0.9 } else { 0.15 };
            image[p * 3] = v;
            image[p * 3 + 1] = v;
            image[p * 3 + 2] = v;
        }
        let weight = vec![1.0f32; px];

        let mut fused_tiles = vec![image.clone()];
        let scores = fusion_single_fuse_tiles(
            &mut fused_tiles,
            &[weight],
            W,
            H,
            FusionScoreParams::default(),
        );
        let fused_image = &fused_tiles[0];

        let interior = (2, 2); // x=2 (blown half), y=2 interior
        let p = interior.1 * W as usize + interior.0;
        let fused_v = fused_image[p * 3];
        assert!(
            fused_v > 0.45 && fused_v < 0.9,
            "blown pixel must fuse toward the -1EV copy: got {fused_v}"
        );
        assert!(
            (fused_v - 0.45f32).abs() < (0.9f32 - 0.45).abs(),
            "fused value {fused_v} must be closer to the correctly-exposed 0.45 than plain 0EV-only (0.9)"
        );

        let shadow_x = W as usize - 3; // interior of the crushed half
        let ps = interior.1 * W as usize + shadow_x;
        let fused_s = fused_image[ps * 3];
        assert!(
            fused_s > 0.15 && fused_s < 0.3,
            "crushed pixel must fuse toward the +1EV copy: got {fused_s}"
        );
        assert!(
            (fused_s - 0.3f32).abs() < (0.3f32 - 0.15).abs(),
            "fused value {fused_s} must be closer to the correctly-exposed 0.3 than plain 0EV-only (0.15)"
        );
        // The aggregate score is strictly positive where the parent had
        // blend weight.
        assert!(scores[0][p] > 0.0);
        assert!(scores[0][ps] > 0.0);
    }

    #[test]
    fn fusion_single_zero_weight_keeps_original_color_and_zero_score() {
        const W: u32 = 4;
        const H: u32 = 2;
        let px = (W * H) as usize;
        let image = vec![0.6f32; px * 3];
        let mut weight = vec![1.0f32; px];
        weight[0] = 0.0;
        let original = image.clone();
        let mut fused_tiles = vec![image];
        let scores = fusion_single_fuse_tiles(
            &mut fused_tiles,
            &[weight],
            W,
            H,
            FusionScoreParams::default(),
        );
        let fused = &fused_tiles[0];
        for c in 0..3 {
            assert_eq!(fused[c], original[c], "zero-weight pixel must be untouched");
        }
        assert_eq!(scores[0][0], 0.0);
        // Weighted pixels still fuse: on this flat 0.6 tile the dim (-1EV,
        // 0.3) copy scores closest to the well-exposedness center, so the
        // fused value is pulled below the parent but stays far from either
        // degenerate end.
        let v = fused[4 * 3];
        assert!(
            v < 0.6 && v > 0.3,
            "flat 0.6 tile must fuse toward the better-exposed dim copy: got {v}"
        );
        assert!(
            (0.6f32 - v).abs() > 1e-3,
            "fusion must actually change the pixel: got {v}"
        );
    }

    /// The aggregate fused score must equal the sum of the three normalized
    /// variant scores — this is what makes the collapse algebraically
    /// identical to appending the variants as blend candidates.
    #[test]
    fn fusion_single_score_is_sum_of_normalized_variant_scores() {
        const W: u32 = 4;
        const H: u32 = 4;
        let px = (W * H) as usize;
        let mut image = vec![0.0f32; px * 3];
        for p in 0..px {
            let v = (p % 13) as f32 * 0.07 + 0.05;
            image[p * 3] = v;
            image[p * 3 + 1] = v * 0.8;
            image[p * 3 + 2] = 1.0 - v;
        }
        let weight = vec![1.0f32; px];
        let scales = fusion_single_variant_scales(FUSION_SINGLE_EV_STEP);
        let mut raws = Vec::new();
        for &k in &scales {
            let mut scaled = image.clone();
            if k != 1.0 {
                for v in scaled.iter_mut() {
                    *v *= k;
                }
            }
            raws.push(fusion_score_tile_with_params(
                &scaled,
                &weight,
                W,
                H,
                FusionScoreParams::default(),
            ));
        }
        let mut max = 0.0f32;
        for tile in &raws {
            for &s in tile {
                if s > max {
                    max = s;
                }
            }
        }
        let mut fused_tiles = vec![image.clone()];
        let scores = fusion_single_fuse_tiles(
            &mut fused_tiles,
            &[weight],
            W,
            H,
            FusionScoreParams::default(),
        );
        for p in 0..px {
            let expect = (raws[0][p] + raws[1][p] + raws[2][p]) / max;
            assert!((scores[0][p] - expect).abs() < 1e-5, "p={p}");
        }
    }
}
