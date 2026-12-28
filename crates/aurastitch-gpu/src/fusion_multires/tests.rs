//! Kernel goldens vs an f64 CPU mirror of the exact
//! `fusion_multires.rs` semantics, a full-tile golden + determinism,
//! anti-vacuous sensitivity, and a perf smoke. Every test errors with
//! "no wgpu adapter available" / "request_device failed" when the host
//! has no adapter; lib.rs's test harness turns those into skips
//! (ADR-0027 contract: execution gates where an adapter exists).

use super::*;
use crate::blend::BlendTileInputs;
use crate::wgpu_device;

// ------------------------------------------------------------------
// Pinned tap literals — the exact f32 values of
// `fusion_multires.rs::gauss_taps()` + the phase-split renormalization
// (identical to the WGSL literals; see the shader header). Pinned
// against the core arithmetic by `tap_literals_match_the_core_f32_arithmetic`.
// ------------------------------------------------------------------
const REDUCE_TAPS: [f32; 9] = [
    0.0012853811,
    0.014608608,
    0.082907185,
    0.23495369,
    0.33249027,
    0.23495369,
    0.082907185,
    0.014608608,
    0.0012853811,
];
const EVEN_TAPS: [f32; 5] = [
    0.0025662694,
    0.16552457,
    0.6638183,
    0.16552457,
    0.0025662694,
];
const ODD_TAPS: [f32; 4] = [0.029268458, 0.47073153, 0.47073153, 0.029268458];

/// Re-derives the tap literals with the EXACT f32 arithmetic of
/// `fusion_multires.rs::gauss_taps()` + the phase-split block in
/// `FusionMultiResBlender::blend_tile`, so the hardcoded literals (here
/// and in the shader) cannot silently drift from the core's taps.
fn derive_taps() -> ([f32; 9], [f32; 5], [f32; 4]) {
    let sigma = 1.2f32;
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
    (taps, even, odd)
}

#[test]
fn tap_literals_match_the_core_f32_arithmetic() {
    let (taps, even, odd) = derive_taps();
    assert_eq!(taps, REDUCE_TAPS, "reduce tap literals drifted");
    assert_eq!(even, EVEN_TAPS, "even expand tap literals drifted");
    assert_eq!(odd, ODD_TAPS, "odd expand tap literals drifted");
}

/// Adapter-independent sync gate for the coarse-band f32 mirrors: GAMMA2
/// and S2 duplicate core's pinned `FUSION_MULTIGRES_GAMMA2` /
/// `FUSION_MULTIGRES_S2` (see the module doc),
/// and unlike the end-to-end parity gate this plain `#[test]` runs on
/// EVERY machine — no wgpu adapter required — so core-side constant
/// drift cannot survive unnoticed on adapter-less hosts.
#[test]
fn fusion_constants_match_the_core_pins() {
    use aurastitch_core::blend::fusion_multires::{FUSION_MULTIGRES_GAMMA2, FUSION_MULTIGRES_S2};
    assert!(
        (f64::from(GAMMA2) - FUSION_MULTIGRES_GAMMA2).abs() < 1e-6,
        "GAMMA2 f32 mirror {GAMMA2} drifted from core \
         FUSION_MULTIGRES_GAMMA2 = {FUSION_MULTIGRES_GAMMA2}"
    );
    assert!(
        (f64::from(S2) - FUSION_MULTIGRES_S2).abs() < 1e-6,
        "S2 f32 mirror {S2} drifted from core FUSION_MULTIGRES_S2 = {FUSION_MULTIGRES_S2}"
    );
}

const KERNEL_BAR: f32 = 1e-3;

fn test_device() -> anyhow::Result<(wgpu::Device, wgpu::Queue)> {
    let (device, queue, _info) = pollster::block_on(wgpu_device::request_device(None))?;
    Ok((device, queue))
}

/// Deterministic pseudo-random f32 in [-1.5, 1.5] (LCG; no external deps).
struct Lcg(u64);
impl Lcg {
    fn next_f32(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let v = ((self.0 >> 33) & 0xffff) as f32 / u16::MAX as f32;
        v * 3.0 - 1.5
    }
    fn fill(&mut self, n: usize) -> Vec<f32> {
        (0..n).map(|_| self.next_f32()).collect()
    }
}

// ------------------------------------------------------------------
// f64 CPU mirrors (exact `fusion_multires.rs` semantics: f64
// accumulate with f32 store at every boundary; the vertical expand
// accumulates in f32 like the CPU's `+=` loop).
// ------------------------------------------------------------------

fn mirror_reflect(i: i64, n: usize) -> usize {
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

fn mirror_reduce_rgb(field: &[f32], w: usize, h: usize) -> (usize, usize, Vec<f32>) {
    let ow = w.div_ceil(2);
    let oh = h.div_ceil(2);
    let mut tmp = vec![0.0f32; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f64; 3];
            for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                let si = (sy * w + x) * 3;
                for c in 0..3 {
                    acc[c] += f64::from(field[si + c]) * f64::from(tap);
                }
            }
            let di = (y * w + x) * 3;
            for c in 0..3 {
                tmp[di + c] = acc[c] as f32;
            }
        }
    }
    let mut out = vec![0.0f32; ow * oh * 3];
    for y in 0..oh {
        let sy = y * 2;
        for x in 0..ow {
            let mut acc = [0.0f64; 3];
            for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                let sx = mirror_reflect(x as i64 * 2 + t as i64 - 4, w);
                let si = (sy * w + sx) * 3;
                for c in 0..3 {
                    acc[c] += f64::from(tmp[si + c]) * f64::from(tap);
                }
            }
            let di = (y * ow + x) * 3;
            for c in 0..3 {
                out[di + c] = acc[c] as f32;
            }
        }
    }
    (ow, oh, out)
}

fn mirror_reduce_scalar(field: &[f32], w: usize, h: usize) -> (usize, usize, Vec<f32>) {
    let ow = w.div_ceil(2);
    let oh = h.div_ceil(2);
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f64;
            for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                acc += f64::from(field[sy * w + x]) * f64::from(tap);
            }
            tmp[y * w + x] = acc as f32;
        }
    }
    let mut out = vec![0.0f32; ow * oh];
    for y in 0..oh {
        let sy = y * 2;
        for x in 0..ow {
            let mut acc = 0.0f64;
            for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                let sx = mirror_reflect(x as i64 * 2 + t as i64 - 4, w);
                acc += f64::from(tmp[sy * w + sx]) * f64::from(tap);
            }
            out[y * ow + x] = acc as f32;
        }
    }
    (ow, oh, out)
}

/// Vertical expand (sw, sh) -> tmp (sw x dh): f32 accumulation into the
/// tmp cells (exactly the CPU's `+=` loop), out-of-range taps DROPPED.
fn mirror_expand_v_rgb(src: &[f32], sw: usize, sh: usize, dh: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; sw * dh * 3];
    for y in 0..dh {
        let i = (y / 2) as i64;
        let (taps, base): (&[f32], i64) = if y % 2 == 0 {
            (&EVEN_TAPS[..], i - 2)
        } else {
            (&ODD_TAPS[..], i - 1)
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
    tmp
}

/// Horizontal expand tmp (sw x dh) -> (dw x dh): f64 accumulate, f32
/// store (exact CPU semantics).
fn mirror_expand_h_rgb(tmp: &[f32], sw: usize, dw: usize, dh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dw * dh * 3];
    for y in 0..dh {
        for x in 0..dw {
            let j = (x / 2) as i64;
            let (taps, base): (&[f32], i64) = if x % 2 == 0 {
                (&EVEN_TAPS[..], j - 2)
            } else {
                (&ODD_TAPS[..], j - 1)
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
            for c in 0..3 {
                out[di + c] = acc[c] as f32;
            }
        }
    }
    out
}

/// Fused horizontal expand + laplacian subtract: a - expand_h(tmp).
/// The subtract is one f32 op on stored f32 values (exact reorder).
fn mirror_expand_h_sub_rgb(a: &[f32], tmp: &[f32], sw: usize, dw: usize, dh: usize) -> Vec<f32> {
    let up = mirror_expand_h_rgb(tmp, sw, dw, dh);
    a.iter().zip(&up).map(|(x, y)| x - y).collect()
}

/// fusion_alpha mirror: CPU effective-weight + normalization semantics
/// (`effective_weight` = f32 product widened to f64; total in f64;
/// normalized alpha stored f32; mask = alpha > 0; coverage = total > 0).
fn mirror_alpha(
    weights: &[f32],
    scores: Option<&[f32]>,
    n: usize,
    px: usize,
    stride_scalar_elems: usize,
) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let mut alpha = vec![0f32; n * stride_scalar_elems];
    let mut mask = vec![0f32; n * stride_scalar_elems];
    let mut coverage = vec![0f32; px];
    for p in 0..px {
        let mut total = 0.0f64;
        for i in 0..n {
            let w = weights[i * stride_scalar_elems + p].max(0.0);
            let wv = match scores {
                Some(s) => w * s[i * stride_scalar_elems + p].max(0.0),
                None => w,
            };
            let wv = f64::from(wv);
            if wv <= 0.0 {
                continue;
            }
            alpha[i * stride_scalar_elems + p] = wv as f32;
            total += wv;
        }
        if total > 0.0 {
            let inv = 1.0 / total;
            for i in 0..n {
                let a = f64::from(alpha[i * stride_scalar_elems + p]);
                if a <= 0.0 {
                    continue;
                }
                alpha[i * stride_scalar_elems + p] = (a * inv) as f32;
                mask[i * stride_scalar_elems + p] = 1.0;
            }
            coverage[p] = 1.0;
        }
    }
    (alpha, mask, coverage)
}

/// fusion_coarse mirror (membership-mass m2, f64 throughout, f32 store).
#[allow(clippy::too_many_arguments)] // mirrors the CPU operand plumbing
fn mirror_coarse(
    a2: &[f32],
    mu2: &[f32],
    g2: &[f32],
    n: usize,
    px2: usize,
    stride_s_elems: usize,
    stride_r_elems: usize,
    gamma: f64,
    s: f64,
) -> Vec<f32> {
    let mut m2 = vec![0f32; px2 * 3];
    for p2 in 0..px2 {
        let mut s_mass = 0.0f64;
        let mut k_mass = 0.0f64;
        for i in 0..n {
            s_mass += f64::from(a2[i * stride_s_elems + p2]);
            k_mass += f64::from(mu2[i * stride_s_elems + p2]);
        }
        if k_mass <= 0.0 {
            continue;
        }
        let inv_k = 1.0 / k_mass;
        let mut mean = [0.0f64; 3];
        let mut exc = [0.0f64; 3];
        for i in 0..n {
            let a2v = f64::from(a2[i * stride_s_elems + p2]);
            let mu2v = f64::from(mu2[i * stride_s_elems + p2]);
            let center = s_mass * mu2v * inv_k;
            for c in 0..3 {
                let v = f64::from(g2[i * stride_r_elems + p2 * 3 + c]);
                mean[c] += mu2v * v;
                exc[c] += (a2v - center) * v;
            }
        }
        for c in 0..3 {
            m2[p2 * 3 + c] = (gamma * s_mass * inv_k * mean[c] + s * exc[c]) as f32;
        }
    }
    m2
}

/// fusion_band1 mirror: b1 = sum alpha^1 * L^1 (skip alpha <= 0) + up(m2).
fn mirror_band1(
    a1: &[f32],
    l1: &[f32],
    up_m2: &[f32],
    n: usize,
    px1: usize,
    stride_s_elems: usize,
    stride_r_elems: usize,
) -> Vec<f32> {
    let mut b1 = vec![0f32; px1 * 3];
    for p1 in 0..px1 {
        let mut acc = [0.0f64; 3];
        for i in 0..n {
            let a = f64::from(a1[i * stride_s_elems + p1]);
            if a <= 0.0 {
                continue;
            }
            for c in 0..3 {
                acc[c] += a * f64::from(l1[i * stride_r_elems + p1 * 3 + c]);
            }
        }
        for c in 0..3 {
            b1[p1 * 3 + c] = (acc[c] + f64::from(up_m2[p1 * 3 + c])) as f32;
        }
    }
    b1
}

/// fusion_finish mirror: out = sum alpha^0 * L^0 + up(b1), clamped
/// [0,1] where covered; exact 0 where coverage <= 0.
#[allow(clippy::too_many_arguments)] // mirrors the CPU operand plumbing
fn mirror_finish(
    a0: &[f32],
    l0: &[f32],
    up_b1: &[f32],
    coverage: &[f32],
    n: usize,
    px0: usize,
    stride_s_elems: usize,
    stride_r_elems: usize,
) -> Vec<f32> {
    let mut out = vec![0f32; px0 * 3];
    for p in 0..px0 {
        if coverage[p] <= 0.0 {
            continue; // stays exactly 0
        }
        let mut acc = [0.0f64; 3];
        for i in 0..n {
            let a = f64::from(a0[i * stride_s_elems + p]);
            if a <= 0.0 {
                continue;
            }
            for c in 0..3 {
                acc[c] += a * f64::from(l0[i * stride_r_elems + p * 3 + c]);
            }
        }
        for c in 0..3 {
            out[p * 3 + c] = (acc[c] + f64::from(up_b1[p * 3 + c])).clamp(0.0, 1.0 / 0.925) as f32;
        }
    }
    out
}

/// Feather-weight softening, f64 box blur exactly like
/// `aurastitch_core::blend::soften_weights` (clamped edges, horizontal
/// pass then vertical pass, f32 output).
fn mirror_soften(weights: &[f32], w: usize, h: usize, radius: u32) -> Vec<f32> {
    if radius == 0 {
        return weights.to_vec();
    }
    let r = radius as usize;
    let window = 2 * r + 1;
    let window_f = window as f64;
    let mut tmp = vec![0.0f64; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0f64;
            for dx in -(r as i32)..=(r as i32) {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                acc += weights[row + sx] as f64;
            }
            tmp[row + x] = acc / window_f;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f64;
            for dy in -(r as i32)..=(r as i32) {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                acc += tmp[sy * w + x];
            }
            out[y * w + x] = (acc / window_f) as f32;
        }
    }
    out
}

/// Full-tile inputs for the mirrors (raw weights, like
/// [`PreparedTileInputs`]).
struct MirrorInputs<'a> {
    tile_w: u32,
    tile_h: u32,
    image_tiles_rgb: &'a [Vec<f32>],
    weight_tiles: &'a [Vec<f32>],
    score_tiles: Option<&'a [Vec<f32>]>,
    /// Per-image validity masks (mirror of [`PreparedTileInputs`]).
    validity_tiles: Option<&'a [Vec<u8>]>,
    feather_radius: u16,
    /// Coarse-band constants (defaults = the shipped pins; the
    /// anti-vacuous test perturbs gamma).
    gamma: f64,
    s: f64,
}

impl<'a> MirrorInputs<'a> {
    fn from_prepared(inputs: &'a PreparedTileInputs<'a>) -> Self {
        Self {
            tile_w: inputs.tile_w,
            tile_h: inputs.tile_h,
            image_tiles_rgb: inputs.image_tiles_rgb,
            weight_tiles: inputs.weight_tiles,
            score_tiles: inputs.score_tiles,
            validity_tiles: inputs.validity_tiles,
            feather_radius: inputs.feather_radius,
            gamma: f64::from(GAMMA2),
            s: f64::from(S2),
        }
    }

    fn with_gamma(&self, gamma: f64) -> MirrorInputs<'a> {
        MirrorInputs {
            gamma,
            ..MirrorInputs::from_fields(self)
        }
    }

    fn from_fields(m: &MirrorInputs<'a>) -> MirrorInputs<'a> {
        MirrorInputs {
            tile_w: m.tile_w,
            tile_h: m.tile_h,
            image_tiles_rgb: m.image_tiles_rgb,
            weight_tiles: m.weight_tiles,
            score_tiles: m.score_tiles,
            validity_tiles: m.validity_tiles,
            feather_radius: m.feather_radius,
            gamma: m.gamma,
            s: m.s,
        }
    }
}

/// The complete CPU-operator mirror: line-for-line against
/// `FusionMultiResBlender::blend_tile` (taps, reflect, phase-split
/// expand, alpha normalization, membership-mass m2, collapse, clamp,
/// holes) with the pinned f64-accumulate/f32-store boundaries.
fn mirror_fusion_tile(inputs: &MirrorInputs) -> Vec<f32> {
    let w = inputs.tile_w as usize;
    let h = inputs.tile_h as usize;
    let px = w * h;
    let n = inputs.image_tiles_rgb.len().min(inputs.weight_tiles.len());
    let score_tiles = inputs.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);
    // Softened weights (CPU f64 box blur; radius 0 = identity), then the
    // CPU `softened_weights` validity clip, PER IMAGE (`v.get(i)` — an
    // image missing from a shorter set is fully valid): weight 0 exactly
    // where the u8 mask is 0, kept verbatim everywhere else.
    let softened: Vec<Vec<f32>> = if inputs.feather_radius > 0 {
        inputs
            .weight_tiles
            .iter()
            .take(n)
            .enumerate()
            .map(|(i, wt)| {
                let s = mirror_soften(wt, w, h, u32::from(inputs.feather_radius));
                match inputs.validity_tiles.and_then(|v| v.get(i)) {
                    Some(validity) => {
                        let mut clipped = s;
                        for (o, &valid) in clipped.iter_mut().zip(validity.iter().take(px)) {
                            if valid == 0 {
                                *o = 0.0;
                            }
                        }
                        clipped
                    }
                    None => s,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let weight_at = |i: usize, p: usize| -> f32 {
        if softened.is_empty() {
            inputs.weight_tiles[i][p]
        } else {
            softened[i][p]
        }
    };

    // Alpha normalization (f64 total, f32 stores).
    let mut alpha = vec![vec![0.0f32; px]; n];
    let mut coverage = vec![0.0f32; px];
    for p in 0..px {
        let mut total = 0.0f64;
        for (i, alpha_i) in alpha.iter_mut().enumerate().take(n) {
            let raw = weight_at(i, p);
            let wv = match score_tiles {
                Some(s) => raw.max(0.0) * s[i][p].max(0.0),
                None => raw.max(0.0),
            };
            let wv = f64::from(wv);
            if wv <= 0.0 {
                continue;
            }
            alpha_i[p] = wv as f32;
            total += wv;
        }
        if total > 0.0 {
            let inv = 1.0 / total;
            for alpha_i in alpha.iter_mut().take(n) {
                let a = f64::from(alpha_i[p]);
                if a <= 0.0 {
                    continue;
                }
                alpha_i[p] = (a * inv) as f32;
            }
            coverage[p] = 1.0;
        }
    }

    // Per-candidate laplacian pyramids + alpha/mask pyramids.
    let mut lap: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
    let mut alpha_pyr: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
    let mut mu_pyr: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
    for (i, alpha_i) in alpha.iter().enumerate().take(n) {
        let tiles = &inputs.image_tiles_rgb[i];
        let (w1, h1, g1) = mirror_reduce_rgb(tiles, w, h);
        let (w2, h2, g2) = mirror_reduce_rgb(&g1, w1, h1);
        let l0 = {
            let tmp = mirror_expand_v_rgb(&g1, w1, h1, h);
            let up = mirror_expand_h_rgb(&tmp, w1, w, h);
            tiles
                .iter()
                .zip(&up)
                .map(|(d, u)| d - u)
                .collect::<Vec<f32>>()
        };
        let l1 = {
            let tmp = mirror_expand_v_rgb(&g2, w2, h2, h1);
            let up = mirror_expand_h_rgb(&tmp, w2, w1, h1);
            g1.iter().zip(&up).map(|(d, u)| d - u).collect::<Vec<f32>>()
        };
        lap.push(vec![(w, h, l0), (w1, h1, l1), (w2, h2, g2)]);
        // Alpha pyramid: level 0 is the field, then chained reduces.
        {
            let mut pyr = Vec::with_capacity(3);
            pyr.push((w, h, alpha_i.clone()));
            let (aw, ah, a1) = mirror_reduce_scalar(alpha_i, w, h);
            pyr.push((aw, ah, a1));
            let (aw2, ah2, a2) = mirror_reduce_scalar(&pyr[1].2, aw, ah);
            pyr.push((aw2, ah2, a2));
            alpha_pyr.push(pyr);
        }
        // Membership-mass pyramid: reduce^2 of the alpha > 0 mask.
        {
            let mask: Vec<f32> = alpha_i
                .iter()
                .map(|&a| if a > 0.0 { 1.0 } else { 0.0 })
                .collect();
            let mut pyr = Vec::with_capacity(3);
            pyr.push((w, h, mask));
            let (mw, mh, m1) = mirror_reduce_scalar(&pyr[0].2, w, h);
            pyr.push((mw, mh, m1));
            let (mw2, mh2, m2) = mirror_reduce_scalar(&pyr[1].2, mw, mh);
            pyr.push((mw2, mh2, m2));
            mu_pyr.push(pyr);
        }
    }

    // Level 2 (coarse Gaussian), membership-mass form.
    let (mw, mh, _) = lap[0][2];
    let px2 = mw * mh;
    let mut m2 = vec![0.0f32; px2 * 3];
    for p2 in 0..px2 {
        let mut s_mass = 0.0f64;
        let mut k_mass = 0.0f64;
        for (alpha_pyr_i, mu_pyr_i) in alpha_pyr.iter().zip(&mu_pyr).take(n) {
            s_mass += f64::from(alpha_pyr_i[2].2[p2]);
            k_mass += f64::from(mu_pyr_i[2].2[p2]);
        }
        if k_mass <= 0.0 {
            continue;
        }
        let inv_k = 1.0 / k_mass;
        let mut mean = [0.0f64; 3];
        let mut exc = [0.0f64; 3];
        for i in 0..n {
            let a2 = f64::from(alpha_pyr[i][2].2[p2]);
            let mu2 = f64::from(mu_pyr[i][2].2[p2]);
            let center = s_mass * mu2 * inv_k;
            for c in 0..3 {
                let v = f64::from(lap[i][2].2[p2 * 3 + c]);
                mean[c] += mu2 * v;
                exc[c] += (a2 - center) * v;
            }
        }
        for c in 0..3 {
            m2[p2 * 3 + c] = (inputs.gamma * s_mass * inv_k * mean[c] + inputs.s * exc[c]) as f32;
        }
    }

    // Collapse: fused = c0 + expand(c1 + expand(m2)) = c0 + expand(c1)
    // + upchain2(m2) (expand is linear; the add split is exact).
    let (w1, h1, _) = lap[0][1];
    let up_m2 = {
        let tmp = mirror_expand_v_rgb(&m2, mw, mh, h1);
        mirror_expand_h_rgb(&tmp, mw, w1, h1)
    };
    let mut b1 = vec![0.0f32; w1 * h1 * 3];
    for p1 in 0..w1 * h1 {
        let mut acc = [0.0f64; 3];
        for (i, ap) in alpha_pyr.iter().enumerate().take(n) {
            let a1 = f64::from(ap[1].2[p1]);
            if a1 <= 0.0 {
                continue;
            }
            for (c, acc_c) in acc.iter_mut().enumerate() {
                *acc_c += a1 * f64::from(lap[i][1].2[p1 * 3 + c]);
            }
        }
        for (c, acc_c) in acc.iter().enumerate() {
            b1[p1 * 3 + c] = (*acc_c + f64::from(up_m2[p1 * 3 + c])) as f32;
        }
    }
    let up_b1 = {
        let tmp = mirror_expand_v_rgb(&b1, w1, h1, h);
        mirror_expand_h_rgb(&tmp, w1, w, h)
    };
    let mut out = vec![0.0f32; px * 3];
    for p in 0..px {
        if coverage[p] <= 0.0 {
            continue; // hole: exactly 0
        }
        let mut acc = [0.0f64; 3];
        for (i, alpha_i) in alpha.iter().enumerate().take(n) {
            let a0 = f64::from(alpha_i[p]);
            if a0 <= 0.0 {
                continue;
            }
            for (c, acc_c) in acc.iter_mut().enumerate() {
                *acc_c += a0 * f64::from(lap[i][0].2[p * 3 + c]);
            }
        }
        for (c, acc_c) in acc.iter().enumerate() {
            out[p * 3 + c] = (*acc_c + f64::from(up_b1[p * 3 + c])).clamp(0.0, 1.0 / 0.925) as f32;
        }
    }
    out
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f32, f32::max)
}

// Single-kernel dispatch harness: builds fresh buffers, runs one
// dispatch, reads the destination back (mirrors blend.rs's golden_run).
fn golden_run(
    blender: &GpuFusionMultiResBlender,
    kernel: Kernel,
    p: FusionParams,
    reads: &[(u32, Vec<f32>)],
    dst_binding: u32,
    dst_init: &[f32],
    dst_len: usize,
) -> anyhow::Result<Vec<f32>> {
    let device = &blender.device;
    let queue = &blender.queue;

    let mut uniform = [0u8; UNIFORM_SLOT as usize];
    uniform[..std::mem::size_of::<FusionParams>()].copy_from_slice(bytemuck::bytes_of(&p));
    let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fusion_golden_uniform"),
        contents: &uniform,
        usage: wgpu::BufferUsages::UNIFORM,
    });

    let src_bufs: Vec<wgpu::Buffer> = reads
        .iter()
        .map(|(_, r)| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fusion_golden_src"),
                contents: bytemuck::cast_slice(r),
                usage: wgpu::BufferUsages::STORAGE,
            })
        })
        .collect();
    let dst = if dst_init.is_empty() {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fusion_golden_dst"),
            size: ((dst_len * 4) as u64).max(4),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    } else {
        debug_assert_eq!(dst_init.len(), dst_len);
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fusion_golden_dst"),
            contents: bytemuck::cast_slice(dst_init),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        })
    };

    let bgl = &blender.bgls[kernel_bgl(kernel)];
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: ubuf.as_entire_binding(),
    }];
    for (i, b) in src_bufs.iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: reads[i].0,
            resource: b.as_entire_binding(),
        });
    }
    entries.push(wgpu::BindGroupEntry {
        binding: dst_binding,
        resource: dst.as_entire_binding(),
    });
    entries.sort_by_key(|e| e.binding);
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fusion_golden_bg"),
        layout: bgl,
        entries: &entries,
    });
    let pl = &blender
        .pipelines
        .iter()
        .find(|(k, _)| *k == kernel)
        .expect("pipeline registered")
        .1;

    let out_bytes = (dst_len * 4) as u64;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fusion_golden_readback"),
        size: out_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("fusion_golden_enc"),
    });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("fusion_golden_pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pl);
        pass.set_bind_group(0, &bg, &[0]);
        pass.dispatch_workgroups(p.dst_w.div_ceil(WORKGROUP), p.dst_h.div_ceil(WORKGROUP), 1);
    }
    enc.copy_buffer_to_buffer(&dst, 0, &readback, 0, out_bytes);
    queue.submit(Some(enc.finish()));
    read_back(device, &readback, out_bytes)
}

fn params(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> FusionParams {
    FusionParams {
        src_w,
        src_h,
        dst_w,
        dst_h,
        ..Default::default()
    }
}

/// fusion_alpha's dedicated golden harness: three read_write destinations
/// (alpha, mask, coverage) that are read back and concatenated in kernel
/// binding order for the single mirror comparison.
fn golden_run_alpha(
    blender: &GpuFusionMultiResBlender,
    p: FusionParams,
    weights: &[f32],
    scores: &[f32],
    alpha_len: usize,
    mask_len: usize,
    cov_len: usize,
) -> anyhow::Result<Vec<f32>> {
    let device = &blender.device;
    let queue = &blender.queue;

    let mut uniform = [0u8; UNIFORM_SLOT as usize];
    uniform[..std::mem::size_of::<FusionParams>()].copy_from_slice(bytemuck::bytes_of(&p));
    let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fusion_alpha_golden_uniform"),
        contents: &uniform,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let mk_src = |label, data: &[f32]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(data),
            usage: wgpu::BufferUsages::STORAGE,
        })
    };
    let w_buf = mk_src("fusion_alpha_golden_w", weights);
    let s_buf = mk_src("fusion_alpha_golden_s", scores);
    let mk_dst = |label, len: usize| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: ((len * 4) as u64).max(4),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    };
    let alpha_dst = mk_dst("fusion_alpha_golden_alpha", alpha_len);
    let mask_dst = mk_dst("fusion_alpha_golden_mask", mask_len);
    let cov_dst = mk_dst("fusion_alpha_golden_cov", cov_len);

    let bgl = &blender.bgls[kernel_bgl(Kernel::Alpha)];
    let entries = [
        wgpu::BindGroupEntry {
            binding: 0,
            resource: ubuf.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: w_buf.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: s_buf.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: alpha_dst.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 4,
            resource: mask_dst.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 5,
            resource: cov_dst.as_entire_binding(),
        },
    ];
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fusion_alpha_golden_bg"),
        layout: bgl,
        entries: &entries,
    });
    let pl = &blender
        .pipelines
        .iter()
        .find(|(k, _)| *k == Kernel::Alpha)
        .expect("pipeline registered")
        .1;

    let readback_bytes = ((alpha_len + mask_len + cov_len) * 4) as u64;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fusion_alpha_golden_readback"),
        size: readback_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("fusion_alpha_golden_enc"),
    });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("fusion_alpha_golden_pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pl);
        pass.set_bind_group(0, &bg, &[0]);
        pass.dispatch_workgroups(p.dst_w.div_ceil(WORKGROUP), p.dst_h.div_ceil(WORKGROUP), 1);
    }
    // alpha || mask || coverage in kernel binding order.
    let mut off = 0u64;
    for (buf, len) in [
        (&alpha_dst, alpha_len),
        (&mask_dst, mask_len),
        (&cov_dst, cov_len),
    ] {
        enc.copy_buffer_to_buffer(buf, 0, &readback, off, (len * 4) as u64);
        off += (len * 4) as u64;
    }
    queue.submit(Some(enc.finish()));
    read_back(device, &readback, readback_bytes)
}

// ------------------------------------------------------------------
// The harness-referenced gates (aurastitch-gpu/src/lib.rs).
// ------------------------------------------------------------------

/// Kernel-level goldens: every kernel vs an f64 CPU mirror evaluated at
/// the same operands (fixed tap order). Bar 1e-3 linear — same bar as
/// the warp/multiband kernels (ADR-0026/0027); measured residual is f32
/// accumulation noise (~1e-6).
pub fn gpu_fusion_kernels_match_f64_reference() -> anyhow::Result<()> {
    let (device, queue) = test_device()?;
    let blender = GpuFusionMultiResBlender::new(device, queue)?;
    let mut rng = Lcg(0x9E3779B97F4A7C15);
    // Per-kernel-family residual trackers for the summary eprintln.
    let mut d_reduce = 0.0f32;
    let mut d_expand = 0.0f32;
    let mut d_alpha = 0.0f32;
    let mut d_coarse = 0.0f32;
    let mut d_band1 = 0.0f32;

    // reduce_v_rgb + reduce_h_rgb (odd and even source dims).
    for (sw, sh) in [(17u32, 12u32), (16u32, 11u32)] {
        let src = rng.fill((sw * sh * 3) as usize);
        let got_v = golden_run(
            &blender,
            Kernel::ReduceVRgb,
            params(sw, sh, sw, sh),
            &[(1, src.clone())],
            2,
            &[],
            (sw * sh * 3) as usize,
        )?;
        // Mirror: vertical pass only (full-res tmp).
        let mut tmp = vec![0.0f32; (sw * sh) as usize * 3];
        {
            let (w, h) = (sw as usize, sh as usize);
            for y in 0..h {
                for x in 0..w {
                    let mut acc = [0.0f64; 3];
                    for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                        let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                        let si = (sy * w + x) * 3;
                        for c in 0..3 {
                            acc[c] += f64::from(src[si + c]) * f64::from(tap);
                        }
                    }
                    let di = (y * w + x) * 3;
                    for c in 0..3 {
                        tmp[di + c] = acc[c] as f32;
                    }
                }
            }
        }
        let d = max_abs_diff(&got_v, &tmp);
        d_reduce = d_reduce.max(d);
        assert!(
            d <= KERNEL_BAR,
            "reduce_v_rgb {sw}x{sh} diff {d} > {KERNEL_BAR}"
        );

        let (dw, dh) = (sw.div_ceil(2), sh.div_ceil(2));
        let got_h = golden_run(
            &blender,
            Kernel::ReduceHRgb,
            params(sw, sh, dw, dh),
            &[(1, tmp.clone())],
            2,
            &[],
            (dw * dh * 3) as usize,
        )?;
        let (_, _, want) = mirror_reduce_rgb(&src, sw as usize, sh as usize);
        let d = max_abs_diff(&got_h, &want);
        d_reduce = d_reduce.max(d);
        assert!(
            d <= KERNEL_BAR,
            "reduce_h_rgb {sw}x{sh} diff {d} > {KERNEL_BAR}"
        );
    }

    // reduce_v_scalar + reduce_h_scalar.
    for (sw, sh) in [(17u32, 12u32), (9u32, 5u32)] {
        let src = rng.fill((sw * sh) as usize);
        let got_v = golden_run(
            &blender,
            Kernel::ReduceVScalar,
            params(sw, sh, sw, sh),
            &[(1, src.clone())],
            2,
            &[],
            (sw * sh) as usize,
        )?;
        let mut tmp = vec![0.0f32; (sw * sh) as usize];
        {
            let (w, h) = (sw as usize, sh as usize);
            for y in 0..h {
                for x in 0..w {
                    let mut acc = 0.0f64;
                    for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                        let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                        acc += f64::from(src[sy * w + x]) * f64::from(tap);
                    }
                    tmp[y * w + x] = acc as f32;
                }
            }
        }
        let d = max_abs_diff(&got_v, &tmp);
        d_reduce = d_reduce.max(d);
        assert!(
            d <= KERNEL_BAR,
            "reduce_v_scalar {sw}x{sh} diff {d} > {KERNEL_BAR}"
        );

        let (dw, dh) = (sw.div_ceil(2), sh.div_ceil(2));
        let got_h = golden_run(
            &blender,
            Kernel::ReduceHScalar,
            params(sw, sh, dw, dh),
            &[(1, tmp.clone())],
            2,
            &[],
            (dw * dh) as usize,
        )?;
        let (_, _, want) = mirror_reduce_scalar(&src, sw as usize, sh as usize);
        let d = max_abs_diff(&got_h, &want);
        d_reduce = d_reduce.max(d);
        assert!(
            d <= KERNEL_BAR,
            "reduce_h_scalar {sw}x{sh} diff {d} > {KERNEL_BAR}"
        );
    }

    // expand_v_rgb + expand_h_rgb (out-of-range taps dropped at the
    // edges; interior preserves constants).
    let (sw, sh) = (11u32, 7u32);
    let src = rng.fill((sw * sh * 3) as usize);
    let dh = (sh as usize) * 2;
    let got_v = golden_run(
        &blender,
        Kernel::ExpandVRgb,
        params(sw, sh, sw, dh as u32),
        &[(1, src.clone())],
        2,
        &[],
        (sw as usize * dh) * 3,
    )?;
    let tmp = mirror_expand_v_rgb(&src, sw as usize, sh as usize, dh);
    let d = max_abs_diff(&got_v, &tmp);
    d_expand = d_expand.max(d);
    assert!(d <= KERNEL_BAR, "expand_v_rgb diff {d} > {KERNEL_BAR}");

    let dw = (sw as usize) * 2;
    let got_h = golden_run(
        &blender,
        Kernel::ExpandHRgb,
        params(sw, sh, dw as u32, dh as u32),
        &[(1, tmp.clone())],
        2,
        &[],
        dw * dh * 3,
    )?;
    let want = mirror_expand_h_rgb(&tmp, sw as usize, dw, dh);
    let d = max_abs_diff(&got_h, &want);
    d_expand = d_expand.max(d);
    assert!(d <= KERNEL_BAR, "expand_h_rgb diff {d} > {KERNEL_BAR}");

    // expand_sub_rgb (laplacian subtract fused into the horizontal
    // expand).
    let a = rng.fill(dw * dh * 3);
    let got = golden_run(
        &blender,
        Kernel::ExpandSubRgb,
        params(sw, sh, dw as u32, dh as u32),
        &[(1, a.clone()), (2, tmp.clone())],
        3,
        &[],
        dw * dh * 3,
    )?;
    let want = mirror_expand_h_sub_rgb(&a, &tmp, sw as usize, dw, dh);
    let d = max_abs_diff(&got, &want);
    d_expand = d_expand.max(d);
    assert!(d <= KERNEL_BAR, "expand_sub_rgb diff {d} > {KERNEL_BAR}");

    // fusion_alpha: with and without scores; negative/zero weights
    // exercise the skip + zero-default paths.
    for has_scores in [false, true] {
        let (w, h, n) = (13u32, 9u32, 4u32);
        let px = (w * h) as usize;
        let stride_elems = (stride_scalar_bytes(u64::from(w * h)) / 4) as usize;
        let mut wgt = vec![0f32; n as usize * stride_elems];
        let mut scores = vec![0f32; n as usize * stride_elems];
        for i in 0..n as usize {
            let mut ww = rng.fill(px);
            if i == 1 {
                for (p, v) in ww.iter_mut().enumerate() {
                    if p % 5 == 0 {
                        *v = 0.0;
                    } else if p % 7 == 0 {
                        *v = -0.5;
                    }
                }
            }
            wgt[i * stride_elems..i * stride_elems + px].copy_from_slice(&ww);
            let mut ss = rng.fill(px);
            if has_scores && i == 2 {
                for (p, s) in ss.iter_mut().enumerate() {
                    if p % 3 == 0 {
                        *s = -1.0;
                    }
                }
            }
            scores[i * stride_elems..i * stride_elems + px].copy_from_slice(&ss);
        }
        let got = golden_run_alpha(
            &blender,
            FusionParams {
                dst_w: w,
                dst_h: h,
                n_images: n,
                has_scores: u32::from(has_scores),
                stride_scalar: stride_elems as u32,
                ..Default::default()
            },
            &wgt,
            &scores,
            n as usize * stride_elems,
            n as usize * stride_elems,
            px,
        )?;
        // The readback holds alpha || mask || coverage in binding order.
        let (want_alpha, want_mask, want_cov) = mirror_alpha(
            &wgt,
            has_scores.then_some(&scores[..]),
            n as usize,
            px,
            stride_elems,
        );
        let want: Vec<f32> = want_alpha
            .into_iter()
            .chain(want_mask)
            .chain(want_cov)
            .collect();
        let d = max_abs_diff(&got, &want);
        d_alpha = d_alpha.max(d);
        assert!(
            d <= KERNEL_BAR,
            "fusion_alpha (scores={has_scores}) diff {d} > {KERNEL_BAR}"
        );
    }

    // fusion_coarse: real-ish alpha/mass planes (zeros exercise the
    // K <= 0 leave-0 path).
    let (w2, h2, n) = (7u32, 5u32, 3u32);
    let px2 = (w2 * h2) as usize;
    let stride_s_elems = (stride_scalar_bytes(u64::from(w2 * h2)) / 4) as usize;
    let stride_r_elems = (stride_rgb_bytes(u64::from(w2 * h2)) / 4) as usize;
    let mut a2 = vec![0f32; n as usize * stride_s_elems];
    let mut mu2 = vec![0f32; n as usize * stride_s_elems];
    let mut g2 = vec![0f32; n as usize * stride_r_elems];
    for i in 0..n as usize {
        let av = rng
            .fill(px2)
            .into_iter()
            .map(|v| v * 0.3 + 0.4)
            .collect::<Vec<_>>();
        a2[i * stride_s_elems..i * stride_s_elems + px2].copy_from_slice(&av);
        let mut mv = av.clone();
        for (p, v) in mv.iter_mut().enumerate() {
            if p % 4 == 0 {
                *v = 0.0; // non-members exercise the mass form
            }
        }
        mu2[i * stride_s_elems..i * stride_s_elems + px2].copy_from_slice(&mv);
        let gv = rng.fill(px2 * 3);
        g2[i * stride_r_elems..i * stride_r_elems + px2 * 3].copy_from_slice(&gv);
    }
    let got = golden_run(
        &blender,
        Kernel::Coarse,
        FusionParams {
            dst_w: w2,
            dst_h: h2,
            n_images: n,
            stride_rgb: stride_r_elems as u32,
            stride_scalar: stride_s_elems as u32,
            gamma: GAMMA2,
            s: S2,
            ..Default::default()
        },
        &[(1, a2.clone()), (2, mu2.clone()), (3, g2.clone())],
        4,
        &[],
        px2 * 3,
    )?;
    let want = mirror_coarse(
        &a2,
        &mu2,
        &g2,
        n as usize,
        px2,
        stride_s_elems,
        stride_r_elems,
        f64::from(GAMMA2),
        f64::from(S2),
    );
    let d = max_abs_diff(&got, &want);
    d_coarse = d_coarse.max(d);
    assert!(d <= KERNEL_BAR, "fusion_coarse diff {d} > {KERNEL_BAR}");

    // fusion_band1.
    let (w1, h1) = (11u32, 7u32);
    let px1 = (w1 * h1) as usize;
    let stride_s1 = (stride_scalar_bytes(u64::from(w1 * h1)) / 4) as usize;
    let stride_r1 = (stride_rgb_bytes(u64::from(w1 * h1)) / 4) as usize;
    let mut a1 = vec![0f32; n as usize * stride_s1];
    let mut l1 = vec![0f32; n as usize * stride_r1];
    for i in 0..n as usize {
        let av = rng
            .fill(px1)
            .into_iter()
            .map(|v| v * 0.4 + 0.45)
            .collect::<Vec<_>>();
        a1[i * stride_s1..i * stride_s1 + px1].copy_from_slice(&av);
        let lv = rng.fill(px1 * 3);
        l1[i * stride_r1..i * stride_r1 + px1 * 3].copy_from_slice(&lv);
    }
    let up_m2 = rng.fill(px1 * 3);
    let got = golden_run(
        &blender,
        Kernel::Band1,
        FusionParams {
            dst_w: w1,
            dst_h: h1,
            n_images: n,
            stride_rgb: stride_r1 as u32,
            stride_scalar: stride_s1 as u32,
            ..Default::default()
        },
        &[(1, a1.clone()), (2, l1.clone()), (3, up_m2.clone())],
        4,
        &[],
        px1 * 3,
    )?;
    let want = mirror_band1(&a1, &l1, &up_m2, n as usize, px1, stride_s1, stride_r1);
    let d = max_abs_diff(&got, &want);
    d_band1 = d_band1.max(d);
    assert!(d <= KERNEL_BAR, "fusion_band1 diff {d} > {KERNEL_BAR}");

    // fusion_finish (holes exercise the exact-0 path; values near the
    // bracket ends exercise the clamp).
    let (wf, hf) = (13u32, 8u32);
    let pxf = (wf * hf) as usize;
    let stride_s0 = (stride_scalar_bytes(u64::from(wf * hf)) / 4) as usize;
    let stride_r0 = (stride_rgb_bytes(u64::from(wf * hf)) / 4) as usize;
    let mut a0 = vec![0f32; n as usize * stride_s0];
    let mut l0 = vec![0f32; n as usize * stride_r0];
    for i in 0..n as usize {
        let av = rng
            .fill(pxf)
            .into_iter()
            .map(|v| v * 0.4 + 0.45)
            .collect::<Vec<_>>();
        a0[i * stride_s0..i * stride_s0 + pxf].copy_from_slice(&av);
        let lv = rng.fill(pxf * 3);
        l0[i * stride_r0..i * stride_r0 + pxf * 3].copy_from_slice(&lv);
    }
    let up_b1 = rng.fill(pxf * 3);
    let mut coverage = vec![0f32; pxf];
    for (p, c) in coverage.iter_mut().enumerate() {
        *c = if p % 5 == 0 { 0.0 } else { 1.0 };
    }
    let got = golden_run(
        &blender,
        Kernel::Finish,
        FusionParams {
            dst_w: wf,
            dst_h: hf,
            n_images: n,
            stride_rgb: stride_r0 as u32,
            stride_scalar: stride_s0 as u32,
            ..Default::default()
        },
        &[
            (1, a0.clone()),
            (2, l0.clone()),
            (3, up_b1.clone()),
            (4, coverage.clone()),
        ],
        5,
        &[],
        pxf * 3,
    )?;
    let want = mirror_finish(
        &a0, &l0, &up_b1, &coverage, n as usize, pxf, stride_s0, stride_r0,
    );
    let d = max_abs_diff(&got, &want);
    assert!(d <= KERNEL_BAR, "fusion_finish diff {d} > {KERNEL_BAR}");
    eprintln!(
        "gpu fusion kernel goldens: all kernels <= {KERNEL_BAR} \
         (largest measured residual this run: reduce {d_reduce}, expand {d_expand}, \
         alpha {d_alpha}, coarse {d_coarse}, band1 {d_band1}, finish {d})",
    );
    Ok(())
}

/// Full-tile golden: `blend_tile_prepared` vs the complete CPU-operator
/// f64 mirror, across the load-bearing configurations (scores on/off,
/// feather on/off, hole tile, degenerate 1x1, odd sizes, 2–4 images),
/// plus run-to-run byte determinism including a different-shape tile in
/// between (state-pollution check on the reused capacity buffers).
pub fn gpu_fusion_tile_matches_f64_mirror_and_is_deterministic() -> anyhow::Result<()> {
    let (device, queue) = test_device()?;
    let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

    let (mut rng, w, h, n) = (Lcg(0xDEADBEEF), 37u32, 23u32, 3usize);
    let px0 = (w * h) as usize;
    let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
    let weight_tiles: Vec<Vec<f32>> = (0..n)
        .map(|i| {
            let mut t = rng.fill(px0);
            if i == 0 {
                for (p, v) in t.iter_mut().enumerate() {
                    if p % 4 == 0 {
                        *v = 0.0;
                    } else if p % 11 == 0 {
                        *v = -1.0;
                    }
                }
            }
            t
        })
        .collect();
    let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();

    let inputs = PreparedTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: Some(&score_tiles),
        feather_radius: 0,
        validity_tiles: None,
    };
    blender.ensure_capacity(n, w, h)?;
    let gpu_out = blender.blend_tile_prepared(&inputs)?;
    let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs));
    let d = max_abs_diff(&gpu_out, &want);
    let mut d_tile_worst = d;
    assert!(
        d <= KERNEL_BAR,
        "gpu fusion tile vs f64 mirror: {d} > {KERNEL_BAR}"
    );

    // No-scores path (alpha = normalized softened weights).
    let inputs_nos = PreparedTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: None,
        feather_radius: 0,
        validity_tiles: None,
    };
    let got = blender.blend_tile_prepared(&inputs_nos)?;
    let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_nos));
    let d = max_abs_diff(&got, &want);
    assert!(
        d <= KERNEL_BAR,
        "gpu fusion tile (no scores): {d} > {KERNEL_BAR}"
    );
    d_tile_worst = d_tile_worst.max(d);

    // Feathered path (device-side soften vs the CPU f64 box blur).
    let inputs_feather = PreparedTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: Some(&score_tiles),
        feather_radius: 2,
        validity_tiles: None,
    };
    let got = blender.blend_tile_prepared(&inputs_feather)?;
    let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_feather));
    let d = max_abs_diff(&got, &want);
    assert!(
        d <= KERNEL_BAR,
        "gpu fusion tile (feather 2): {d} > {KERNEL_BAR}"
    );
    d_tile_worst = d_tile_worst.max(d);

    // Zero-coverage hole tile: every weight zero -> exact 0 output.
    let hole_weights: Vec<Vec<f32>> = (0..n).map(|_| vec![0.0f32; px0]).collect();
    let inputs_hole = PreparedTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &hole_weights,
        score_tiles: Some(&score_tiles),
        feather_radius: 0,
        validity_tiles: None,
    };
    let got = blender.blend_tile_prepared(&inputs_hole)?;
    let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_hole));
    let d = max_abs_diff(&got, &want);
    assert!(
        d <= KERNEL_BAR,
        "gpu fusion tile (hole): {d} > {KERNEL_BAR}"
    );
    d_tile_worst = d_tile_worst.max(d);
    assert!(
        got.iter().all(|&v| v == 0.0),
        "zero-coverage tile must fuse to exact 0"
    );

    // Degenerate 1x1 and odd-sized tiles on the reused capacity.
    let inputs_px = PreparedTileInputs {
        tile_w: 1,
        tile_h: 1,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: Some(&score_tiles),
        feather_radius: 0,
        validity_tiles: None,
    };
    let got = blender.blend_tile_prepared(&inputs_px)?;
    let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_px));
    let d = max_abs_diff(&got, &want);
    assert!(d <= KERNEL_BAR, "gpu fusion 1x1 tile: {d} > {KERNEL_BAR}");
    d_tile_worst = d_tile_worst.max(d);

    let (mut rng3, w3, h3) = (Lcg(0x31337), 29u32, 15u32);
    let px3 = (w3 * h3) as usize;
    let image_tiles3: Vec<Vec<f32>> = (0..n).map(|_| rng3.fill(px3 * 3)).collect();
    let weight_tiles3: Vec<Vec<f32>> = (0..n).map(|_| rng3.fill(px3)).collect();
    let score_tiles3: Vec<Vec<f32>> = (0..n).map(|_| rng3.fill(px3)).collect();
    let inputs3 = PreparedTileInputs {
        tile_w: w3,
        tile_h: h3,
        image_tiles_rgb: &image_tiles3,
        weight_tiles: &weight_tiles3,
        score_tiles: Some(&score_tiles3),
        feather_radius: 1,
        validity_tiles: None,
    };
    let got = blender.blend_tile_prepared(&inputs3)?;
    let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs3));
    let d = max_abs_diff(&got, &want);
    assert!(d <= KERNEL_BAR, "gpu fusion odd tile: {d} > {KERNEL_BAR}");
    d_tile_worst = d_tile_worst.max(d);

    // Multi-image sweep n = 2..4 (fresh capacity per count).
    for n2 in 2..=4usize {
        let (mut rng4, w4, h4) = (Lcg(0x5EED00 + n2 as u64), 19u32, 13u32);
        let px4 = (w4 * h4) as usize;
        let tiles: Vec<Vec<f32>> = (0..n2).map(|_| rng4.fill(px4 * 3)).collect();
        let wts: Vec<Vec<f32>> = (0..n2).map(|_| rng4.fill(px4)).collect();
        let scs: Vec<Vec<f32>> = (0..n2).map(|_| rng4.fill(px4)).collect();
        let inputs4 = PreparedTileInputs {
            tile_w: w4,
            tile_h: h4,
            image_tiles_rgb: &tiles,
            weight_tiles: &wts,
            score_tiles: Some(&scs),
            feather_radius: 0,
            validity_tiles: None,
        };
        blender.ensure_capacity(n2, w4, h4)?;
        let got = blender.blend_tile_prepared(&inputs4)?;
        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs4));
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "gpu fusion n={n2}: {d} > {KERNEL_BAR}");
        d_tile_worst = d_tile_worst.max(d);
    }
    blender.ensure_capacity(n, w, h)?;

    // Determinism: same tile after shape churn must be byte-identical.
    let run1 = blender.blend_tile_prepared(&inputs)?;
    let _ = blender.blend_tile_prepared(&inputs_px)?;
    let _ = blender.blend_tile_prepared(&inputs3)?;
    let (mut rng2, w2, h2) = (Lcg(0xABCDEF), 24u32, 31u32);
    let px2 = (w2 * h2) as usize;
    let image_tiles2: Vec<Vec<f32>> = (0..n).map(|_| rng2.fill(px2 * 3)).collect();
    let weight_tiles2: Vec<Vec<f32>> = (0..n).map(|_| rng2.fill(px2)).collect();
    let score_tiles2: Vec<Vec<f32>> = (0..n).map(|_| rng2.fill(px2)).collect();
    let inputs2 = PreparedTileInputs {
        tile_w: w2,
        tile_h: h2,
        image_tiles_rgb: &image_tiles2,
        weight_tiles: &weight_tiles2,
        score_tiles: Some(&score_tiles2),
        feather_radius: 0,
        validity_tiles: None,
    };
    let _ = blender.blend_tile_prepared(&inputs2)?;
    let run2 = blender.blend_tile_prepared(&inputs)?;
    assert_eq!(
        bytemuck::cast_slice::<f32, u8>(&run1),
        bytemuck::cast_slice::<f32, u8>(&run2),
        "gpu fusion must be run-to-run byte-deterministic"
    );
    eprintln!(
        "gpu fusion tile golden: all configurations <= {KERNEL_BAR}              (worst measured residual vs the f64 mirror: {d_tile_worst})"
    );
    Ok(())
}

/// Shorter-than-n validity set: the CPU clips PER IMAGE
/// (`softened_weights` uses `validity_tiles.and_then(|v| v.get(i))` — a
/// missing image is fully valid). The OLD GPU dropped the whole set when
/// `v.len() < n`, skipping the clip for EVERY image; this gate pins the
/// per-image behavior and fails against that dropped-set behavior (the
/// fixture's clipped-vs-unclipped separation is asserted to exceed the
/// kernel bar, so the old behavior cannot slip under it).
pub fn gpu_fusion_prepared_short_validity_set_clips_per_image() -> anyhow::Result<()> {
    let (device, queue) = test_device()?;
    let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

    let (mut rng, w, h, n) = (Lcg(0xF00D), 37u32, 23u32, 3usize);
    let px0 = (w * h) as usize;
    let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
    let weight_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
    let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
    // Validity for images 0 and 1 ONLY (the set is shorter than n); a
    // sparse 0/1 pattern so the soften clip bites across each plate.
    let validity: Vec<Vec<u8>> = (0..2)
        .map(|i| {
            (0..px0)
                .map(|p| if (p / 7 + i) % 3 == 0 { 0u8 } else { 1u8 })
                .collect()
        })
        .collect();

    let inputs = PreparedTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: Some(&score_tiles),
        feather_radius: 2,
        validity_tiles: Some(&validity),
    };
    blender.ensure_capacity(n, w, h)?;
    let got = blender.blend_tile_prepared(&inputs)?;

    let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs));
    let d = max_abs_diff(&got, &want);
    assert!(
        d <= KERNEL_BAR,
        "short validity set: gpu vs per-image-clipped mirror {d} > {KERNEL_BAR}"
    );

    // Anti-vacuous: validity=None is what the old dropped-set behavior
    // effectively computed. The fixture must separate the two mirrors
    // beyond the bar, else this gate could not detect the regression.
    let unclipped = mirror_fusion_tile(&MirrorInputs {
        validity_tiles: None,
        ..MirrorInputs::from_prepared(&inputs)
    });
    let d_disc = max_abs_diff(&want, &unclipped);
    assert!(
        d_disc > KERNEL_BAR,
        "fixture does not discriminate: clipped vs unclipped diff {d_disc} <= {KERNEL_BAR}"
    );
    Ok(())
}

#[test]
fn gpu_fusion_prepared_short_validity_set_gate() {
    let res = gpu_fusion_prepared_short_validity_set_clips_per_image();
    if let Err(e) = res {
        let msg = format!("{e:#}");
        if crate::render_kernels::is_adapter_absent(&e) {
            eprintln!("skipping gpu test: {msg}");
            return;
        }
        panic!("gpu fusion short-validity gate failed: {msg}");
    }
}

/// Anti-vacuous: prove the 1e-3 gate actually discriminates. The GPU
/// output must sit within the bar of the correct CPU-operator mirror,
/// and clearly OUTSIDE the bar of (a) the seam-multiband operator's
/// output on the same inputs (the wrong operator — exactly what the old
/// refusal existed to prevent) and (b) a gamma-perturbed mirror
/// (gamma x 1.02) — proving the pinned coarse band is actually
/// exercised.
pub fn gpu_fusion_anti_vacuous_gate() -> anyhow::Result<()> {
    let (device, queue) = test_device()?;
    let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

    let (mut rng, w, h, n) = (Lcg(0xC0FFEE), 41u32, 27u32, 3usize);
    let px0 = (w * h) as usize;
    // High-frequency fixture + asymmetric scores: the pyramid structure
    // and the coarse band must both matter.
    let image_tiles: Vec<Vec<f32>> = (0..n)
        .map(|i| {
            (0..px0 * 3)
                .map(|p| {
                    let hf = if (p / 3 + i) % 2 == 0 { 0.45 } else { 0.05 };
                    (hf + rng.next_f32() * 0.1).clamp(0.0, 1.0)
                })
                .collect()
        })
        .collect();
    let weight_tiles: Vec<Vec<f32>> = (0..n)
        .map(|i| {
            (0..px0)
                .map(|p| {
                    let base = if (p + i) % 4 == 0 { 0.0 } else { 0.9 };
                    (base + rng.next_f32() * 0.2).clamp(0.0, 1.0)
                })
                .collect()
        })
        .collect();
    let score_tiles: Vec<Vec<f32>> = (0..n)
        .map(|_| (0..px0).map(|p| ((p % 7) as f32 / 6.0).max(0.05)).collect())
        .collect();
    let inputs = PreparedTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: Some(&score_tiles),
        feather_radius: 0,
        validity_tiles: None,
    };
    blender.ensure_capacity(n, w, h)?;
    let gpu_out = blender.blend_tile_prepared(&inputs)?;

    let correct = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs));
    let d_correct = max_abs_diff(&gpu_out, &correct);
    assert!(
        d_correct <= KERNEL_BAR,
        "correct mirror outside bar: {d_correct} > {KERNEL_BAR}"
    );

    // (a) The seam-multiband operator on the same inputs (feather 0 so
    // both operators see identical raw weights): a fusion render routed
    // through the WRONG operator must exceed the bar loudly.
    let mb_inputs = BlendTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: Some(&score_tiles),
    };
    let wrong_operator = crate::blend::tests::mirror_multiband_tile(&mb_inputs, 3, 1.0);
    let d_wrong = max_abs_diff(&gpu_out, &wrong_operator);
    assert!(
        d_wrong > KERNEL_BAR * 2.0,
        "seam-multiband output indistinguishable from the pinned fusion operator \
         ({d_wrong}) — gate would be vacuous"
    );

    // (b) Gamma-perturbed mirror (gamma x 1.02): the pinned coarse-band
    // constants must actually be exercised.
    let perturbed = mirror_fusion_tile(
        &MirrorInputs::from_prepared(&inputs).with_gamma(f64::from(GAMMA2) * 1.02),
    );
    let d_gamma = max_abs_diff(&gpu_out, &perturbed);
    assert!(
        d_gamma > KERNEL_BAR * 2.0,
        "gamma-perturbed mirror indistinguishable from the pinned operator \
         ({d_gamma}) — gate would be vacuous"
    );
    eprintln!(
        "gpu fusion anti-vacuous: correct {d_correct:.2e} | wrong operator {d_wrong:.3e} | \
         gamma x1.02 {d_gamma:.3e} (bar {KERNEL_BAR})"
    );
    Ok(())
}

/// Perf smoke (blender level): GPU tile vs the CPU-mirror pipeline on a
/// representative desktop work tile. The authoritative CPU-vs-GPU
/// measurement (real render loop) lives in
/// `aurastitch-core/tests/gpu_parity.rs`; this one keeps a same-build
/// sanity ratio and prints both timings.
pub fn gpu_fusion_tile_perf_smoke() -> anyhow::Result<()> {
    let (device, queue) = test_device()?;
    let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

    let (mut rng, w, h, n) = (Lcg(0x5EED), 512u32, 512u32, 4usize);
    let px0 = (w * h) as usize;
    let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
    let weight_tiles: Vec<Vec<f32>> = (0..n)
        .map(|_| {
            (0..px0)
                .map(|p| if p % 16 == 0 { 0.0 } else { 0.5 })
                .collect()
        })
        .collect();
    let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
    let inputs = PreparedTileInputs {
        tile_w: w,
        tile_h: h,
        image_tiles_rgb: &image_tiles,
        weight_tiles: &weight_tiles,
        score_tiles: Some(&score_tiles),
        feather_radius: 0,
        validity_tiles: None,
    };
    blender.ensure_capacity(n, w, h)?;

    // Warmup (pipeline/shader compilation caches).
    let _ = blender.blend_tile_prepared(&inputs)?;

    let gpu_started = std::time::Instant::now();
    for _ in 0..3 {
        let _ = blender.blend_tile_prepared(&inputs)?;
    }
    let gpu_elapsed = gpu_started.elapsed();

    let mirror_inputs = MirrorInputs::from_prepared(&inputs);
    let cpu_started = std::time::Instant::now();
    let _ = mirror_fusion_tile(&mirror_inputs);
    let _ = mirror_fusion_tile(&mirror_inputs);
    let _ = mirror_fusion_tile(&mirror_inputs);
    let cpu_elapsed = cpu_started.elapsed();

    println!(
        "gpu fusion perf smoke ({w}x{h} tile, {n} images, 3 bands): \
         gpu 3 tiles {:?} ({:?}/tile), cpu-mirror 3 tiles {:?} ({:?}/tile)",
        gpu_elapsed,
        gpu_elapsed / 3,
        cpu_elapsed,
        cpu_elapsed / 3,
    );
    // Smoke bound only: the GPU stage must not be a catastrophic
    // regression vs the CPU-mirror math on this host (real gate in core).
    assert!(
        gpu_elapsed.as_secs_f64() <= cpu_elapsed.as_secs_f64() * 3.0 + 0.5,
        "gpu fusion unexpectedly slow: gpu {gpu_elapsed:?} vs cpu-mirror {cpu_elapsed:?}"
    );
    Ok(())
}
