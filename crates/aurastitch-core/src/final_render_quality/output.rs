//! Render targets of every depth and the encoding of finished pixels.

use crate::render::TiledOutput;
use crate::Error;

use super::gpu_stages::GpuShared;
#[cfg(feature = "gpu")]
use super::gpu_stages::{lock_gpu, tonemap_params_gpu};
use super::params::QualityRenderParams;

pub(super) fn encode_rgb_to_u8(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [u8; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_u8(rgb)
}

pub(super) fn encode_rgb_to_u16(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [u16; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_u16(rgb)
}

/// f32 output encoding: identical tonemap + view-transform treatment as the u8/u16
/// paths so all quality variants produce consistent pixels for the same params.
pub(super) fn encode_rgb_to_f32(
    rgb_linear: [f32; 3],
    policy: crate::color::ColorPolicy,
    view: crate::color::ViewTransform,
) -> [f32; 3] {
    let rgb = view.apply_linear_rgb(rgb_linear);
    policy.encode_linear_rgb_to_f32(rgb)
}

/// The quality render's output target. One driver and one tile body serve
/// every output depth: the 8-bit path owns the GPU blend/pixel stages, the
/// gradient-seam post-pass and the hole-area analysis; the 16-bit and float
/// outputs share everything up to the final per-tile tonemap/encode/write
/// (GPU warp on 16-bit only, as before the merge).
pub(super) enum QualityOutput<'o> {
    Rgba8(&'o mut dyn TiledOutput),
    Rgb16(&'o mut dyn crate::render::TiledOutputRgb16),
    RgbF32(&'o mut dyn crate::render::TiledOutputRgbF32),
}

impl QualityOutput<'_> {
    pub(super) fn is_wide(&self) -> bool {
        !matches!(self, Self::Rgba8(_))
    }

    pub(super) fn init(&mut self, w: u32, h: u32) -> Result<(), crate::render::TiledOutputError> {
        match self {
            Self::Rgba8(o) => o.init(w, h),
            Self::Rgb16(o) => o.init(w, h),
            Self::RgbF32(o) => o.init(w, h),
        }
    }

    pub(super) fn dimensions(&self) -> Option<(u32, u32)> {
        match self {
            Self::Rgba8(o) => o.dimensions(),
            Self::Rgb16(o) => o.dimensions(),
            Self::RgbF32(o) => o.dimensions(),
        }
    }

    pub(super) fn write_tile_rgba8(
        &mut self,
        x0: u32,
        y0: u32,
        w: u32,
        h: u32,
        data: &[u8],
    ) -> Result<(), crate::render::TiledOutputError> {
        match self {
            Self::Rgba8(o) => o.write_tile_rgba8(x0, y0, w, h, data),
            _ => unreachable!("8-bit tile written to a wide-precision output"),
        }
    }

    /// Tonemap + encode + write the center crop of a linear RGBA work tile
    /// for the 16-bit / float outputs (the 8-bit tail lives in the tile body:
    /// it carries the GPU fused encode and the dither stages). The tonemap
    /// stays CPU here: these outputs have no byte encode to absorb the GPU
    /// kernel's transcendental residual, so their goldens stay exact.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn write_wide_tile(
        &mut self,
        params: &QualityRenderParams,
        output_view: crate::color::ViewTransform,
        rgba: &[f32],
        work_w: u32,
        crop_x: usize,
        crop_y: usize,
        x0: u32,
        y0: u32,
        tw: u32,
        th: u32,
    ) -> Result<(), Error> {
        let pixel = |row: usize, col: usize| {
            let si = ((crop_y + row) * (work_w as usize) + crop_x + col) * 4;
            let mut rgb = [rgba[si], rgba[si + 1], rgba[si + 2]];
            if let Some(tm) = &params.tonemap {
                rgb = crate::hdr::apply_tonemap_to_pixel_with_mode(rgb, tm, params.tonemap_mode);
            }
            rgb
        };
        let px = (tw as usize) * (th as usize);
        match self {
            Self::Rgba8(_) => unreachable!("wide tile written to an 8-bit output"),
            Self::Rgb16(o) => {
                let mut out_tile = vec![0u16; px * 3];
                for row in 0..th as usize {
                    for col in 0..tw as usize {
                        let c =
                            encode_rgb_to_u16(pixel(row, col), params.color_policy, output_view);
                        let di = (row * (tw as usize) + col) * 3;
                        out_tile[di..di + 3].copy_from_slice(&c);
                    }
                }
                o.write_tile_rgb16(x0, y0, tw, th, &out_tile)
            }
            Self::RgbF32(o) => {
                let mut out_tile = vec![0.0f32; px * 3];
                for row in 0..th as usize {
                    for col in 0..tw as usize {
                        let c =
                            encode_rgb_to_f32(pixel(row, col), params.color_policy, output_view);
                        let di = (row * (tw as usize) + col) * 3;
                        out_tile[di..di + 3].copy_from_slice(&c);
                    }
                }
                o.write_tile_rgb_f32(x0, y0, tw, th, &out_tile)
            }
        }
        .map_err(map_tiled_output_error)
    }
}

/// A work window and the committed crop inside it.
#[derive(Clone, Copy)]
pub(super) struct TileWindow {
    pub(super) work_w: u32,
    pub(super) work_h: u32,
    pub(super) crop_x: u32,
    pub(super) crop_y: u32,
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) tw: u32,
    pub(super) th: u32,
}

/// Map output-write failures into core errors, keeping caller-driven
/// cancellation / stop requests structured instead of stringly-typed.
fn map_tiled_output_error(e: crate::render::TiledOutputError) -> Error {
    match e {
        crate::render::TiledOutputError::Cancelled => Error::Cancelled,
        crate::render::TiledOutputError::StoppedEarly => Error::StoppedEarly,
        other => Error::InvalidControlPoints {
            message: format!("tile write failed: {other}"),
        },
    }
}

/// Output stages of one tile: RAW-detail filter, tonemap, encode,
/// dither, write. `rgba`/`coverage` cover the work window; only the
/// crop is written.
#[allow(clippy::too_many_arguments)]
pub(super) fn finish_tile_rgba8(
    params: &QualityRenderParams,
    out_mux: &std::sync::Mutex<QualityOutput<'_>>,
    gpu: Option<&GpuShared<'_, '_>>,
    rgba: &mut [f32],
    coverage: &[u8],
    win: TileWindow,
    raw_detail_radius: u32,
    filtered: Option<crate::color::ViewTransform>,
) -> Result<(), Error> {
    let TileWindow {
        work_w,
        work_h,
        crop_x,
        crop_y,
        x0,
        y0,
        tw,
        th,
    } = win;
    #[cfg(not(feature = "gpu"))]
    let _ = gpu;
    // Crop out the center tile and write. A window shared by several
    // tiles arrives filtered once, with the view still left to apply.
    let output_view = filtered.unwrap_or_else(|| {
        crate::color::local_contrast::apply(
            rgba,
            coverage,
            work_w,
            work_h,
            raw_detail_radius,
            params.view_transform,
        )
    });
    let crop_x = crop_x as usize;
    let crop_y = crop_y as usize;
    {
        let mut out = out_mux.lock().expect("tile output mutex poisoned");
        if out.is_wide() {
            out.write_wide_tile(
                params,
                output_view,
                rgba,
                work_w,
                crop_x,
                crop_y,
                x0,
                y0,
                tw,
                th,
            )?;
            return Ok(());
        }
    }
    let mut out_tile = vec![0u8; (tw as usize) * (th as usize) * 4];
    // Fused attempt (ADR-0029 v2, u8 path): one dispatch computes
    // tonemap -> threshold-table encode -> Bayer/round byte -> packed
    // RGBA8 (alpha from coverage) over the crop window, replacing the
    // separable tonemap dispatch + the per-pixel CPU encode loop + the
    // ordered-Bayer dither dispatch. With no tonemap and dither Off (the
    // default render) the
    // `tm_enabled=false` identity plus the table's Off row make this a
    // pure encode+quantize stage, byte-identical to the CPU encode loop.
    // The encode half is byte-exact by construction (inverse threshold
    // tables built from the CPU encoder; exhaustive-sweep gated), the
    // tonemap half carries the separable tonemap kernel's documented
    // bound. Err disables the fused path for the remainder of the render
    // and falls through to the unchanged separable stages below (which
    // keep their own per-stage telemetry and tile counting).
    #[cfg(feature = "gpu")]
    let fused_packed: Option<Vec<u32>> = if let Some(mut fused_guard) =
        lock_gpu(gpu).filter(|b| b.fused_applicable)
    {
        let mut gpu = Some(&mut *fused_guard);
        let tm_params = params
            .tonemap
            .as_ref()
            .map(|tm| tonemap_params_gpu(&tm.sanitized(), params.tonemap_mode));
        let attempt = gpu
            .as_mut()
            .and_then(|b| b.pixel.as_mut())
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
                            crop_x0: crop_x as u32,
                            crop_y0: crop_y as u32,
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
                    // (the encode loop below has no other stage to count
                    // it); the tonemap/dither slots only record why the
                    // fused path dropped out — their own tiles_cpu is
                    // counted by the separable path that actually covers
                    // their work below.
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
                if let Some(phase) = gpu.as_mut().and_then(|b| b.pixel.as_mut()) {
                    phase.fused = None;
                }
                None
            }
            None => None,
        }
    } else {
        None
    };
    #[cfg(not(feature = "gpu"))]
    let fused_packed: Option<Vec<u32>> = None;
    // Dithered path only: output-encoded f32 values for the tile, quantized
    // (with the requested dither) after the loop. Off keeps the historical
    // per-pixel round-to-nearest code path untouched (byte-identity gate).
    // The fused path produces the quantized bytes directly.
    let mut dither_tile_f32 =
        if params.dither == crate::dither::DitherMode::Off || fused_packed.is_some() {
            Vec::new()
        } else {
            vec![0.0f32; (tw as usize) * (th as usize) * 3]
        };
    // GPU tonemap attempt (u8 path): tonemap is a pure per-pixel function,
    // so running it over the whole work tile before the crop-out is
    // exactly the CPU's per-pixel call inside the loop; the returned RGB
    // feeds the unchanged encode/dither loop below. Built from
    // `sanitized()` params (sanitization stays CPU, like the CPU call).
    // Err falls back to the CPU call with a recorded reason and disables
    // the stage for the remainder of the render. Skipped on the tiles the
    // fused kernel covered (it tonemaps inline).
    #[cfg(feature = "gpu")]
    let tonemapped_rgba: Option<Vec<f32>> = if fused_packed.is_some() {
        None
    } else if let Some(tm) = &params.tonemap {
        let mut tm_guard = lock_gpu(gpu);
        let mut gpu = tm_guard.as_deref_mut();
        let gpu_attempt = gpu
            .as_mut()
            .and_then(|b| b.pixel.as_mut())
            .and_then(|phase| {
                phase.tonemap.as_ref().map(|runner| {
                    runner.apply(
                        rgba,
                        tonemap_params_gpu(&tm.sanitized(), params.tonemap_mode),
                    )
                })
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
                if let Some(phase) = gpu.as_mut().and_then(|b| b.pixel.as_mut()) {
                    phase.tonemap = None;
                }
                None
            }
            None => None,
        }
    } else {
        None
    };
    #[cfg(not(feature = "gpu"))]
    let tonemapped_rgba: Option<Vec<f32>> = None;
    if let Some(packed) = fused_packed {
        // The fused kernel produced the finished tile: unpack the packed
        // RGBA8 words straight into out_tile (arithmetic shifts, not a
        // byte-cast — same byte-order-safe convention as the dither
        // kernel's packed words; this replaces the whole per-pixel CPU
        // encode loop with one shift per byte).
        for (dst, &w) in out_tile
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(packed.iter())
        {
            dst[0] = (w & 0xFF) as u8;
            dst[1] = ((w >> 8) & 0xFF) as u8;
            dst[2] = ((w >> 16) & 0xFF) as u8;
            dst[3] = ((w >> 24) & 0xFF) as u8;
        }
    } else {
        for row in 0..th as usize {
            for col in 0..tw as usize {
                let sx = crop_x + col;
                let sy = crop_y + row;
                let sp = sy * (work_w as usize) + sx;
                let si = sp * 4;
                let rgb = if let Some(buf) = &tonemapped_rgba {
                    [buf[si], buf[si + 1], buf[si + 2]]
                } else {
                    let mut rgb = [rgba[si], rgba[si + 1], rgba[si + 2]];
                    if let Some(tm) = &params.tonemap {
                        rgb = crate::hdr::apply_tonemap_to_pixel_with_mode(
                            rgb,
                            tm,
                            params.tonemap_mode,
                        );
                    }
                    rgb
                };
                let di = (row * (tw as usize) + col) * 4;
                if dither_tile_f32.is_empty() {
                    let c = encode_rgb_to_u8(rgb, params.color_policy, output_view);
                    out_tile[di] = c[0];
                    out_tile[di + 1] = c[1];
                    out_tile[di + 2] = c[2];
                } else {
                    let e = encode_rgb_to_f32(rgb, params.color_policy, output_view);
                    let fi = (row * (tw as usize) + col) * 3;
                    dither_tile_f32[fi] = e[0];
                    dither_tile_f32[fi + 1] = e[1];
                    dither_tile_f32[fi + 2] = e[2];
                }
                // Transparent where no source contributes: the coverage
                // margin (outside the warped images) must not read as a dark
                // opaque band in viewers.
                out_tile[di + 3] = if coverage[sp] != 0 { 255 } else { 0 };
            }
        }
        if !dither_tile_f32.is_empty() {
            // GPU ordered-Bayer attempt (u8 path): byte-exact vs the CPU
            // quantizer (strict kernel gate); the packed-u32 output unpacks
            // straight into out_tile's RGB8 (alpha is written by the coverage
            // loop above and untouched here). Off never reaches this branch;
            // FloydSteinberg keeps the CPU (sequential serpentine error
            // diffusion is a CPU-stay by design). Err falls back to the CPU
            // call with a recorded reason and disables the stage.
            #[cfg(feature = "gpu")]
            let rgb8 = if params.dither == crate::dither::DitherMode::OrderedBayer8 {
                let gpu_packed = {
                    let mut dither_guard = lock_gpu(gpu);
                    let mut gpu = dither_guard.as_deref_mut();
                    let gpu_attempt =
                        gpu.as_mut()
                            .and_then(|b| b.pixel.as_mut())
                            .and_then(|phase| {
                                phase.dither.as_ref().map(|runner| {
                                    runner.quantize_tile(&dither_tile_f32, tw, th, x0, y0)
                                })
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
                                        d.fallback_reason =
                                            Some(format!("gpu dither tile failed: {msg}"));
                                    }
                                    d.tiles_cpu += 1;
                                }
                            }
                            if let Some(phase) = gpu.as_mut().and_then(|b| b.pixel.as_mut()) {
                                phase.dither = None;
                            }
                            None
                        }
                        None => None,
                    }
                };
                // CPU quantization runs with the GPU state released.
                gpu_packed.unwrap_or_else(|| {
                    crate::dither::quantize_rgb_f32_tile(
                        &dither_tile_f32,
                        tw,
                        th,
                        x0,
                        y0,
                        params.dither,
                    )
                })
            } else {
                // FloydSteinberg (the only non-Off mode left here): CPU-stays
                // by design — sequential serpentine error diffusion cannot
                // hold the byte goldens under any parallel reordering.
                crate::dither::quantize_rgb_f32_tile(
                    &dither_tile_f32,
                    tw,
                    th,
                    x0,
                    y0,
                    params.dither,
                )
            };
            #[cfg(not(feature = "gpu"))]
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
    }

    out_mux
        .lock()
        .expect("tile output mutex poisoned")
        .write_tile_rgba8(x0, y0, tw, th, &out_tile)
        .map_err(|e| Error::InvalidControlPoints {
            message: format!("tile write failed: {e}"),
        })?;
    Ok(())
}
