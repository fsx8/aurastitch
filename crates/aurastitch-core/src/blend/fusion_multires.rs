//! The multi-resolution operator of the default exposure fusion.
//!
//! The per-pixel default fusion recipe (`blend::score`
//! [`crate::blend::score::FusionAlgorithm::Default`]) covers the fine scale.
//! This operator adds a TWO-LEVEL Gaussian pyramid stage over the fused
//! candidates in sRGB-encoded code space. Its constants were fitted to
//! measured reference renders of three bracket sets (agreement ±0.07):
//!
//! ```text
//! family    : Gaussian reduce/expand (Burt-style), sigma = 1.2
//!             reduce  = separable 9-tap normalized exp(-x²/2σ²)
//!                       (radius ceil(3σ) = 4), reflect padding, [::2]
//!             expand  = phase-split DC-normalized interpolation from the
//!                       same taps (the laplacian
//!                       collapse therefore reconstructs exactly)
//! levels    : N = 2 — three bands; levels 0–1 carry the per-pixel contract
//!             fused with the weight map at each level's own scale, level 2
//!             (the coarse Gaussian, ~4–8 px scale) is the modification:
//!             mean amplified by gamma = 1.313, weight excursions
//!             compressed to a_eff = 0.5 + A_FLAT·(a − 0.5), A_FLAT = 0.264
//!             (closed form: effective coarse gain 1.215× = 0.925·γ)
//! domain    : sRGB-encoded code space end to end (the recipe's encode /
//!             0.925-gain plumbing in `blend::score` brackets this
//!             operator; the gain is applied AFTER the collapse by the
//!             existing post-blend step — scalar, so it commutes with the
//!             linear pyramid exactly as the fit's per-band gain did)
//! ```
//!
//! Exact per-level form: the fused
//! code-space plate is
//!
//! ```text
//! fused = c0 + expand(c1 + expand(m2))
//!       = c0 + expand(c1) + upchain2(m2)         (expand is linear)
//! c0    = Σ_i α_i  · L_i[0]                      (per-pixel contract band)
//! c1    = Σ_i α_i¹ · L_i[1]                      (scale-matched contract;
//!                                                 α_i¹ = reduce(α_i))
//! m2    = γ·(Σ_i μ_i²·G_i[2]/K)·S2 + s·Σ_i (α_i² − c_i)·G_i[2]
//!         with α_i² = reduce²(α_i), μ_i² = reduce²([α_i > 0]) the
//!         candidate-membership mass, S2 = Σ α_i², K = Σ μ_i² and
//!         c_i = S2·μ_i²/K the uniform per-member weight × mass
//! ```
//!
//! with L_i[l] the laplacian bands of candidate plate i and G_i[2] its
//! coarse Gaussian. For the two-candidate full-coverage fixture
//! (μ = 1, S2 = K = 2 → c_i = 0.5) this is exactly the fitted basis
//! term-for-term (with (γ,s) = (1,1) at levels 0–1): c0 + expand(c1) are the fit's
//! level-0/1 terms and upchain2(γ·0.5(b₂+d₂) + s·(w₂−0.5)(b₂−d₂)) its
//! level-2 term. The membership-mass form generalizes: plates with zero
//! effective weight never enter the coarse mean, k=1 kills the excursion,
//! equal weights kill it, and coverage fades damp the mass smoothly
//! instead of a 1/k blow-up (interior full coverage is numerically the
//! pinned pair).
//!
//! A shortcut (per-pixel fused plate + the coarse
//! delta) is deliberately NOT used: it replaces c0 + expand(c1) with the
//! plain per-pixel plate and skips the level-1 weight smoothing — measured
//! cost rms 5.35 / max 53 codes vs the exact scheme, localized
//! at strong weight transitions. Nothing in the tiled
//! architecture demands it (the pyramid needs only [`FUSION_MULTIGRES_HALO`]
//! context, see below), so the exact form ships.
//!
//! Production wiring notes:
//!
//! * Candidates are the per-tile image plates **in code space** (the
//!   render encodes them before blending for this recipe), and the per-pixel
//!   contract weight map α is the normalized effective blend weight
//!   `soften(seam weight) · score / Σ` — exactly the convex weights the
//!   per-pixel blenders imply, so seam, feather, blend-priority and
//!   fusion-single semantics enter the operator through the same field the
//!   old per-pixel blend used. Σα = 1 identically wherever coverage exists,
//!   and the reduce is linear, so the pyramid needs NO per-level weight
//!   renormalization and coverage boundaries fade naturally instead of
//!   normalizing back to full scale.
//! * Zero-coverage pixels stay exactly 0 (the pyramid's coarse bleed into
//!   them is masked off — hole semantics and the hole-fill pipeline are
//!   unchanged); covered pixels near a coverage boundary keep the genuine
//!   bleed of the margin step.
//! * The operator clamps the fused code after reconstruction (the γ
//!   amplification can overshoot the bracket range). The upper limit is what
//!   the output gain turns into 1: a limit of 1 here would make 0.925 the
//!   brightest code a render can hold.
//! * Tiling: the pyramid is computed per work tile. A full-res output pixel
//!   depends on input within ~±30 px (reduce²/expand support), so fusion
//!   renders run with at least [`FUSION_MULTIGRES_HALO`] work-tile halo;
//!   the reflect padding only ever acts at the true canvas boundary, same
//!   as the analysis' plate edges.
//! * GPU port: `aurastitch_gpu::fusion_multires` +
//!   `shaders/blend_fusion_multires.wgsl` mirror this operator op-for-op
//!   (true-reflection reduce, phase-split expand with dropped out-of-range
//!   taps, membership-mass coarse band) for the u8 render path; THIS
//!   module remains the reference implementation (the rgb16/f32 inners and
//!   the `ExposureWeighted` arm stay CPU-only, and every GPU change is gated
//!   against it: kernel goldens ≤ 1e-3 linear, ≤ 1 u8 end-to-end in
//!   `crates/aurastitch-core/tests/gpu_parity.rs`).
//!   [`crate::final_render_quality::QualityRenderParams::fusion_gpu_parity`]
//!   gates the stage: default recipe eligible, `ExposureWeighted` refused.

use crate::blend::score::DEFAULT_FUSION_MAX_CODE;
use crate::blend::{effective_weight, softened_weights, BlendTileContext, Blender, TileRGBA};
use crate::Error;

/// Pinned reduce/expand kernel width (Gaussian σ = 1.2,
/// radius `ceil(3σ)` = 4 → 9 taps, normalized, applied separably).
pub const FUSION_MULTIGRES_SIGMA: f64 = 1.2;

/// Level-2 mean amplification γ.
///
/// Fits on separate bracket sets put (γ, s) between (1.246, 0.396) and
/// (1.313, 0.347), which is within the measurement slack of ±0.1; the shipped
/// pair comes from the set that identifies the operator best. The GPU side
/// mirrors these constants (`aurastitch_gpu::fusion_multires::GAMMA2`/`S2`);
/// the end-to-end `gpu_parity` gate catches drift between them.
pub const FUSION_MULTIGRES_GAMMA2: f64 = 1.313;

/// Level-2 weight-excursion factor s (the
/// closed form is s = γ·A_FLAT, i.e. the coarse band is
/// `γ·mean + s·(w₂ − 0.5)·diff` — effective gain `0.925·γ = 1.215×` and
/// `a_eff = 0.5 + 0.264·(a − 0.5)`).
pub const FUSION_MULTIGRES_S2: f64 = 0.347;

/// Level-2 weight-flattening slope A_FLAT = s/γ ≈ 0.264:
/// `a_eff = 0.5 + A_FLAT·(a − 0.5)`.
pub const FUSION_MULTIGRES_A_FLAT: f64 = 0.264;

/// Minimum work-tile halo for fusion renders. The pinned pyramid's support
/// at a full-res pixel is ~±30 px (reduce kernel radius 4 twice plus the
/// two expand interpolations); 48 mirrors the multiband halo convention
/// (`2^(levels+1)` for small level counts) with margin. Fusion renders take
/// `max(blend-mode halo, this)`; fusion-off renders are untouched.
pub const FUSION_MULTIGRES_HALO: u32 = 48;

/// The pyramid always has exactly three bands (N = 2).
const PYR_LEVELS: usize = 2;

/// Normalized Gaussian taps, `exp(-x²/2σ²)` at x = -4..4, sum 1,
/// with σ = 1.2.
fn gauss_taps() -> [f32; 9] {
    let sigma = FUSION_MULTIGRES_SIGMA as f32;
    let mut taps = [0.0f32; 9];
    let mut sum = 0.0f64;
    for (i, t) in taps.iter_mut().enumerate() {
        let x = i as f32 - 4.0;
        let v = (-(x * x) / (2.0 * sigma * sigma)).exp();
        *t = v;
        sum += f64::from(v);
    }
    for t in taps.iter_mut() {
        *t = (f64::from(*t) / sum) as f32;
    }
    taps
}

/// True reflection (`scipy correlate1d mode="reflect"`, `np.pad
/// mode="reflect"` — the edge pixel is not repeated; verified against
/// np.pad: index -1 reads 1, -2 reads 2; index n reads n-2, n+1 reads
/// n-3). Iterates the fold for kernel-sized excursions and degenerate
/// 1-px dimensions.
fn reflect(i: i64, n: usize) -> usize {
    let n = n as i64;
    if n == 1 {
        return 0;
    }
    let mut j = i;
    while j < 0 || j >= n {
        if j < 0 {
            j = -j;
        } else {
            j = 2 * n - 2 - j;
        }
    }
    j as usize
}

/// Pinned reduce: separable 9-tap Gaussian (vertical pass first, mirroring
/// the analysis' `correlate1d(axis=0)` then `axis=1`), reflect padding,
/// then even-index subsampling → `ceil(n/2)` per axis. DC-preserving.
fn reduce_scalar(field: &[f32], w: usize, h: usize, taps: &[f32; 9]) -> (usize, usize, Vec<f32>) {
    let ow = w.div_ceil(2);
    let oh = h.div_ceil(2);
    // Vertical blur into tmp (full width, full height), then horizontal, then
    // subsample.
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f64;
            for (t, &tap) in taps.iter().enumerate() {
                if tap == 0.0 {
                    continue;
                }
                let sy = reflect(y as i64 + t as i64 - 4, h);
                acc += f64::from(field[sy * w + x]) * f64::from(tap);
            }
            tmp[y * w + x] = acc as f32;
        }
    }
    let mut out = vec![0.0f32; ow * oh];
    for y in 0..oh {
        let sy = y * 2;
        for x in 0..ow {
            let sx = x * 2;
            let mut acc = 0.0f64;
            for (t, &tap) in taps.iter().enumerate() {
                if tap == 0.0 {
                    continue;
                }
                let px = reflect(sx as i64 + t as i64 - 4, w);
                acc += f64::from(tmp[sy * w + px]) * f64::from(tap);
            }
            out[y * ow + x] = acc as f32;
        }
    }
    (ow, oh, out)
}

/// RGB variant of [`reduce_scalar`] (interleaved RGB, same separable passes).
fn reduce_rgb(field: &[f32], w: usize, h: usize, taps: &[f32; 9]) -> (usize, usize, Vec<f32>) {
    let ow = w.div_ceil(2);
    let oh = h.div_ceil(2);
    let mut tmp = vec![0.0f32; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f64; 3];
            for (t, &tap) in taps.iter().enumerate() {
                if tap == 0.0 {
                    continue;
                }
                let sy = reflect(y as i64 + t as i64 - 4, h);
                let si = (sy * w + x) * 3;
                for c in 0..3 {
                    acc[c] += f64::from(field[si + c]) * f64::from(tap);
                }
            }
            let di = (y * w + x) * 3;
            tmp[di] = acc[0] as f32;
            tmp[di + 1] = acc[1] as f32;
            tmp[di + 2] = acc[2] as f32;
        }
    }
    let mut out = vec![0.0f32; ow * oh * 3];
    for y in 0..oh {
        let sy = y * 2;
        for x in 0..ow {
            let sx = x * 2;
            let mut acc = [0.0f64; 3];
            for (t, &tap) in taps.iter().enumerate() {
                if tap == 0.0 {
                    continue;
                }
                let px = reflect(sx as i64 + t as i64 - 4, w);
                let si = (sy * w + px) * 3;
                for c in 0..3 {
                    acc[c] += f64::from(tmp[si + c]) * f64::from(tap);
                }
            }
            let di = (y * ow + x) * 3;
            out[di] = acc[0] as f32;
            out[di + 1] = acc[1] as f32;
            out[di + 2] = acc[2] as f32;
        }
    }
    (ow, oh, out)
}

/// Scalar variant of the pinned expand, kept for the reconstruction /
/// convention unit tests (the blender itself only expands RGB plates).
#[cfg(test)]
fn expand_scalar(
    src: &[f32],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    even_taps: &[f32; 5],
    odd_taps: &[f32; 4],
) -> Vec<f32> {
    // Vertical pass: (sw, sh) -> (sw, dh).
    // Even out rows read source rows i-2..i+2 (even tap offsets), odd out
    // rows i-1..i+2 (odd tap offsets); out-of-range reads dropped.
    let mut tmp = vec![0.0f32; sw * dh];
    for y in 0..dh {
        let i = (y / 2) as i64;
        let (taps, base): (&[f32], i64) = if y % 2 == 0 {
            (&even_taps[..], i - 2)
        } else {
            (&odd_taps[..], i - 1)
        };
        for (k, &wt) in taps.iter().enumerate() {
            let s = base + k as i64;
            if s >= 0 && (s as usize) < sh {
                let row = (s as usize) * sw;
                for x in 0..sw {
                    tmp[y * sw + x] += wt * src[row + x];
                }
            }
        }
    }
    // Horizontal pass: (sw, dh) -> (dw, dh).
    let mut out = vec![0.0f32; dw * dh];
    for y in 0..dh {
        for x in 0..dw {
            let j = (x / 2) as i64;
            let (taps, base): (&[f32], i64) = if x % 2 == 0 {
                (&even_taps[..], j - 2)
            } else {
                (&odd_taps[..], j - 1)
            };
            let mut acc = 0.0f64;
            for (k, &wt) in taps.iter().enumerate() {
                let s = base + k as i64;
                if s >= 0 && (s as usize) < sw {
                    acc += f64::from(tmp[y * sw + s as usize]) * f64::from(wt);
                }
            }
            out[y * dw + x] = acc as f32;
        }
    }
    out
}

/// RGB variant of [`expand_scalar`].
#[allow(clippy::too_many_arguments)]
fn expand_rgb(
    src: &[f32],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    even_taps: &[f32; 5],
    odd_taps: &[f32; 4],
) -> Vec<f32> {
    let mut tmp = vec![0.0f32; sw * dh * 3];
    for y in 0..dh {
        let i = (y / 2) as i64;
        let (taps, base): (&[f32], i64) = if y % 2 == 0 {
            (&even_taps[..], i - 2)
        } else {
            (&odd_taps[..], i - 1)
        };
        for (k, &wt) in taps.iter().enumerate() {
            let s = base + k as i64;
            if s >= 0 && (s as usize) < sh {
                let row = (s as usize) * sw;
                for x in 0..sw {
                    let si = (row + x) * 3;
                    let di = (y * sw + x) * 3;
                    tmp[di] += wt * src[si];
                    tmp[di + 1] += wt * src[si + 1];
                    tmp[di + 2] += wt * src[si + 2];
                }
            }
        }
    }
    let mut out = vec![0.0f32; dw * dh * 3];
    for y in 0..dh {
        for x in 0..dw {
            let j = (x / 2) as i64;
            let (taps, base): (&[f32], i64) = if x % 2 == 0 {
                (&even_taps[..], j - 2)
            } else {
                (&odd_taps[..], j - 1)
            };
            let mut acc = [0.0f64; 3];
            for (k, &wt) in taps.iter().enumerate() {
                let s = base + k as i64;
                if s >= 0 && (s as usize) < sw {
                    let si = (y * sw + s as usize) * 3;
                    for c in 0..3 {
                        acc[c] += f64::from(tmp[si + c]) * f64::from(wt);
                    }
                }
            }
            let di = (y * dw + x) * 3;
            out[di] = acc[0] as f32;
            out[di + 1] = acc[1] as f32;
            out[di + 2] = acc[2] as f32;
        }
    }
    out
}

/// Per-level scalar pyramid of one field: level 0 is the field itself,
/// levels 1..=PYR_LEVELS are chained pinned reduces.
fn reduce_pyramid(
    field: &[f32],
    w: usize,
    h: usize,
    taps: &[f32; 9],
) -> Vec<(usize, usize, Vec<f32>)> {
    let mut pyr = Vec::with_capacity(PYR_LEVELS + 1);
    pyr.push((w, h, field.to_vec()));
    for _ in 0..PYR_LEVELS {
        let (lw, lh, data) = pyr.last().unwrap();
        pyr.push(reduce_scalar(data, *lw, *lh, taps));
    }
    pyr
}

/// The default-recipe multi-resolution fusion blender: replaces the
/// per-pixel blend site for [`crate::blend::score::FusionAlgorithm::Default`]
/// renders (every blend mode). Consumes the same [`BlendTileContext`] the
/// other blenders do — tiles already sRGB-encoded by the recipe's pre-blend
/// plumbing, weights the (feather-softenable) seam weights, scores the
/// recipe's normalized fusion scores — and produces the fused tile **in
/// code space** (the render's post-blend gain + decode step is unchanged).
#[derive(Debug, Clone)]
pub struct FusionMultiResBlender {
    /// Seam-weight feather radius (same semantics as the other blenders'
    /// `feather`/`radius` fields; applied to the seam weights before the
    /// score multiply — never to the pyramid itself).
    pub feather: u16,
}

impl Blender for FusionMultiResBlender {
    fn blend_tile(&self, ctx: &BlendTileContext) -> Result<TileRGBA, Error> {
        let w = ctx.tile_w as usize;
        let h = ctx.tile_h as usize;
        let px = w * h;
        let n = ctx.image_tiles_rgb.len().min(ctx.weight_tiles.len());
        let mut out = vec![0.0f32; px * 4];
        let mut image_index = ctx.score_tiles.map(|_| vec![u16::MAX; px]);
        if w == 0 || h == 0 || n == 0 {
            return Ok(TileRGBA {
                w: ctx.tile_w,
                h: ctx.tile_h,
                rgba: out,
                image_index,
            });
        }
        let score_tiles = ctx.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);
        let softened = softened_weights(
            &ctx.weight_tiles[..n],
            ctx.validity_tiles,
            ctx.tile_w,
            ctx.tile_h,
            self.feather,
        );
        let weight_at = |i: usize, p: usize| -> f32 {
            if softened.is_empty() {
                ctx.weight_tiles[i][p]
            } else {
                softened[i][p]
            }
        };

        // Per-pixel effective weights and normalization: alpha is the convex
        // contract-weight map (Σα = 1 wherever coverage exists), k the
        // per-pixel candidate count.
        let mut alpha = vec![vec![0.0f32; px]; n];
        let mut kfield = vec![0.0f32; px];
        for p in 0..px {
            let mut total = 0.0f64;
            for (i, alpha_i) in alpha.iter_mut().enumerate().take(n) {
                let raw = weight_at(i, p);
                let ww = effective_weight(raw, score_tiles, i, p) as f64;
                if ww <= 0.0 {
                    continue;
                }
                alpha_i[p] = ww as f32;
                total += ww;
            }
            if total > 0.0 {
                let inv = 1.0 / total;
                let mut count = 0.0f32;
                let mut best = 0.0f64;
                let mut best_i = u16::MAX;
                for (i, alpha_i) in alpha.iter_mut().enumerate().take(n) {
                    let a = alpha_i[p];
                    if a <= 0.0 {
                        continue;
                    }
                    alpha_i[p] = (f64::from(a) * inv) as f32;
                    count += 1.0;
                    let a = f64::from(alpha_i[p]);
                    if best_i == u16::MAX || a > best {
                        best = a;
                        best_i = i as u16;
                    }
                }
                kfield[p] = count;
                if let Some(idx) = image_index.as_mut() {
                    idx[p] = best_i;
                }
            }
        }

        let taps = gauss_taps();
        // Phase-split expand taps from the same kernel (pyr.py::expand):
        // even phase = offsets {-4,-2,0,2,4} renormalized, odd phase =
        // offsets {-3,-1,1,3} renormalized.
        let mut even = [0.0f32; 5];
        let mut odd = [0.0f32; 4];
        let mut even_sum = 0.0f64;
        let mut odd_sum = 0.0f64;
        for (i, &t) in taps.iter().enumerate() {
            let o = i as i64 - 4;
            if o % 2 == 0 {
                even[(o / 2 + 2) as usize] = t;
                even_sum += f64::from(t);
            } else {
                odd[((o + 3) / 2) as usize] = t;
                odd_sum += f64::from(t);
            }
        }
        for t in even.iter_mut() {
            *t = (f64::from(*t) / even_sum) as f32;
        }
        for t in odd.iter_mut() {
            *t = (f64::from(*t) / odd_sum) as f32;
        }

        // Per-candidate laplacian pyramids (code space) + weight pyramids.
        // L[l] = G[l] - expand(G[l+1]); coarsest band = the coarse Gaussian.
        let mut lap: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
        let mut alpha_pyr: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
        for (image_tiles, alpha_i) in ctx.image_tiles_rgb.iter().zip(alpha.iter()).take(n) {
            let (w1, h1, g1) = reduce_rgb(image_tiles, w, h, &taps);
            let (w2, h2, g2) = reduce_rgb(&g1, w1, h1, &taps);
            let l0 = {
                let up = expand_rgb(&g1, w1, h1, w, h, &even, &odd);
                let mut data = image_tiles.clone();
                for (d, u) in data.iter_mut().zip(&up) {
                    *d -= *u;
                }
                (w, h, data)
            };
            let l1 = {
                let up = expand_rgb(&g2, w2, h2, w1, h1, &even, &odd);
                let mut data = g1;
                for (d, u) in data.iter_mut().zip(&up) {
                    *d -= *u;
                }
                (w1, h1, data)
            };
            lap.push(vec![l0, l1, (w2, h2, g2)]);
            alpha_pyr.push(reduce_pyramid(alpha_i, w, h, &taps));
        }
        // Membership mass at level 2: reduce² of each image's own coverage
        // mask (α_i > 0). The coarse uniform mean/excursion are taken over
        // the per-pixel CANDIDATE set (plates with zero effective weight
        // must not enter), and the mass form keeps the mean finite through
        // coverage fades (no 1/k blow-up; interior full coverage gives
        // μ = 1 exactly, so the probe fixture math is unchanged).
        let mut mu_pyr: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
        for alpha_i in alpha.iter().take(n) {
            let mask: Vec<f32> = alpha_i
                .iter()
                .map(|&a| if a > 0.0 { 1.0 } else { 0.0 })
                .collect();
            mu_pyr.push(reduce_pyramid(&mask, w, h, &taps));
        }

        // Level 2 (coarse Gaussian): gamma-amplified candidate uniform mean
        // + s-compressed weight excursion. Per coarse pixel:
        //   S2  = Σ_i α_i²                (α mass; = 1 at interior coverage)
        //   K   = Σ_i μ_i²                (candidate membership mass)
        //   M   = (Σ_i μ_i²·G_i / K)·S2   (uniform mean over members, mass-scaled)
        //   c_i = S2·μ_i²/K               (uniform per-member weight × mass)
        //   X   = Σ_i (α_i² − c_i)·G_i    (Σ_i(α_i² − c_i) = 0 by construction)
        //   m2  = γ·M + s·X
        // Interior full coverage (μ = α mass = 1, two members): exactly the
        // fitted `γ·0.5(b+d) + s·(w2−0.5)(b−d)`.
        let (mw, mh, _) = lap[0][2];
        let mut m2 = vec![0.0f32; mw * mh * 3];
        for p2 in 0..mw * mh {
            let mut s_mass = 0.0f64;
            let mut k_mass = 0.0f64;
            for i in 0..n {
                s_mass += f64::from(alpha_pyr[i][2].2[p2]);
                k_mass += f64::from(mu_pyr[i][2].2[p2]);
            }
            if k_mass <= 0.0 {
                continue;
            }
            let inv_k = 1.0 / k_mass;
            let mut mean = [0.0f64; 3];
            let mut exc = [0.0f64; 3];
            for i in 0..n {
                let a2 = alpha_pyr[i][2].2[p2] as f64;
                let mu2 = f64::from(mu_pyr[i][2].2[p2]);
                let center = s_mass * mu2 * inv_k;
                let plate = &lap[i][2].2[p2 * 3..p2 * 3 + 3];
                for c in 0..3 {
                    let v = f64::from(plate[c]);
                    mean[c] += mu2 * v;
                    exc[c] += (a2 - center) * v;
                }
            }
            for c in 0..3 {
                let fused = FUSION_MULTIGRES_GAMMA2 * s_mass * inv_k * mean[c]
                    + FUSION_MULTIGRES_S2 * exc[c];
                m2[p2 * 3 + c] = fused as f32;
            }
        }

        // Collapse: fused = c0 + expand(c1 + expand(m2)).
        let (w1, h1, _) = lap[0][1];
        let up_m2 = expand_rgb(&m2, mw, mh, w1, h1, &even, &odd);
        let mut b1 = vec![0.0f32; w1 * h1 * 3];
        for p1 in 0..w1 * h1 {
            let mut acc = [0.0f64; 3];
            for i in 0..n {
                let a1 = f64::from(alpha_pyr[i][1].2[p1]);
                if a1 <= 0.0 {
                    continue;
                }
                let band = &lap[i][1].2[p1 * 3..p1 * 3 + 3];
                for c in 0..3 {
                    acc[c] += a1 * f64::from(band[c]);
                }
            }
            for c in 0..3 {
                b1[p1 * 3 + c] = (acc[c] + f64::from(up_m2[p1 * 3 + c])) as f32;
            }
        }
        let up_b1 = expand_rgb(&b1, w1, h1, w, h, &even, &odd);
        for p in 0..px {
            let o = p * 4;
            // Zero-coverage pixels stay exactly 0 (hole semantics; the
            // pyramid's coarse bleed is masked off).
            if kfield[p] <= 0.0 {
                out[o + 3] = 1.0;
                continue;
            }
            let mut acc = [0.0f64; 3];
            for i in 0..n {
                let a0 = f64::from(alpha[i][p]);
                if a0 <= 0.0 {
                    continue;
                }
                let band = &lap[i][0].2[p * 3..p * 3 + 3];
                for c in 0..3 {
                    acc[c] += a0 * f64::from(band[c]);
                }
            }
            for c in 0..3 {
                let fused =
                    (acc[c] + f64::from(up_b1[p * 3 + c])).clamp(0.0, DEFAULT_FUSION_MAX_CODE);
                out[o + c] = fused as f32;
            }
            out[o + 3] = 1.0;
        }

        Ok(TileRGBA {
            w: ctx.tile_w,
            h: ctx.tile_h,
            rgba: out,
            image_index,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_from<'a>(
        tiles: &'a [Vec<f32>],
        weights: &'a [Vec<f32>],
        scores: Option<&'a [Vec<f32>]>,
        w: u32,
        h: u32,
    ) -> BlendTileContext<'a> {
        BlendTileContext {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: tiles,
            weight_tiles: weights,
            score_tiles: scores,
            validity_tiles: None,
        }
    }

    #[test]
    fn taps_are_normalized_and_symmetric() {
        let taps = gauss_taps();
        let sum: f64 = taps.iter().map(|&t| f64::from(t)).sum();
        assert!((sum - 1.0).abs() < 1e-6);
        for i in 0..4 {
            assert!((taps[i] - taps[8 - i]).abs() < 1e-6);
        }
        assert!(taps[4] > taps[3] && taps[3] > taps[2]);
    }

    #[test]
    fn reduce_preserves_constants_interior_and_shape_is_ceil_half() {
        let taps = gauss_taps();
        let (w, h) = (13usize, 7usize);
        let field = vec![0.5f32; w * h];
        let (ow, oh, out) = reduce_scalar(&field, w, h, &taps);
        assert_eq!((ow, oh), (7, 4));
        for &v in &out {
            assert!((v - 0.5).abs() < 1e-5, "v={v}");
        }
    }

    #[test]
    fn expand_preserves_constants_interior() {
        let taps = gauss_taps();
        let mut even = [0.0f32; 5];
        let mut odd = [0.0f32; 4];
        let mut es = 0.0f64;
        let mut os = 0.0f64;
        for (i, &t) in taps.iter().enumerate() {
            let o = i as i64 - 4;
            if o % 2 == 0 {
                even[(o / 2 + 2) as usize] = t;
                es += f64::from(t);
            } else {
                odd[((o + 3) / 2) as usize] = t;
                os += f64::from(t);
            }
        }
        for t in even.iter_mut() {
            *t = (f64::from(*t) / es) as f32;
        }
        for t in odd.iter_mut() {
            *t = (f64::from(*t) / os) as f32;
        }
        // Interior rows/cols only: the dropped-tap edge zone stays out.
        let (sw, sh) = (8usize, 6usize);
        let src = vec![0.5f32; sw * sh];
        let out = expand_scalar(&src, sw, sh, 16, 12, &even, &odd);
        for y in 4..8 {
            for x in 4..12 {
                let v = out[y * 16 + x];
                assert!((v - 0.5).abs() < 1e-5, "y={y} x={x} v={v}");
            }
        }
    }

    /// The laplacian pyramid + collapse reconstructs its input exactly
    /// (probe harness 1e-14 class): the band telescoping holds for any
    /// linear expand, any boundary handling.
    #[test]
    fn laplacian_pyramid_reconstructs_exactly() {
        let taps = gauss_taps();
        let mut even = [0.0f32; 5];
        let mut odd = [0.0f32; 4];
        let mut es = 0.0f64;
        let mut os = 0.0f64;
        for (i, &t) in taps.iter().enumerate() {
            let o = i as i64 - 4;
            if o % 2 == 0 {
                even[(o / 2 + 2) as usize] = t;
                es += f64::from(t);
            } else {
                odd[((o + 3) / 2) as usize] = t;
                os += f64::from(t);
            }
        }
        for t in even.iter_mut() {
            *t = (f64::from(*t) / es) as f32;
        }
        for t in odd.iter_mut() {
            *t = (f64::from(*t) / os) as f32;
        }
        let (w, h) = (23usize, 11usize);
        let src: Vec<f32> = (0..w * h).map(|p| ((p * 37) % 91) as f32 / 91.0).collect();
        let (w1, h1, g1) = reduce_scalar(&src, w, h, &taps);
        let (w2, h2, g2) = reduce_scalar(&g1, w1, h1, &taps);
        let l0 = {
            let up = expand_scalar(&g1, w1, h1, w, h, &even, &odd);
            src.iter()
                .zip(&up)
                .map(|(a, b)| a - b)
                .collect::<Vec<f32>>()
        };
        let l1 = {
            let up = expand_scalar(&g2, w2, h2, w1, h1, &even, &odd);
            g1.iter().zip(&up).map(|(a, b)| a - b).collect::<Vec<f32>>()
        };
        let recon = g2.clone();
        let up1 = expand_scalar(&recon, w2, h2, w1, h1, &even, &odd);
        let b1: Vec<f32> = l1.iter().zip(&up1).map(|(a, b)| a + b).collect();
        let up0 = expand_scalar(&b1, w1, h1, w, h, &even, &odd);
        let recon: Vec<f32> = l0.iter().zip(&up0).map(|(a, b)| a + b).collect();
        for (got, want) in recon.iter().zip(&src) {
            assert!((got - want).abs() < 1e-4, "got={got} want={want}");
        }
    }

    /// Flat two-plate pair with constant weights: the operator is the
    /// analytic coarse amplification `γ·(0.5(b+d)) + s·(α−0.5)·(b−d)` in
    /// code space (k=2 candidates, flat bands vanish).
    #[test]
    fn flat_pair_matches_the_analytic_coarse_amplification() {
        let vb = 0.8f32;
        let vd = 0.2f32;
        let alpha_b = 0.7f32;
        let px = 64usize * 48usize;
        let tiles = vec![vec![vb; px * 3], vec![vd; px * 3]];
        // weights 1/1, scores shaped so alpha_b = 0.7: s_b = 0.7, s_d = 0.3.
        let scores = vec![vec![0.7f32; px], vec![0.3f32; px]];
        let weights = vec![vec![1.0f32; px], vec![1.0f32; px]];
        let blender = FusionMultiResBlender { feather: 0 };
        let ctx = ctx_from(&tiles, &weights, Some(&scores), 64, 48);
        let out = blender.blend_tile(&ctx).unwrap();
        // Interior sample (far from the tile edges).
        let p = (24 * 64 + 32) * 4;
        let got = f64::from(out.rgba[p]);
        let want = FUSION_MULTIGRES_GAMMA2 * 0.5 * (vb as f64 + vd as f64)
            + FUSION_MULTIGRES_S2 * (alpha_b as f64 - 0.5) * (vb as f64 - vd as f64);
        assert!(
            (got - want).abs() < 2e-3,
            "got={got} want={want} (clamped code-space flat-pair fusion)"
        );
        // The amplified result sits strictly above the per-pixel contract
        // value (0.925·(α·vb+(1−α)·vd) after the render's gain; here pre
        // gain): the coarse amplification is the operator's signature.
        let contract = alpha_b as f64 * vb as f64 + (1.0 - alpha_b as f64) * vd as f64;
        assert!(got > contract, "got={got} contract={contract}");
    }

    /// Equal plates fuse to the γ-amplified code (the coarse mean term with
    /// vanishing excursion), NOT the plain per-pixel value.
    #[test]
    fn equal_plates_amplify_by_gamma() {
        let v = 0.5f32;
        let px = 64usize * 48usize;
        let tiles = vec![vec![v; px * 3], vec![v; px * 3]];
        let scores = vec![vec![1.0f32; px], vec![1.0f32; px]];
        let weights = vec![vec![1.0f32; px], vec![1.0f32; px]];
        let blender = FusionMultiResBlender { feather: 0 };
        let ctx = ctx_from(&tiles, &weights, Some(&scores), 64, 48);
        let out = blender.blend_tile(&ctx).unwrap();
        let p = (24 * 64 + 32) * 4;
        let got = f64::from(out.rgba[p]);
        let want = FUSION_MULTIGRES_GAMMA2 * v as f64;
        assert!((got - want).abs() < 2e-3, "got={got} want={want}");
    }

    /// Zero-coverage pixels stay exactly 0 (the coarse bleed is masked),
    /// covered pixels near the boundary carry the pyramid's value.
    #[test]
    fn holes_stay_zero_and_coverage_fades() {
        let px = 64usize * 48usize;
        let tiles = vec![vec![0.5f32; px * 3]];
        let mut weights = vec![vec![1.0f32; px]];
        // Left half covered, right half hole.
        for y in 0..48 {
            for x in 32..64 {
                weights[0][y * 64 + x] = 0.0;
            }
        }
        let blender = FusionMultiResBlender { feather: 0 };
        let ctx = ctx_from(&tiles, &weights, None, 64, 48);
        let out = blender.blend_tile(&ctx).unwrap();
        let hole = (24 * 64 + 60) * 4;
        assert_eq!(out.rgba[hole], 0.0);
        let covered = (24 * 64 + 10) * 4;
        // Deep interior: single candidate → γ-amplified code.
        let got = f64::from(out.rgba[covered]);
        assert!(
            (got - FUSION_MULTIGRES_GAMMA2 * 0.5).abs() < 5e-3,
            "covered interior got={got}"
        );
        // Boundary pixel (x=31, last covered): faded below the interior
        // value but nonzero (reduced α < 1, no renormalization).
        let boundary = (24 * 64 + 31) * 4;
        let bv = f64::from(out.rgba[boundary]);
        assert!(bv > 0.0 && bv < got, "boundary={bv} interior={got}");
    }

    /// Determinism: identical inputs produce identical bytes.
    #[test]
    fn blender_is_deterministic() {
        let px = 32usize * 16usize;
        let mut tiles = Vec::new();
        for k in 0..2 {
            let mut t = Vec::with_capacity(px * 3);
            for p in 0..px {
                let v = ((p * 13 + k * 7) % 29) as f32 / 29.0;
                t.extend_from_slice(&[v, v * 0.8, 1.0 - v]);
            }
            tiles.push(t);
        }
        let weights = vec![vec![1.0f32; px], vec![0.5f32; px]];
        let scores = vec![vec![0.5f32; px], vec![0.9f32; px]];
        let blender = FusionMultiResBlender { feather: 2 };
        let ctx = ctx_from(&tiles, &weights, Some(&scores), 32, 16);
        let a = blender.blend_tile(&ctx).unwrap();
        let b = blender.blend_tile(&ctx).unwrap();
        assert_eq!(a.rgba, b.rgba);
    }

    /// The per-pixel contract weights enter unchanged: on a constant-plate
    /// pair the blended value follows the normalized score ratio exactly
    /// (the k=2 excursion term included), same as the old per-pixel site.
    #[test]
    fn level0_weights_are_the_normalized_effective_weights() {
        // Unequal weights with zero scores on one side: full alpha to the
        // other candidate (k=1), interior = γ·plate (excursion 0).
        let px = 32usize * 16usize;
        let tiles = vec![vec![0.6f32; px * 3], vec![0.1f32; px * 3]];
        let weights = vec![vec![1.0f32; px], vec![1.0f32; px]];
        let scores = vec![vec![1.0f32; px], vec![0.0f32; px]];
        let blender = FusionMultiResBlender { feather: 0 };
        let ctx = ctx_from(&tiles, &weights, Some(&scores), 32, 16);
        let out = blender.blend_tile(&ctx).unwrap();
        let p = (8 * 32 + 16) * 4;
        let got = f64::from(out.rgba[p]);
        assert!(
            (got - FUSION_MULTIGRES_GAMMA2 * 0.6).abs() < 5e-3,
            "single-effective-candidate pixel must fuse as γ·plate: got={got}"
        );
    }
}
