//! The canvas-wide composite that gradient seam blending corrects after the
//! tile loop, and that correction.

use crate::Error;

use super::context::{TileLoopCtx, TileProgress};
use super::output::{encode_rgb_to_f32, encode_rgb_to_u8, QualityOutput};
use super::tiling::{RenderTileId, TileGrid};

/// Full-canvas staging for the gradient-seam post-pass (in-memory RGBA8
/// path only): blended center tiles are collected in linear RGB plus a
/// coverage mask, the correction field is solved once over the whole
/// canvas, and only then are the tiles tonemapped/encoded and written.
/// Memory cost ~15 bytes per output pixel on top of the normal render
/// (12 rgb + 1 coverage + 2 owner).
///
/// The `owner` map records the image that ACTUALLY supplied each staged
/// pixel's color: the seam owner where its sample is valid, otherwise the
/// ownership-fallback donor (see `gradient_ownership_fallback`). The
/// corrector's region model follows it so constraints are always measured
/// between the images whose colors really meet there — at fallback pixels
/// the seam label map names an owner whose sample does not exist, and
/// solving against that label would apply the wrong image's field to the
/// donor's color.
pub(super) struct GradientSeamStaging {
    w: u32,
    /// Linear RGB, `w * h * 3`.
    pub(super) rgb: Vec<f32>,
    /// Coverage per pixel (post hole-fill), `w * h`.
    pub(super) coverage: Vec<u8>,
    /// Actual-source label per pixel, [`crate::blend::gradient::NONE`] where
    /// nothing was staged, `w * h`.
    pub(super) owner: Vec<u16>,
}

impl GradientSeamStaging {
    pub(super) fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            rgb: vec![0.0; w as usize * h as usize * 3],
            coverage: vec![0; w as usize * h as usize],
            owner: vec![crate::blend::gradient::NONE; w as usize * h as usize],
        }
    }

    /// Store a blended work tile's center crop (linear RGBA + coverage +
    /// actual-source owner) at its output position.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage(
        &mut self,
        x0: u32,
        y0: u32,
        tw: u32,
        th: u32,
        work_w: u32,
        work_x0: u32,
        work_y0: u32,
        rgba: &[f32],
        coverage: &[u8],
        owner: &[u16],
    ) {
        let crop_x = (x0 - work_x0) as usize;
        let crop_y = (y0 - work_y0) as usize;
        let stride = work_w as usize;
        for row in 0..th as usize {
            let dst = ((y0 as usize + row) * self.w as usize + x0 as usize) * 3;
            let src = ((crop_y + row) * stride + crop_x) * 4;
            let dst_cov = (y0 as usize + row) * self.w as usize + x0 as usize;
            let src_cov = (crop_y + row) * stride + crop_x;
            let n = tw as usize;
            for col in 0..n {
                self.rgb[dst + col * 3] = rgba[src + col * 4];
                self.rgb[dst + col * 3 + 1] = rgba[src + col * 4 + 1];
                self.rgb[dst + col * 3 + 2] = rgba[src + col * 4 + 2];
                self.coverage[dst_cov + col] = coverage[src_cov + col];
                self.owner[dst_cov + col] = owner[src_cov + col];
            }
        }
    }
}

/// Gradient-seam ownership fallback (pure-ownership sampling-hole fix): for
/// every work-tile pixel, record which image actually supplies the color —
/// the highest-weighted contributor, or, when NO image carries weight there
/// (the seam owner's warp sample missed and the hard cut left the pixel with
/// nothing), the lowest-index image holding a valid donor sample. Donor
/// pixels are promoted to full weight so the feather-0 blend emits exactly
/// the donor's sample. Deterministic: the scan runs in ascending pixel order
/// with a lowest-index tie-break. Returns the per-pixel actual-source map
/// (`NONE` where nothing covers).
pub(super) fn gradient_ownership_fallback(
    weight_tiles: &mut [Vec<f32>],
    donor_valid: &[Vec<u8>],
    len: usize,
) -> Vec<u16> {
    let mut owner = vec![crate::blend::gradient::NONE; len];
    for p in 0..len {
        let mut best_w = 0.0f32;
        let mut best_i = u16::MAX;
        for (i, wt) in weight_tiles.iter().enumerate() {
            let w = wt[p];
            // Strict >: an exact tie keeps the lower image index.
            if w > best_w {
                best_w = w;
                best_i = i as u16;
            }
        }
        if best_w > 0.0 {
            owner[p] = best_i;
            continue;
        }
        if let Some(i) = donor_valid
            .iter()
            .position(|v| v.get(p).copied().unwrap_or(0) != 0)
        {
            weight_tiles[i][p] = 1.0;
            owner[p] = i as u16;
        }
    }
    owner
}

/// The per-render gradient-seam staging shared behind one mutex by parallel
/// tile workers (`staged` is the per-chunk completion flags the post-pass
/// checks). Tiles write disjoint center crops; only the mutex ordering of
/// the short copies differs from the sequential loop.
pub(super) struct GradientTileShared {
    pub(super) staging: GradientSeamStaging,
    pub(super) staged: Vec<bool>,
}

/// The pass over the whole canvas behind gradient-seam blending: solves the
/// correction, then encodes and writes the tiles.
pub(super) fn correct_gradient_seams(
    shared: GradientTileShared,
    ctx: &TileLoopCtx<'_>,
    grid: &TileGrid,
    order: &[RenderTileId],
    out: &std::sync::Mutex<QualityOutput<'_>>,
    progress: &mut TileProgress<'_>,
) -> Result<(), Error> {
    let GradientTileShared {
        mut staging,
        staged,
    } = shared;
    let TileLoopCtx {
        params,
        out_w,
        out_h,
        ..
    } = *ctx;
    if staged.iter().any(|v| !v) {
        return Err(Error::InvalidControlPoints {
            message: "gradient seam blending requires the full in-memory render path \
                          (no partial/resume tile subsets or tile filters)"
                .to_string(),
        });
    }
    // Owner map = the actual-source labels recorded by the tile loop's
    // ownership fallback: the image that really supplied each staged
    // pixel's color (seam owner, or the promoted fallback donor where the
    // owner's warp sample missed), NONE where nothing was staged.
    // Uncovered pixels contribute no constraints (a fake delta of 0
    // between two zero-composite owners would drag the field toward zero
    // — the documented uncovered-pixel behavior in `blend::gradient`).
    // Following the actual source (rather than the raw seam label map)
    // keeps the interface constraints measured between the images whose
    // colors really meet at every pixel, including the fallback pixels.
    let owner = std::mem::take(&mut staging.owner);
    let correction = crate::blend::gradient::GradientSeamCorrection::solve(
        out_w,
        out_h,
        &staging.rgb,
        &owner,
        &crate::blend::gradient::GradientSeamParams::default(),
    )?;
    correction.apply(&mut staging.rgb, &owner);
    let gradient_progress_total = order.iter().filter(|tid| grid.contains(tid)).count();
    let mut gradient_progress_done: usize = 0;
    for tid in order {
        if !grid.contains(tid) {
            continue;
        }
        let chunk = grid.chunk(tid);
        let x0 = chunk.tile_x0;
        let y0 = chunk.tile_y0;
        let tw = chunk.tile_w;
        let th = chunk.tile_h;
        if let Some(cb) = progress.as_mut() {
            cb(gradient_progress_done, gradient_progress_total);
        }
        gradient_progress_done += 1;
        let mut out_tile = vec![0u8; (tw as usize) * (th as usize) * 4];
        let mut dither_tile_f32 = if params.dither == crate::dither::DitherMode::Off {
            Vec::new()
        } else {
            vec![0.0f32; (tw as usize) * (th as usize) * 3]
        };
        for row in 0..th as usize {
            for col in 0..tw as usize {
                let sp = ((y0 as usize + row) * out_w as usize + x0 as usize + col) * 3;
                let mut rgb = [staging.rgb[sp], staging.rgb[sp + 1], staging.rgb[sp + 2]];
                if let Some(tm) = &params.tonemap {
                    rgb =
                        crate::hdr::apply_tonemap_to_pixel_with_mode(rgb, tm, params.tonemap_mode);
                }
                let di = (row * (tw as usize) + col) * 4;
                if dither_tile_f32.is_empty() {
                    let c = encode_rgb_to_u8(rgb, params.color_policy, params.view_transform);
                    out_tile[di] = c[0];
                    out_tile[di + 1] = c[1];
                    out_tile[di + 2] = c[2];
                } else {
                    let e = encode_rgb_to_f32(rgb, params.color_policy, params.view_transform);
                    let fi = (row * (tw as usize) + col) * 3;
                    dither_tile_f32[fi] = e[0];
                    dither_tile_f32[fi + 1] = e[1];
                    dither_tile_f32[fi + 2] = e[2];
                }
                out_tile[di + 3] = if staging.coverage
                    [(y0 as usize + row) * out_w as usize + x0 as usize + col]
                    != 0
                {
                    255
                } else {
                    0
                };
            }
        }
        if !dither_tile_f32.is_empty() {
            let rgb8 = crate::dither::quantize_rgb_f32_tile(
                &dither_tile_f32,
                tw,
                th,
                x0,
                y0,
                params.dither,
            );
            for p in 0..(tw as usize) * (th as usize) {
                out_tile[p * 4..p * 4 + 3].copy_from_slice(&rgb8[p * 3..p * 3 + 3]);
            }
        }
        out.lock()
            .expect("tile output mutex poisoned")
            .write_tile_rgba8(x0, y0, tw, th, &out_tile)
            .map_err(|e| Error::InvalidControlPoints {
                message: format!("tile write failed: {e}"),
            })?;
    }
    Ok(())
}
