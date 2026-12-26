//! GPU attempts at the stages after the warp: blend, hole fill, tonemap, dither
//! and the fused encode. A failed stage is reported, switched off for the rest
//! of the render, and leaves the tile to the CPU.

use crate::blend::{BlendTileContext, TileRGBA};
use crate::hdr::{ToneMapApplicationMode, ToneMapParams};

use super::gpu_stages::{lock_gpu, tonemap_params_gpu, GpuShared};
use super::output::TileWindow;
use super::params::QualityRenderParams;

pub(super) fn blend_tile_gpu(
    gpu: Option<&GpuShared<'_, '_>>,
    tile: &BlendTileContext<'_>,
    feather_radius: u16,
) -> Option<TileRGBA> {
    let mut gpu_rgb: Option<Vec<f32>> = None;
    let mut gpu_guard = lock_gpu(gpu);
    if let Some(b) = gpu_guard.as_deref_mut() {
        if let Some(phase) = b.stages.blend.as_mut() {
            // The RAW weights go to the device for the feather-radius
            // softening; the score tiles (present for every fusion
            // render — the default recipe's pinned-port fusion kernels
            // consume them for the alpha) are uploaded alongside. Blend
            // order matches the CPU exactly: scores from RAW weights,
            // blending on SOFTENED weights. The fused tiles are already
            // sRGB-encoded for the default recipe (`fusion_code_space` in
            // `compose_tile`) — the GPU operator runs in code space like the
            // CPU one, and the post-blend gain + decode there is unchanged.
            let inputs = aurastitch_gpu::blend::PreparedTileInputs {
                tile_w: tile.tile_w,
                tile_h: tile.tile_h,
                image_tiles_rgb: tile.image_tiles_rgb,
                weight_tiles: tile.weight_tiles,
                score_tiles: tile.score_tiles,
                validity_tiles: tile.validity_tiles,
                feather_radius,
            };
            match phase.blend_tile_prepared(&inputs) {
                Ok(rgb) => {
                    gpu_rgb = Some(rgb);
                    if let Some(diag) = b.diag.as_deref_mut() {
                        if let Some(b) = diag.gpu_blend.as_mut() {
                            b.used = true;
                            b.tiles_gpu += 1;
                        }
                    }
                }
                Err(e) => {
                    b.failed = true;
                    let msg = format!("{e:#}");
                    tracing::warn!("gpu blend tile failed; blending on CPU: {msg}");
                    if let Some(diag) = b.diag.as_deref_mut() {
                        if let Some(b) = diag.gpu_blend.as_mut() {
                            if b.fallback_reason.is_none() {
                                b.fallback_reason = Some(format!("gpu blend tile failed: {msg}"));
                            }
                        }
                    }
                    // Disable for the remainder of the render (mirrors the
                    // warp stage's disable-on-failure behavior).
                    b.stages.blend = None;
                }
            }
        }
    }
    if gpu_rgb.is_none() {
        if let Some(diag) = gpu_guard.as_deref_mut().and_then(|b| b.diag.as_deref_mut()) {
            if let Some(b) = diag.gpu_blend.as_mut() {
                b.tiles_cpu += 1;
            }
        }
    }
    // Release the GPU state before any CPU work on this tile.
    drop(gpu_guard);
    let rgb = gpu_rgb?;
    let mut rgba = Vec::with_capacity(rgb.len() / 3 * 4);
    for px in rgb.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[px[0], px[1], px[2], 1.0]);
    }
    Some(TileRGBA {
        w: tile.tile_w,
        h: tile.tile_h,
        rgba,
        image_index: None,
    })
}

pub(super) fn fill_tile_gpu(
    gpu: Option<&GpuShared<'_, '_>>,
    tile: &mut TileRGBA,
    is_hole: &[u8],
    iterations: u32,
) -> bool {
    if let Some(b) = lock_gpu(gpu).as_deref_mut() {
        if let Some(phase) = b.stages.pixel.as_mut() {
            match phase.fill.as_ref() {
                Some(runner) => match runner.run(tile.w, tile.h, &tile.rgba, is_hole, iterations) {
                    Ok(out) => {
                        tile.rgba = out;
                        if let Some(diag) = b.diag.as_deref_mut() {
                            if let Some(f) = diag.gpu_fill.as_mut() {
                                f.used = true;
                                f.tiles_gpu += 1;
                            }
                        }
                        true
                    }
                    Err(e) => {
                        b.failed = true;
                        let msg = format!("{e:#}");
                        tracing::warn!("gpu fill tile failed; filling on CPU: {msg}");
                        if let Some(diag) = b.diag.as_deref_mut() {
                            if let Some(f) = diag.gpu_fill.as_mut() {
                                if f.fallback_reason.is_none() {
                                    f.fallback_reason =
                                        Some(format!("gpu fill tile failed: {msg}"));
                                }
                                f.tiles_cpu += 1;
                            }
                        }
                        phase.fill = None;
                        false
                    }
                },
                None => false,
            }
        } else {
            false
        }
    } else {
        false
    }
}

/// Tonemap, encode and dither the crop in one dispatch; packed RGBA8.
pub(super) fn encode_tile_gpu(
    gpu: Option<&GpuShared<'_, '_>>,
    params: &QualityRenderParams,
    rgba: &[f32],
    coverage: &[u8],
    TileWindow {
        work_w,
        crop_x,
        crop_y,
        x0,
        y0,
        tw,
        th,
        ..
    }: TileWindow,
) -> Option<Vec<u32>> {
    if let Some(mut fused_guard) = lock_gpu(gpu).filter(|b| b.stages.fused_applicable) {
        let mut gpu = Some(&mut *fused_guard);
        let tm_params = params
            .tonemap
            .as_ref()
            .map(|tm| tonemap_params_gpu(&tm.sanitized(), params.tonemap_mode));
        let attempt = gpu
            .as_mut()
            .and_then(|b| b.stages.pixel.as_mut())
            .and_then(|phase| {
                phase.fused.as_ref().map(|runner| {
                    let (exposure, contrast, saturation, gamma, white_point, operator, mode) =
                        match &tm_params {
                            Some(t) => (
                                t.exposure,
                                t.contrast,
                                t.saturation,
                                t.gamma,
                                t.white_point,
                                t.operator,
                                t.mode,
                            ),
                            None => (0.0, 0.0, 0.0, 0.0, 0.0, 0, 0),
                        };
                    runner.render_tile(
                        rgba,
                        coverage,
                        aurastitch_gpu::render_kernels::fused_pixel::FusedTileParams {
                            exposure,
                            contrast,
                            saturation,
                            gamma,
                            white_point,
                            operator,
                            mode,
                            tm_enabled: tm_params.is_some(),
                            dither_mode: if params.dither
                                == crate::dither::DitherMode::OrderedBayer8
                            {
                                aurastitch_gpu::render_kernels::fused_pixel::DITHER_ORDERED_BAYER8
                            } else {
                                aurastitch_gpu::render_kernels::fused_pixel::DITHER_OFF
                            },
                            work_w,
                            crop_x0: crop_x,
                            crop_y0: crop_y,
                            out_w: tw,
                            out_h: th,
                            full_x0: x0,
                            full_y0: y0,
                        },
                    )
                })
            });
        match attempt {
            Some(Ok(packed)) => {
                if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                    if let Some(f) = diag.gpu_fused.as_mut() {
                        f.used = true;
                        f.tiles_gpu += 1;
                    }
                    if params.tonemap.is_some() {
                        if let Some(t) = diag.gpu_tonemap.as_mut() {
                            t.used = true;
                            t.tiles_gpu += 1;
                            t.fused = true;
                        }
                    }
                    if params.dither == crate::dither::DitherMode::OrderedBayer8 {
                        if let Some(d) = diag.gpu_dither.as_mut() {
                            d.used = true;
                            d.tiles_gpu += 1;
                            d.fused = true;
                        }
                    }
                }
                Some(packed)
            }
            Some(Err(e)) => {
                if let Some(b) = gpu.as_mut() {
                    b.failed = true;
                }
                let msg = format!("{e:#}");
                tracing::warn!("gpu fused pixel tile failed; tile on the separable stages: {msg}");
                if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                    // The fused slot counts the tile's encode work as CPU
                    // (the encode loop of `finish_tile_rgba8` has no other
                    // stage to count it); the tonemap/dither slots only
                    // record why the fused path dropped out — their own
                    // tiles_cpu is counted by the separable path that
                    // actually covers their work there.
                    let reason = format!("gpu fused pixel kernel failed: {msg}");
                    if let Some(f) = diag.gpu_fused.as_mut() {
                        if f.fallback_reason.is_none() {
                            f.fallback_reason = Some(reason.clone());
                        }
                        f.tiles_cpu += 1;
                    }
                    if params.tonemap.is_some() {
                        if let Some(t) = diag.gpu_tonemap.as_mut() {
                            if t.fallback_reason.is_none() {
                                t.fallback_reason = Some(reason.clone());
                            }
                        }
                    }
                    if params.dither == crate::dither::DitherMode::OrderedBayer8 {
                        if let Some(d) = diag.gpu_dither.as_mut() {
                            if d.fallback_reason.is_none() {
                                d.fallback_reason = Some(reason);
                            }
                        }
                    }
                }
                if let Some(phase) = gpu.as_mut().and_then(|b| b.stages.pixel.as_mut()) {
                    phase.fused = None;
                }
                None
            }
            None => None,
        }
    } else {
        None
    }
}

pub(super) fn tonemap_tile_gpu(
    gpu: Option<&GpuShared<'_, '_>>,
    tm: &ToneMapParams,
    mode: ToneMapApplicationMode,
    rgba: &[f32],
) -> Option<Vec<f32>> {
    let mut tm_guard = lock_gpu(gpu);
    let mut gpu = tm_guard.as_deref_mut();
    let gpu_attempt = gpu
        .as_mut()
        .and_then(|b| b.stages.pixel.as_mut())
        .and_then(|phase| {
            phase
                .tonemap
                .as_ref()
                .map(|runner| runner.apply(rgba, tonemap_params_gpu(&tm.sanitized(), mode)))
        });
    match gpu_attempt {
        Some(Ok(out)) => {
            if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                if let Some(t) = diag.gpu_tonemap.as_mut() {
                    t.used = true;
                    t.tiles_gpu += 1;
                }
            }
            Some(out)
        }
        Some(Err(e)) => {
            if let Some(b) = gpu.as_mut() {
                b.failed = true;
            }
            let msg = format!("{e:#}");
            tracing::warn!("gpu tonemap tile failed; tonemapping on CPU: {msg}");
            if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                if let Some(t) = diag.gpu_tonemap.as_mut() {
                    if t.fallback_reason.is_none() {
                        t.fallback_reason = Some(format!("gpu tonemap tile failed: {msg}"));
                    }
                    t.tiles_cpu += 1;
                }
            }
            if let Some(phase) = gpu.as_mut().and_then(|b| b.stages.pixel.as_mut()) {
                phase.tonemap = None;
            }
            None
        }
        None => None,
    }
}

/// Ordered-Bayer dither of an encoded tile; RGB8.
pub(super) fn dither_tile_gpu(
    gpu: Option<&GpuShared<'_, '_>>,
    rgb: &[f32],
    TileWindow { x0, y0, tw, th, .. }: TileWindow,
) -> Option<Vec<u8>> {
    let mut dither_guard = lock_gpu(gpu);
    let mut gpu = dither_guard.as_deref_mut();
    let gpu_attempt = gpu
        .as_mut()
        .and_then(|b| b.stages.pixel.as_mut())
        .and_then(|phase| {
            phase
                .dither
                .as_ref()
                .map(|runner| runner.quantize_tile(rgb, tw, th, x0, y0))
        });
    match gpu_attempt {
        Some(Ok(packed)) => {
            if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                if let Some(d) = diag.gpu_dither.as_mut() {
                    d.used = true;
                    d.tiles_gpu += 1;
                }
            }
            Some(packed)
        }
        Some(Err(e)) => {
            if let Some(b) = gpu.as_mut() {
                b.failed = true;
            }
            let msg = format!("{e:#}");
            tracing::warn!("gpu dither tile failed; dithering on CPU: {msg}");
            if let Some(diag) = gpu.as_mut().and_then(|b| b.diag.as_deref_mut()) {
                if let Some(d) = diag.gpu_dither.as_mut() {
                    if d.fallback_reason.is_none() {
                        d.fallback_reason = Some(format!("gpu dither tile failed: {msg}"));
                    }
                    d.tiles_cpu += 1;
                }
            }
            if let Some(phase) = gpu.as_mut().and_then(|b| b.stages.pixel.as_mut()) {
                phase.dither = None;
            }
            None
        }
        None => None,
    }
}
