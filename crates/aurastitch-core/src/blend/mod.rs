//! Blend operators over per-image work tiles (feather, multiband
//! Laplacian-pyramid, the pinned multi-resolution fusion, the gradient-seam
//! corrector inputs).
//!
//! # Coverage convention ("sample present" vs blend weight)
//!
//! Every blender in this module consumes tiles under ONE convention (it
//! prevents halos on flat fields; `multiband.rs` has the regression tests):
//!
//! * **Sample present** ("validity"): the source image actually projects to /
//!   is sampled at that pixel, so the plate holds REAL content there (never
//!   the zero-fill that merely means "nothing stored"). Recorded per image in
//!   [`BlendTileContext::validity_tiles`] (1 = sample present, 0 = no
//!   sample).
//! * **Blend weight** ("ownership"): how much the image contributes to the
//!   composite at that pixel. Weight 0 is legitimate at a pixel the image
//!   covers (a non-owner under the seam crossfade, a masked-out region), and
//!   weight > 0 implies sample present.
//!
//! Why the distinction matters: Burt–Adelson multiband reconstruction is only
//! exact when each image is defined wherever its coarse-level weights are
//! non-zero. A plate that is zero-filled wherever the blend weight is zero
//! carries an artificial content→black step; the Laplacian pyramid spreads
//! that step across levels and the per-level weight normalization blends it
//! into the output (two identical constant 0.5 sources rendered min 0.491 /
//! max 0.836 instead of exactly 0.5). The quality render therefore stores a
//! sample for EVERY covered pixel — keeping the blend weight 0 at unowned
//! pixels — and passes the validity masks down; the pyramid then sees real
//! content over each image's full coverage.
//!
//! Consumers that must respect validity:
//!
//! * Feather-radius softening ([`softened_weights`]) spreads each image's
//!   weight past its raw-weight support; the softened result is multiplied by
//!   the validity mask so the spread never lands on pixels holding no sample
//!   (the historical black-bleed defect). Raw weight is 0 at invalid pixels,
//!   so the blur input itself is unaffected — only the spread-out skirt is
//!   clipped.
//! * The exposure-fusion score's contrast term ([`score::box_blur9`]) averages
//!   only valid neighbours, replicating the center pixel for missing ones, so
//!   a covered pixel's contrast does not spike/dip against the zero-filled
//!   margin.
//!
//! Residual (documented, not fixed here): at a pixel where an image is
//! genuinely NOT sampled (its true coverage ends — fisheye image circle,
//! panorama edge), the per-level Gaussian weight pyramid spreads a little
//! coarse-level weight from the image's support into the black plate region.
//! The magnitude is bounded by the coarse Gaussian tail (~2^levels px) and
//! the blend weights there are ≈ 0 by construction (the seam crossfade radius
//! is 8 px and the feather ramp starts at 0 at the coverage edge), so the
//! effect is negligible for the seam/feather geometries this module blends.
//! Should real captures show coverage-edge halos (fisheye circles), the
//! follow-up is push-pull extrapolation of the plates before the pyramid, NOT
//! a change to these operators.
//!
//! Holes are preserved: a canvas pixel no image covers keeps weight 0 for
//! every image, blends to 0, and stays a hole exactly as before (the render's
//! coverage map, hole fill and encode alpha are unchanged by this
//! convention).
//!
//! `validity_tiles: None` selects the LEGACY semantics for callers that have
//! not adopted the convention (softening is not clipped, the score contrast
//! blur is unmasked) — their output is byte-identical to the pre-fix
//! behavior. The quality render always passes explicit validity.
//!
//! # Source alpha is coverage
//!
//! Source-image alpha composes with the convention above as ONE mechanism —
//! it narrows what "sample present" means, it does not add a second
//! weight/validity system:
//!
//! * **Alpha is coverage.** A sampled source alpha (returned by the
//!   `*_rgba` samplers in `crate::sample` / `seam::cost`, always a LINEAR
//!   fraction — never sRGB-decoded) at or below
//!   [`crate::sample::ALPHA_MIN_COVERAGE`] (1/255) marks the pixel **not a
//!   sample**: weight 0, validity 0, no coverage, and the plate RGB stays at
//!   the zero-fill. Garbage RGB stored under transparency is not real
//!   content, so the plate must hold the "no sample" state exactly as when
//!   the projection misses the source. Above the threshold the pixel is a
//!   sample with validity 1.
//! * **Weights-only model (chosen over premultiplied plates).** The stored
//!   plate RGB is the STRAIGHT decoded color; the sampled alpha enters the
//!   blend exactly once, as a multiplier on the effective weight:
//!   `effective_weight = blend_weight × sampled_alpha`. With the blenders'
//!   per-pixel normalization this composites straight colors weighted by
//!   coverage — no double premultiplication, no un-premultiply division, and
//!   a sole contributor renders at full color regardless of its alpha (the
//!   same ownership-not-brightness semantics the RGB masks have: alpha decides
//!   who wins an overlap, not how bright a lone source renders). A
//!   premultiplied-plates model would either double the alpha (weight ×
//!   premultiplied color) or require dividing every per-level pyramid
//!   reconstruction back to straight — more moving parts for the same
//!   composite. It also matches the GPU warp path, which folds the source
//!   alpha into the tile's weight alpha and keeps the tile RGB straight.
//! * **What the blenders see.** Nothing in this module changes: alpha-0
//!   pixels simply never appear as samples (weight 0, validity 0), and
//!   partial alpha arrives pre-folded into `weight_tiles`. Feather-radius
//!   softening and the fusion score contrast blur keep using the validity
//!   masks, so a spread never lands on an alpha-0 pixel either.
//! * **Residual (same shape as the coverage-edge residual above, and
//!   bounded the same way).** Within one bilinear kernel a partial-alpha
//!   texel mixes its neighbors' straight RGB (bounded by the kernel weight
//!   of the transparent texel — inherent to straight-alpha bilinear
//!   sampling). The multiband/fusion coarse-level Gaussian likewise spreads
//!   weight across a HARD alpha boundary the same way it does across a true
//!   coverage edge (the seam crossfade and feather do not ramp at an
//!   interior alpha cut); the spread carries the zero-filled plate (black),
//!   never the garbage RGB, so the residual is a ≤2^levels-px bounded
//!   darkening, not a color bleed. The complete fix is the same recorded
//!   push-pull plate extrapolation follow-up.
//! * **Byte-identity pin.** Fully-opaque inputs sample alpha ≡ 1.0 exactly
//!   (a linear fraction of 255, and bilinear of 1.0s is exactly 1.0), so
//!   every weight multiply is exact and every render is byte-identical to
//!   the previous behavior. The same holds for the seam data cost: the
//!   alpha-≤-threshold exclusion penalty is never applied at alpha 1.
//!
//! Consumers that apply the semantics: the three quality-render warp loops
//! (`final_render_quality`), the GPU warp kernel (`aurastitch-gpu`'s
//! `warp_sample.wgsl` folds the sampled source alpha into the tile weight and
//! the CPU parity mirror does the same), the seam data cost / edge-weight
//! samplers (`seam::optimum`, `seam::simple` — a transparent sample is treated
//! like a fully red-masked one, "source transparency is an
//! exclusion mask"), the defish outside-circle fill (`lens::fisheye` returns
//! transparent instead of opaque black), the patch over-operator
//! (`patch::apply_patches_to_tile` — straight-alpha over), and the
//! baseline/preview feather renderer (`render::CpuFeatherRenderer`).

pub(crate) mod bright_handoff;
pub mod feather;
pub mod fusion_multires;
pub mod gradient;
pub mod multiband;
pub mod pyramid;
pub mod score;

use crate::Error;

#[derive(Debug, Clone)]
pub struct BlendTileContext<'a> {
    pub tile_w: u32,
    pub tile_h: u32,
    /// Linear RGB tiles per image, interleaved RGB, length = tile_w*tile_h*3.
    pub image_tiles_rgb: &'a [Vec<f32>],
    /// Weight tiles per image, length = tile_w*tile_h.
    pub weight_tiles: &'a [Vec<f32>],
    /// Optional per-image score tiles (e.g. exposure-fusion well-exposedness),
    /// each length = tile_w*tile_h; combined multiplicatively with weights.
    pub score_tiles: Option<&'a [Vec<f32>]>,
    /// Per-image "sample present" masks (see the module docs): 1 where the
    /// plate holds a real sample, 0 where it does not. `None` = legacy
    /// semantics (validity treated as raw weight > 0; softening unclipped,
    /// score blur unmasked). Length = number of images, each length
    /// tile_w*tile_h.
    pub validity_tiles: Option<&'a [Vec<u8>]>,
}

#[derive(Debug, Clone)]
pub struct TileRGBA {
    pub w: u32,
    pub h: u32,
    /// Linear RGBA, interleaved RGBA, length = w*h*4.
    pub rgba: Vec<f32>,
    /// Winning source image index per pixel; `Some` only when score tiles
    /// were provided (pixels without coverage hold u16::MAX).
    pub image_index: Option<Vec<u16>>,
}

pub trait Blender: Send + Sync {
    fn blend_tile(&self, ctx: &BlendTileContext) -> Result<TileRGBA, Error>;
}

pub(crate) fn effective_weight(
    weight: f32,
    score_tiles: Option<&[Vec<f32>]>,
    image: usize,
    pixel: usize,
) -> f32 {
    let w = weight.max(0.0);
    match score_tiles.and_then(|s| s.get(image)) {
        Some(tile) => w * tile.get(pixel).copied().unwrap_or(0.0).max(0.0),
        None => w,
    }
}

/// Feather-radius-soften every image's weight tile, clipping the softened
/// skirt to the per-image validity mask (see the module docs). `radius == 0`
/// is the identity (no softening, no clipping — the raw weights already are
/// 0 wherever there is no sample). `validity == None` is the legacy,
/// unclipped behavior for callers that have not adopted the coverage
/// convention.
pub(crate) fn softened_weights(
    weight_tiles: &[Vec<f32>],
    validity_tiles: Option<&[Vec<u8>]>,
    tile_w: u32,
    tile_h: u32,
    radius: u16,
) -> Vec<Vec<f32>> {
    if radius == 0 {
        Vec::new()
    } else {
        use rayon::prelude::*;
        let px = (tile_w as usize) * (tile_h as usize);
        weight_tiles
            .par_iter()
            .enumerate()
            .map(|(i, wt)| {
                let mut out = soften_weights(wt, tile_w, tile_h, u32::from(radius));
                if let Some(v) = validity_tiles.and_then(|v| v.get(i)) {
                    for (o, &valid) in out.iter_mut().zip(v.iter().take(px)) {
                        if valid == 0 {
                            *o = 0.0;
                        }
                    }
                }
                out
            })
            .collect()
    }
}

/// Spread seam weights in smooth overlaps while retaining the seam near
/// texture or a silhouette. The original coverage and weight policy remain
/// in force wherever fewer than two plates can contribute.
#[allow(clippy::too_many_arguments)]
pub(crate) fn soften_low_texture_seams(
    tiles: &[Vec<f32>],
    weights: &mut [Vec<f32>],
    validity: &[Vec<u8>],
    w: u32,
    h: u32,
    radius: u16,
    rows_before_motion: u32,
) {
    if radius == 0
        || w < 5
        || h < 5
        || rows_before_motion == 0
        || weights
            .iter()
            .filter(|tile| tile.iter().any(|&weight| weight > 0.0))
            .take(2)
            .count()
            < 2
    {
        return;
    }
    use rayon::prelude::*;
    let stride = w as usize;
    let softened: Vec<_> = weights
        .par_iter()
        .zip(validity)
        .map(|(weights, valid)| {
            let mut tile = box_blur_weights(weights, stride, h as usize, usize::from(radius));
            for (weight, &present) in tile.iter_mut().zip(valid) {
                if present == 0 {
                    *weight = 0.0;
                }
            }
            tile
        })
        .collect();
    // Per-pixel min/max/count over the plates: rows in parallel, plates in
    // order within a row (2026-12-09; min, max and counts are exact).
    let mut contrast = vec![0.0f32; stride * h as usize];
    let mut contributors = vec![0u8; contrast.len()];
    let mut dark = vec![f32::INFINITY; contrast.len()];
    let mut light = vec![0.0f32; contrast.len()];
    contrast
        .par_chunks_mut(stride)
        .zip(contributors.par_chunks_mut(stride))
        .zip(
            dark.par_chunks_mut(stride)
                .zip(light.par_chunks_mut(stride)),
        )
        .enumerate()
        .filter(|(y, _)| (2..h as usize - 2).contains(y))
        .for_each(|(y, ((contrast, contributors), (dark, light)))| {
            for (rgb, (valid, smooth)) in tiles.iter().zip(validity.iter().zip(&softened)) {
                let luma = |p: usize| {
                    (0.2126 * rgb[3 * p] + 0.7152 * rgb[3 * p + 1] + 0.0722 * rgb[3 * p + 2])
                        .max(0.0)
                };
                for x in 2..stride - 2 {
                    let p = y * stride + x;
                    if smooth[p] <= 0.005 {
                        continue;
                    }
                    contributors[x] = contributors[x].saturating_add(1);
                    let center = luma(p);
                    dark[x] = dark[x].min(center);
                    light[x] = light[x].max(center);
                    for q in [p - 2, p + 2, p - 2 * stride, p + 2 * stride] {
                        if valid[q] != 0 {
                            let other = luma(q);
                            let change = (center - other).abs() / (0.12 + center.max(other));
                            contrast[x] = contrast[x].max(change);
                        }
                    }
                }
            }
        });
    // Protect the neighborhood of a strong edge as well as the edge itself.
    // A small local blur prevents a change between adjacent gate values
    // from showing as a new seam.
    let protection: Vec<_> = contrast
        .into_iter()
        .map(|v| ((v - 0.035) / 0.10).clamp(0.0, 1.0))
        .collect();
    let protection = soften_weights(&protection, w, h, 3);
    // Equal-looking views already join smoothly. Only widen transitions
    // with a visible low-frequency brightness difference.
    let correction: Vec<_> = protection
        .iter()
        .enumerate()
        .map(|(p, &protect)| {
            if contributors[p] < 2 {
                return 0.0;
            }
            let difference = (light[p] - dark[p]) / (0.12 + light[p]);
            let need = ((difference - 0.08) / 0.12).clamp(0.0, 1.0);
            let fade =
                rows_before_motion.saturating_sub((p / stride) as u32) as f32 / f32::from(radius);
            fade.min(1.0) * need * (1.0 - protect).powi(4)
        })
        .collect();
    for (weights, softened) in weights.iter_mut().zip(softened) {
        for ((weight, softened), &mix) in weights.iter_mut().zip(softened).zip(&correction) {
            if mix > 0.0 {
                *weight += (softened - *weight) * mix;
            }
        }
    }
}

/// Bound severe shadow undershoot from mixing Laplacian bands of plates with
/// different exposures and silhouette positions. A dark sample in any
/// valid plate lowers the floor, so real shadows and fine detail survive.
pub(crate) fn limit_blend_shadow_undershoot(
    rgba: &mut [f32],
    plates: &[Vec<f32>],
    validity: &[Vec<u8>],
    coverage: &[u8],
) {
    use crate::seam::cost::luma_linear;
    const MAX_FLOOR: f32 = 0.02;
    for (p, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        if coverage[p] == 0 {
            continue;
        }
        let rgb = [pixel[0].max(0.0), pixel[1].max(0.0), pixel[2].max(0.0)];
        let luma = luma_linear(rgb);
        if luma >= MAX_FLOOR {
            continue;
        }
        let mut darkest = [0.0; 3];
        let mut minimum = f32::INFINITY;
        let mut samples = 0;
        for (plate, present) in plates.iter().zip(validity) {
            if present[p] == 0 {
                continue;
            }
            let start = 3 * p;
            let sample = [
                plate[start].max(0.0),
                plate[start + 1].max(0.0),
                plate[start + 2].max(0.0),
            ];
            let source_luma = luma_linear(sample);
            samples += 1;
            if source_luma < minimum {
                darkest = sample;
                minimum = source_luma;
            }
        }
        let floor = (0.5 * minimum).min(MAX_FLOOR);
        if samples >= 2 && luma < floor {
            let mix = (floor - luma) / (minimum - luma);
            for c in 0..3 {
                pixel[c] = rgb[c] + mix * (darkest[c] - rgb[c]);
            }
        }
    }
}

pub(crate) fn box_blur_weights(tile: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    // The clamped running-sum box filter of one row into `dst`.
    //
    // 2026-12-09 render-speed work: the scan skips its zero ends exactly.
    // While the window holds only `+0.0` samples the sum is exactly `+0.0`
    // (every product, sum and `0.0 - 0.0` of them is `+0.0`), so the scan
    // starts one step before the window reaches the first nonzero sample,
    // with `sum = +0.0`. Once the window has passed the last nonzero sample
    // every update adds `0.0 - 0.0` and leaves the sum unchanged, so every
    // later output repeats the one written there. The f64 operations in
    // between are the original ones, in the same order.
    fn scan_row(row: &[f32], radius: usize, dst: &mut [f64]) {
        let len = row.len();
        let Some((first, last_nonzero)) = nonzero_span(row) else {
            dst.fill(0.0);
            return;
        };
        let sample = |i: usize| f64::from(row[i]);
        let inverse = 1.0 / (2 * radius + 1) as f64;
        let last = len - 1;
        let start = first.saturating_sub(radius + 1);
        let mut sum = 0.0;
        if start == 0 {
            sum = (radius + 1) as f64 * sample(0);
            for i in 1..=radius {
                sum += sample(i.min(last));
            }
        } else {
            dst[..start].fill(0.0);
        }
        let settled = last_nonzero + radius + 1;
        for i in start..len {
            dst[i] = sum * inverse;
            if i == settled {
                let value = dst[i];
                dst[i + 1..].fill(value);
                return;
            }
            sum += sample((i + radius + 1).min(last)) - sample(i.saturating_sub(radius));
        }
    }
    // `scan_row` over four rows at once: each row's sum depends on its
    // previous one, so interleaved rows keep the adders busy. Every row gets
    // the f64 operations of its own scan (the zero ends too: skipping them is
    // exact, so running through them is).
    fn scan_rows(rows: [&[f32]; 4], radius: usize, dst: [&mut [f64]; 4]) {
        let len = rows[0].len();
        let last = len - 1;
        let rows = rows.map(|row| &row[..len]);
        let [d0, d1, d2, d3] = dst.map(|dst| &mut dst[..len]);
        let sample = |i: usize| rows.map(|row| f64::from(row[i]));
        let inverse = 1.0 / (2 * radius + 1) as f64;
        let mut sum = sample(0).map(|v| (radius + 1) as f64 * v);
        for i in 1..=radius {
            let next = sample(i.min(last));
            for (sum, next) in sum.iter_mut().zip(next) {
                *sum += next;
            }
        }
        for i in 0..len {
            d0[i] = sum[0] * inverse;
            d1[i] = sum[1] * inverse;
            d2[i] = sum[2] * inverse;
            d3[i] = sum[3] * inverse;
            let add = sample((i + radius + 1).min(last));
            let sub = sample(i.saturating_sub(radius));
            for ((sum, add), sub) in sum.iter_mut().zip(add).zip(sub) {
                *sum += add - sub;
            }
        }
    }
    fn nonzero_span(values: &[f32]) -> Option<(usize, usize)> {
        let first = values.iter().position(|v| v.to_bits() != 0)?;
        let last = values.iter().rposition(|v| v.to_bits() != 0)?;
        Some((first, last))
    }
    // 2026-12-05 render-speed work: row-major rewrite. The second pass
    // previously read a column-major scratch (`columns[x * h + y]`, an
    // h-element stride per horizontal-pass write, so every 8-byte store
    // touched a fresh cache line) and wrote its output strided. The rewrite
    // keeps the horizontal pass (now into a row-major scratch) and executes
    // the vertical scan as per-column running-sum lanes with x innermost.
    // Every column still receives the identical f64 additions in the
    // identical order (`write(i, sum * inverse)` before the window slide,
    // the same clamped taps), so the produced values are bit-identical.
    //
    // 2026-12-09: the vertical pass reads the horizontal rows from a ring of
    // `2r + 2` rows (every row the sliding window and its clamped edge taps
    // can touch at once, plus three for the rows scanned ahead) instead of a full-frame f64 scratch, which was
    // allocated and faulted in at 8 B per pixel per call. Rows are produced
    // in order on first use; the f64 operations and their order are
    // unchanged, so the outputs stay bit-identical. Both passes skip their
    // zero ends as `scan_row` does: an all-`+0.0` input row has an all-`+0.0`
    // horizontal row, so the input rows bound the vertical nonzero span.
    let mut out = vec![0.0f32; w * h];
    if h == 0 || w == 0 {
        return out;
    }
    let last = h - 1;
    let ring_rows = (2 * radius + 2 + 3).min(h.next_multiple_of(4));
    let mut ring = vec![0.0f64; ring_rows * w];
    let mut produced = 0usize;
    let mut ensure = |ring: &mut [f64], upto: usize| {
        while produced <= upto {
            // Four rows that sit side by side in the ring, unless one is blank
            // (`scan_row` is faster there).
            let first = (produced % ring_rows) * w;
            if produced + 4 <= h && first + 4 * w <= ring.len() {
                let rows: [&[f32]; 4] =
                    std::array::from_fn(|k| &tile[(produced + k) * w..(produced + k + 1) * w]);
                if rows.iter().all(|row| nonzero_span(row).is_some()) {
                    let (a, rest) = ring[first..first + 4 * w].split_at_mut(w);
                    let (b, rest) = rest.split_at_mut(w);
                    let (c, d) = rest.split_at_mut(w);
                    scan_rows(rows, radius, [a, b, c, d]);
                    produced += 4;
                    continue;
                }
            }
            let row = &tile[produced * w..(produced + 1) * w];
            let slot = (produced % ring_rows) * w;
            scan_row(row, radius, &mut ring[slot..slot + w]);
            produced += 1;
        }
    };
    let zero_row = |row: &[f32]| row.iter().all(|v| v.to_bits() == 0);
    let rows_nonzero = tile
        .chunks_exact(w)
        .position(|row| !zero_row(row))
        .zip(tile.chunks_exact(w).rposition(|row| !zero_row(row)));
    let Some((first_row, last_row)) = rows_nonzero else {
        return out;
    };
    let inverse = 1.0 / (2 * radius + 1) as f64;
    let mut sum = vec![0.0f64; w];
    let start = first_row.saturating_sub(radius + 1);
    if start == 0 {
        // Running-sum init per column: (r+1)*s(0) + s(1) + ... + s(r) (clamped).
        ensure(&mut ring, radius.min(last));
        for x in 0..w {
            sum[x] = (radius + 1) as f64 * ring[x];
        }
        for i in 1..=radius {
            let yy = (i.min(last) % ring_rows) * w;
            for x in 0..w {
                sum[x] += ring[yy + x];
            }
        }
    }
    let settled = last_row + radius + 1;
    for y in start..h {
        let out_row = y * w;
        if y == settled {
            for x in 0..w {
                out[out_row + x] = (sum[x] * inverse) as f32;
            }
            let (done, rest) = out.split_at_mut(out_row + w);
            let row = &done[out_row..];
            for chunk in rest.chunks_exact_mut(w) {
                chunk.copy_from_slice(row);
            }
            return out;
        }
        let add = (y + radius + 1).min(last);
        ensure(&mut ring, add);
        let add_row = (add % ring_rows) * w;
        let sub_row = (y.saturating_sub(radius) % ring_rows) * w;
        for x in 0..w {
            out[out_row + x] = (sum[x] * inverse) as f32;
            sum[x] += ring[add_row + x] - ring[sub_row + x];
        }
    }
    out
}

pub fn soften_weights(weights: &[f32], w: u32, h: u32, radius: u32) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return weights.to_vec();
    }
    let r = radius as usize;
    let w = w as usize;
    let h = h as usize;
    let window = 2 * r + 1;
    let window_f = window as f64;
    // Every output is its own sum, so rows run in parallel (2026-12-09).
    use rayon::prelude::*;
    let mut tmp = vec![0.0f64; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        let row = y * w;
        for (x, out) in out.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for dx in -(r as i32)..=(r as i32) {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                acc += weights[row + sx] as f64;
            }
            *out = acc / window_f;
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        for (x, out) in out.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for dy in -(r as i32)..=(r as i32) {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                acc += tmp[sy * w + x];
            }
            *out = (acc / window_f) as f32;
        }
    });
    out
}

#[cfg(test)]
mod box_blur_diff_tests {
    use super::*;

    // Verbatim pre-rewrite implementation (column-major scratch), kept as
    // the bit-identity reference for the row-major box_blur_weights.
    fn ref_box_blur_weights(tile: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
        fn scan(
            len: usize,
            radius: usize,
            sample: impl Fn(usize) -> f64,
            mut write: impl FnMut(usize, f64),
        ) {
            let inverse = 1.0 / (2 * radius + 1) as f64;
            let last = len - 1;
            let mut sum = (radius + 1) as f64 * sample(0);
            for i in 1..=radius {
                sum += sample(i.min(last));
            }
            for i in 0..len {
                write(i, sum * inverse);
                sum += sample((i + radius + 1).min(last)) - sample(i.saturating_sub(radius));
            }
        }
        let mut columns = vec![0.0f64; w * h];
        for (y, row) in tile.chunks_exact(w).enumerate() {
            scan(
                w,
                radius,
                |x| f64::from(row[x]),
                |x, v| columns[x * h + y] = v,
            );
        }
        let mut out = vec![0.0f32; w * h];
        for (x, col) in columns.chunks_exact(h).enumerate() {
            scan(h, radius, |y| col[y], |y, v| out[y * w + x] = v as f32);
        }
        out
    }

    /// Sparse fields (the zero-end skipping, 2026-12-09): blocks of mixed
    /// magnitudes in an otherwise `+0.0` field, all-zero rows and columns
    /// on every side, stray `-0.0` samples (not skippable), and the
    /// degenerate all-zero field. Compared bit for bit.
    #[test]
    fn box_blur_skips_zero_ends_bit_identically() {
        let mut seed = 0x5EED_2026_1209_0001u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed >> 11
        };
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        for case in 0..300 {
            let w = 1 + (next() % 90) as usize;
            let h = 1 + (next() % 70) as usize;
            let mut tile = vec![0.0f32; w * h];
            for _ in 0..(next() % 4) {
                let (x0, y0) = ((next() as usize) % w, (next() as usize) % h);
                let (bw, bh) = (1 + (next() as usize) % 20, 1 + (next() as usize) % 20);
                for y in y0..(y0 + bh).min(h) {
                    for x in x0..(x0 + bw).min(w) {
                        let mantissa = (next() % 1_000_000) as f32 / 1_000_000.0;
                        let scale = [1.0, 1e-3, 1e-7, 7.0][(next() % 4) as usize];
                        tile[y * w + x] = mantissa * scale;
                    }
                }
            }
            if case % 7 == 0 {
                let i = (next() as usize) % (w * h);
                tile[i] = -0.0;
            }
            for r in [0usize, 1, 3, 8, 40] {
                let got = box_blur_weights(&tile, w, h, r);
                let want = ref_box_blur_weights(&tile, w, h, r);
                assert_eq!(bits(&got), bits(&want), "case {case}: {w}x{h} r={r}");
            }
        }
    }

    #[test]
    fn row_major_box_blur_is_bit_identical_to_the_column_major_original() {
        let mut seed = 0x0B0B_B1D3_2026_1205u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 11) & 0xffff_ffff) as f32 / 4_294_967_296.0
        };
        let shapes = [
            (1usize, 1usize),
            (1, 64),
            (64, 1),
            (2, 2),
            (5, 7),
            (64, 33),
            (257, 130),
        ];
        let radii = [0usize, 1, 2, 5, 16, 1000];
        for &(w, h) in &shapes {
            let tile: Vec<f32> = (0..w * h).map(|_| next()).collect();
            for &r in &radii {
                let got = box_blur_weights(&tile, w, h, r);
                let want = ref_box_blur_weights(&tile, w, h, r);
                assert_eq!(got, want, "box_blur {w}x{h} r={r}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soften_weights_zero_radius_is_identity() {
        let w = vec![0.25f32, 0.5, 0.75, 1.0];
        let out = soften_weights(&w, 2, 2, 0);
        assert_eq!(out, w);
    }

    #[test]
    fn adaptive_softening_keeps_silhouette_and_coverage() {
        const N: usize = 48;
        let mut plates = vec![vec![0.3; N * N * 3]; 2];
        plates[1].fill(0.78);
        let mut weights = vec![vec![0.0; N * N]; 2];
        let mut validity = vec![vec![1; N * N]; 2];
        for y in 0..N {
            for x in 0..N {
                let p = y * N + x;
                weights[usize::from(x >= N / 2)][p] = 1.0;
                if (26..40).contains(&y) {
                    plates[0][3 * p..3 * p + 3].fill(if x / 2 % 2 == 0 { 0.1 } else { 0.8 });
                }
                if x < 20 {
                    validity[1][p] = 0;
                }
            }
        }
        soften_low_texture_seams(&plates, &mut weights, &validity, N as u32, N as u32, 10, 42);
        assert!(weights[1][12 * N + 22] > 0.2);
        assert_eq!(weights[1][32 * N + 22], 0.0);
        assert_eq!(weights[1][44 * N + 22], 0.0);
        assert_eq!(weights[1][12 * N + 19], 0.0);
        assert_eq!(weights[0][12 * N + 19], 1.0);
    }

    #[test]
    fn shadow_limit_repairs_undershoot_and_preserves_covered_dark_detail() {
        let mut rgb = [0.0, -0.04, 0.0, 0.7].repeat(5);
        rgb[16..20].copy_from_slice(&[0.02, 0.04, 0.02, 1.0]);
        let original = rgb.clone();
        let dim = vec![0.03; 15];
        let mut bright = vec![0.3; 15];
        bright[3..6].fill(0.0); // One plate really has a black detail here.
        limit_blend_shadow_undershoot(
            &mut rgb,
            &[dim, bright],
            &[vec![1; 5], vec![1, 1, 0, 1, 1]],
            &[1, 1, 1, 0, 1],
        );
        assert_eq!(&rgb[..4], &[0.015, 0.015, 0.015, 0.7]);
        assert_eq!(&rgb[4..], &original[4..]);
    }

    #[test]
    fn shadow_limit_recovers_a_thin_silhouette_at_a_multiband_seam() {
        const W: usize = 64;
        const H: usize = 32;
        let mut plates = vec![vec![0.9; W * H * 3], vec![0.08; W * H * 3]];
        let mut weights = vec![vec![0.0; W * H]; 2];
        let validity = vec![vec![1; W * H]; 2];
        for y in 0..H {
            let stripe = y * W + 31;
            plates[0][3 * stripe..3 * stripe + 3].fill(0.04);
            for x in 0..W {
                weights[usize::from(x >= 32)][y * W + x] = 1.0;
            }
        }
        let mut tile = multiband::MultiBandBlender {
            levels: 5,
            feather: 0,
        }
        .blend_tile(&BlendTileContext {
            tile_w: W as u32,
            tile_h: H as u32,
            image_tiles_rgb: &plates,
            weight_tiles: &weights,
            score_tiles: None,
            validity_tiles: Some(&validity),
        })
        .unwrap();
        let stripe = 4 * ((H / 2) * W + 31);
        let background = 4 * ((H / 2) * W + 38);
        let previous_background = tile.rgba[background];
        assert!(tile.rgba[stripe] < 0.0);
        limit_blend_shadow_undershoot(&mut tile.rgba, &plates, &validity, &[1; W * H]);
        assert!((tile.rgba[stripe] - 0.02).abs() < 1e-6);
        assert_eq!(tile.rgba[background], previous_background);
    }

    #[test]
    fn soften_weights_preserves_constant_field() {
        let w = vec![0.5f32; 36];
        let out = soften_weights(&w, 6, 6, 2);
        assert!(out.iter().all(|&v| (v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn soften_weights_spreads_impulse_symmetrically() {
        let mut w = vec![0.0f32; 9];
        w[4] = 1.0;
        let out = soften_weights(&w, 3, 3, 1);
        for v in &out {
            assert!((v - 1.0 / 9.0).abs() < 1e-6, "v={v}");
        }
    }

    #[test]
    fn softened_weights_clips_spread_to_validity() {
        // Image sampled only on the left half; raw weight 1 there, 0 beyond.
        // A feather radius of 2 spreads weight onto the unsampled right half;
        // with validity the spread must be clipped exactly at the boundary.
        let px = 8usize;
        let mut w = vec![0.0f32; px];
        for v in w.iter_mut().take(4) {
            *v = 1.0;
        }
        let weight_tiles = vec![w];
        let mut validity = vec![0u8; px];
        for v in validity.iter_mut().take(4) {
            *v = 1;
        }
        let unclipped = softened_weights(&weight_tiles, None, 8, 1, 2);
        assert!(unclipped[0][5] > 0.0, "legacy spread reaches x=5");
        let clipped = softened_weights(
            &weight_tiles,
            Some(std::slice::from_ref(&validity)),
            8,
            1,
            2,
        );
        for (x, v) in clipped[0].iter().enumerate().skip(4) {
            assert_eq!(*v, 0.0, "spread must not land on x={x}");
        }
        for (x, (c, u)) in clipped[0].iter().zip(&unclipped[0]).enumerate().take(4) {
            assert!(
                (c - u).abs() < 1e-6,
                "valid interior x={x} must keep the softened weight"
            );
        }
        // Radius 0 stays the identity regardless of validity (the raw weights
        // are returned empty and the blender uses them verbatim).
        assert!(softened_weights(&weight_tiles, Some(&[validity]), 8, 1, 0).is_empty());
    }

    #[test]
    fn effective_weight_without_scores_is_clamped_weight() {
        assert_eq!(effective_weight(-1.0, None, 0, 0), 0.0);
        assert_eq!(effective_weight(0.75, None, 0, 0), 0.75);
    }

    #[test]
    fn effective_weight_multiplies_score() {
        let scores = vec![vec![0.5f32, 2.0], vec![0.0f32; 2]];
        assert_eq!(effective_weight(0.5, Some(&scores), 0, 0), 0.25);
        assert_eq!(effective_weight(0.5, Some(&scores), 0, 1), 1.0);
        assert_eq!(effective_weight(0.5, Some(&scores), 1, 0), 0.0);
        assert_eq!(effective_weight(0.5, Some(&scores), 5, 0), 0.5);
    }
}
