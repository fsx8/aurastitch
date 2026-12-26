//! One work tile: warp, blend, hole fill and patches.

use std::collections::BTreeMap;

use image::DynamicImage;

use crate::blend::BlendTileContext;
use crate::photometric::exposure::ImageGain;
use crate::render::MaskImage;
use crate::types::CameraPose;
use crate::Error;

#[cfg(feature = "gpu")]
use crate::{
    photometric::{clip::SampleGain, vignetting::apply_vignetting_correction},
    seam::DEFAULT_TRANSITION_RADIUS_PX,
};

use super::context::TileLoopCtx;
use super::detail_pass::store_composed_tile;
use super::gpu_stages::*;
use super::gradient_pass::{gradient_ownership_fallback, GradientTileShared};
use super::output::{finish_tile_rgba8, QualityOutput, TileWindow};
use super::params::{BlendMode, QualityRenderParams};
use super::tiling::RenderTileId;
use super::warp::warp_rect_cpu;
use super::warp_cache::WarpBlockCache;
#[cfg(feature = "gpu")]
use super::{
    diagnostics::GpuWarpParityDiagnostics,
    params::{MaskBehavior, SeamEnable},
    sample_weight::{
        mask_adjusted_weight, mask_weights_or_zero, seam_weight_for_output_pixel_shared,
    },
};

/// Whether the capture-pass blend corrects source highlight exposure before
/// blending (`capture_highlight_offsets` + `capture_highlight_boost`).
pub(super) fn capture_highlight_boost_enabled(
    blend: BlendMode,
    params: &QualityRenderParams,
) -> bool {
    blend == BlendMode::MultibandShadowLimit && !params.exposure_fusion
}

/// Raise the highlights of each source with a source-wide exposure offset
/// (from `capture_highlight_offsets`) before the blend. A darker capture
/// pass then shows its smooth sky at the level of the brighter passes it
/// meets, so their seams carry no exposure step, while its shadows and dark
/// silhouettes keep their own exposure (the boost fades in from luma 0.14).
///
/// 2026-12-10: replaces the per-tile bright handoff (`correct`: sky fits,
/// silhouette evidence and highlight-confidence fields over a 448 px work
/// tile halo, ~18 s of VV-015's 27 s render). Applied per source sample, it
/// needs no tile context and its output does not depend on the tiling.
pub(super) fn capture_highlight_boost(
    tiles: &mut [Vec<f32>],
    validity: &[Vec<u8>],
    offsets: &[f32],
) {
    for ((tile, valid), &offset) in tiles.iter_mut().zip(validity).zip(offsets) {
        if offset <= 0.0 {
            continue;
        }
        for (rgb, &present) in tile.as_chunks_mut::<3>().0.iter_mut().zip(valid) {
            if present != 0 {
                crate::blend::bright_handoff::apply_highlight_offset(rgb, offset);
            }
        }
    }
}

pub(super) fn capture_highlight_offsets(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    dims: &[(u32, u32)],
    masks: &BTreeMap<u32, MaskImage>,
    gains: &[ImageGain],
    params: &QualityRenderParams,
) -> Result<Vec<f32>, Error> {
    // Use the same angular grid regardless of crop, output resolution,
    // preview patch or tile schedule.
    let Some(editor) = crate::panorama::spherical_analysis_editor(cameras, dims) else {
        return Ok(Vec::new());
    };
    let (w, h) = editor.output_size();
    let analysis = crate::deghost::DeghostParams {
        enabled: true,
        ghost_res: 760.0 / w.max(h).max(1) as f32,
        ..crate::deghost::DeghostParams::default()
    };
    let maps = crate::deghost::gather_deghost_lumas_with_decode(
        images,
        cameras,
        &editor,
        masks,
        gains,
        params.localwarp.as_ref(),
        &analysis,
        &params.viewpoint_plane_axis,
        params.color_policy.input_decode,
    )?;
    Ok(maps
        .as_ref()
        .map(crate::blend::bright_handoff::highlight_exposure_offsets)
        .unwrap_or_default())
}

/// The warp kernel's effective hardware bilinear position, in CPU-reference
/// texel coordinates. Since the center-sampling convention fix
/// (`warp_sample.wgsl` feeds the sampler `uv = (sx + 0.5)/dim`; ADR-0026
/// residual removed 2026-10-13), WebGPU linear filtering samples texel-space
/// position `uv·dim − 0.5 = sx` — exactly the CPU reference convention
/// (`render::warp::sample_bilinear_rgba8`, texel i centered at i), so this is
/// the identity. The kernel's bounds cull (`sx ∈ [0, dim−1]`, matching the
/// CPU) means clamp-to-edge is never engaged; the clamps below are kept as an
/// explicit no-op restatement of that equivalence so the runtime parity gate
/// continues to compare lens math (projection, culls, gain, decode) at the
/// position the kernel actually samples. Tolerances (2e-3/5e-4) are retained
/// as a safety net; with conventions matched the measured residual is
/// f32-arithmetic noise, far below them.
#[cfg(feature = "gpu")]
pub(super) fn gpu_kernel_bilinear_pos(sx: f64, sy: f64, img_w: u32, img_h: u32) -> (f64, f64) {
    let wf = img_w.max(2) as f64;
    let hf = img_h.max(2) as f64;
    let qx = sx.clamp(0.0, wf - 1.0);
    let qy = sy.clamp(0.0, hf - 1.0);
    (qx, qy)
}

// ---- One work tile, extracted verbatim from the historical single-
// threaded loop (2026-12-03 render-speed work) ----
//
// Every per-tile input is immutable (schedule chunk, seam map + its
// precomputed weight memo, weight/blend/tonemap configuration, sources),
// so a tile's OUTPUT bytes never depend on which tiles ran before it or
// on which worker ran it. The pieces that historically made the loop
// order-sensitive are pinned to the sequential path or made shared:
//   * the GPU stages keep their per-render fallback / parity-gate /
//     telemetry state through `GpuTileBundle` — `None` (the parallel
//     driver) can never reach them because parallel tiles only run when
//     every GPU stage is inactive;
//   * progress, cancel, tile-filter and the tile ORDER belong to the
//     drivers below;
//   * the tiled output, the gradient-seam staging and the hole-area
//     recorder are shared behind mutexes whose critical sections are
//     short disjoint-rectangle copies (or atomic counters), so lock
//     order cannot influence any bytes.
// Returns `Ok(used_gpu)` (always `false` without the `gpu` feature or on
// the parallel driver).
#[allow(clippy::too_many_arguments)]
pub(super) fn render_tile_rgba8(
    ctx: &TileLoopCtx<'_>,
    out_mux: &std::sync::Mutex<QualityOutput<'_>>,
    gradient: Option<&std::sync::Mutex<GradientTileShared<'_>>>,
    hole_recorder: Option<&std::sync::Mutex<&mut crate::fill::area::HoleAreaStaging>>,
    #[cfg(feature = "gpu")] gpu_shared: Option<&GpuShared<'_, '_>>,
    #[cfg(not(feature = "gpu"))] gpu: Option<&GpuTileBundle>,
    tid: RenderTileId,
    chunk: &crate::render::RenderChunk,
    warp_cache: Option<&WarpBlockCache>,
) -> Result<bool, Error> {
    let TileLoopCtx {
        params,
        editor,
        masks,
        cameras,
        rots,
        dims,
        gains,
        sources,
        vignetting,
        seam,
        seam_memo,
        blend_priority_factors,
        effective_seam,
        effective_blend,
        gradient_post,
        n,
        out_w,
        out_h,
        tiles_x,
        feather_radius,
        auto_feather,
        auto_end,
        highlight_offsets,
        raw_detail_radius,
        detail_store,
        default_axis,
        depth_hints,
        parallax_px,
        hole_area,
        blender,
        external_layers_ref,
        ..
    } = *ctx;
    let hole_area_eligible = |x: u32, y: u32| match hole_area {
        crate::fill::area::HoleAreaSource::Staged(s) => s.area_eligible(x, y),
        _ => true,
    };
    #[cfg(not(feature = "gpu"))]
    let _ = gpu;
    #[cfg(not(feature = "gpu"))]
    let _ = feather_radius;
    // Only the GPU warp reads these here; the CPU warp takes them from
    // `ctx` in `warp_rect_cpu`.
    #[cfg(not(feature = "gpu"))]
    let _ = (
        masks,
        rots,
        dims,
        seam,
        seam_memo,
        blend_priority_factors,
        effective_seam,
        out_w,
        out_h,
        default_axis,
        depth_hints,
        parallax_px,
    );
    let x0 = chunk.tile_x0;
    let y0 = chunk.tile_y0;
    let tw = chunk.tile_w;
    let th = chunk.tile_h;

    let work_x0 = chunk.work_x0;
    let work_y0 = chunk.work_y0;
    let work_w = chunk.work_w;
    let work_h = chunk.work_h;

    let mut image_tiles_rgb: Vec<Vec<f32>> = (0..n)
        .map(|_| vec![0.0f32; (work_w as usize) * (work_h as usize) * 3])
        .collect();
    let mut weight_tiles: Vec<Vec<f32>> = (0..n)
        .map(|_| vec![0.0f32; (work_w as usize) * (work_h as usize)])
        .collect();
    // Coverage convention (blend::mod docs): per-image "sample present"
    // masks — 1 where the plate holds a real sample — consumed by the
    // blenders (feather-softening clip) and the fusion score (contrast
    // blur validity).
    let mut validity_tiles: Vec<Vec<u8>> = (0..n)
        .map(|_| vec![0u8; (work_w as usize) * (work_h as usize)])
        .collect();
    let mut coverage: Vec<u8> = vec![0u8; (work_w as usize) * (work_h as usize)];
    // Gradient-seam ownership-fallback buffers (gradient_post only):
    // per-image "valid sample available" marks for donor promotion, and
    // the per-pixel actual-source map the staging carries into the
    // corrector solve.
    let mut donor_valid: Vec<Vec<u8>> = if gradient_post {
        (0..n)
            .map(|_| vec![0u8; (work_w as usize) * (work_h as usize)])
            .collect()
    } else {
        Vec::new()
    };
    let mut staged_owner: Vec<u16> =
        vec![crate::blend::gradient::NONE; (work_w as usize) * (work_h as usize)];

    #[cfg(feature = "gpu")]
    let mut used_gpu = false;
    #[cfg(not(feature = "gpu"))]
    let used_gpu = false;
    #[cfg(feature = "gpu")]
    let mut warp_guard = lock_gpu(gpu_shared).filter(|b| b.warp.is_some());
    #[cfg(feature = "gpu")]
    if let Some(gpu) = warp_guard.as_deref_mut() {
        let res: anyhow::Result<()> = (|| {
            let gpu_ctx = gpu
                .warp
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("gpu warp ctx missing"))?;
            let pre = gpu
                .precomp
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("gpu warp precomp missing"))?;

            let max_rows = if gpu.max_dispatch_pixels == u32::MAX {
                work_h
            } else {
                (gpu.max_dispatch_pixels / work_w).max(1).min(work_h)
            };

            for i in 0..n {
                let (img_w, img_h) = dims[i];
                let (mask_w, mask_h, mask_u8) = &gpu.masks_u8[i];
                let (v_b, v_rmax, v_strength, v_terms) = pre.vig[i];

                #[allow(unused_assignments)]
                let mut tmp_input: Option<aurastitch_gpu::warp::WarpInput> = None;
                let input: &aurastitch_gpu::warp::WarpInput =
                    if let Some(cached) = gpu.cached_inputs.as_ref() {
                        &cached[i]
                    } else {
                        tmp_input = Some(gpu_ctx.sampler.upload_rgba8_with_mask(
                            img_w,
                            img_h,
                            gpu.rgba.as_ref().expect("gpu rgba inputs")[i].as_raw(),
                            pre.input_decode,
                            *mask_w,
                            *mask_h,
                            mask_u8.as_slice(),
                        )?);
                        tmp_input.as_ref().unwrap()
                    };

                let mut y_off = 0u32;
                while y_off < work_h {
                    let band_h = (work_h - y_off).min(max_rows);
                    let band_y0 = work_y0 + y_off;
                    let tile_rgba = gpu_ctx.sampler.sample_tile_spherical_from_cached(
                        input,
                        out_w,
                        out_h,
                        work_x0,
                        band_y0,
                        work_w,
                        band_h,
                        pre.r_cw[i],
                        pre.lens[i],
                        pre.gain[i].gain,
                        pre.gain[i].white,
                        v_b,
                        v_rmax,
                        v_strength,
                        v_terms,
                        pre.use_feather,
                    )?;

                    for (p_band, tile_px) in tile_rgba.iter().enumerate() {
                        let mut w = tile_px[3];
                        if w <= 0.0 {
                            continue;
                        }
                        let wx = (p_band as u32) % work_w;
                        let wy = (p_band as u32) / work_w;
                        let p = ((y_off + wy) as usize) * (work_w as usize) + (wx as usize);

                        if effective_seam == SeamEnable::On && seam.is_some() {
                            let ox = work_x0 + wx;
                            let oy = band_y0 + wy;
                            let seam_weight = seam_weight_for_output_pixel_shared(
                                effective_seam,
                                seam,
                                i as u16,
                                ox,
                                oy,
                                seam_memo,
                                u32::from(!gradient_post) * DEFAULT_TRANSITION_RADIUS_PX,
                            );
                            w *= seam_weight;
                        } else if let Some(factors) = blend_priority_factors.as_ref() {
                            // Blend Priority (seam finding is
                            // off here: the GPU warp alpha is the feather
                            // crossfade weight). Must match the parity
                            // reference below.
                            w *= factors[i];
                        }
                        // Coverage convention (blend::mod docs): every
                        // sampled pixel is stored, also at zero blend
                        // weight (the tile alpha above is the sampler's
                        // own validity mark — fully-masked pixels never
                        // reach this point, and the kernel folds
                        // the source alpha (thresholded at
                        // ALPHA_MIN_COVERAGE) into it, so transparent
                        // source pixels never reach it either). Zero-weight
                        // samples are kept as pyramid content / gradient
                        // donors with an exact zero blend weight;
                        // `coverage` (a weighted contributor exists) is
                        // unchanged.

                        let bi = p * 3;
                        image_tiles_rgb[i][bi] = tile_rgba[p_band][0];
                        image_tiles_rgb[i][bi + 1] = tile_rgba[p_band][1];
                        image_tiles_rgb[i][bi + 2] = tile_rgba[p_band][2];
                        if w <= 1e-6 {
                            // Zero-weight sample: keep it, force the blend
                            // weight to exact zero.
                            weight_tiles[i][p] = 0.0;
                            validity_tiles[i][p] = 1;
                        } else {
                            weight_tiles[i][p] = w;
                            validity_tiles[i][p] = 1;
                            coverage[p] = 1;
                        }
                        if gradient_post {
                            donor_valid[i][p] = 1;
                            coverage[p] = 1;
                        }
                    }
                    y_off += band_h;
                }
            }

            let parity_env = std::env::var("AURASTITCH_GPU_PARITY").ok();
            let parity_cfg_on =
                parity_env.as_deref() != Some("0") && parity_env.as_deref() != Some("off");
            let parity_enabled = !*gpu.parity_checked && parity_cfg_on;
            if !*gpu.parity_checked && !parity_cfg_on {
                if let Some(diag) = gpu.diag.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        if g.parity.is_none() {
                            g.parity = Some(GpuWarpParityDiagnostics {
                                enabled: false,
                                checked: false,
                                tripped: false,
                                samples: 0,
                                max_abs: 0.0,
                                mean_abs: 0.0,
                                tolerance_max_abs: 2e-3,
                                tolerance_mean_abs: 5e-4,
                                rgb_alpha_edge_skips: 0,
                            });
                        }
                    }
                }
            }
            if parity_enabled {
                let samples = 16usize;
                let mut pts: Vec<(u32, u32)> = Vec::with_capacity(samples);
                let mut seed: u64 = (work_w as u64) << 32 | (work_h as u64);
                for _ in 0..samples {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let x = (seed as u32) % work_w;
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let y = (seed as u32) % work_h;
                    pts.push((x, y));
                }

                let mut max_abs = 0.0f32;
                let mut sum_abs = 0.0f64;
                let mut count = 0u64;

                for i in 0..n {
                    let (img_w, img_h) = dims[i];
                    for (wx, wy) in pts.iter().copied() {
                        let ox = work_x0 + wx;
                        let oy = work_y0 + wy;
                        let p = (wy as usize) * (work_w as usize) + (wx as usize);

                        let seam_weight = seam_weight_for_output_pixel_shared(
                            effective_seam,
                            seam,
                            i as u16,
                            ox,
                            oy,
                            seam_memo,
                            u32::from(!gradient_post) * DEFAULT_TRANSITION_RADIUS_PX,
                        );
                        if effective_seam == SeamEnable::On && seam.is_some() && seam_weight <= 1e-6
                        {
                            let w_g = weight_tiles[i][p];
                            max_abs = max_abs.max(w_g.abs());
                            sum_abs += (w_g as f64).abs();
                            count += 1;
                            continue;
                        }

                        let wdir = crate::render::world_direction_for_output(
                            editor.projection,
                            out_w,
                            out_h,
                            ox,
                            oy,
                        );
                        let plane_axis = crate::parallax::axis_for_output_pixel(
                            parallax_px,
                            default_axis,
                            ox,
                            oy,
                            out_w,
                            out_h,
                            depth_hints,
                        );
                        let Some((sx, sy)) = crate::render::project_world_dir_to_pixel(
                            &rots[i],
                            &cameras[i],
                            img_w,
                            img_h,
                            wdir,
                            plane_axis.as_str(),
                        ) else {
                            let w_g = weight_tiles[i][p];
                            max_abs = max_abs.max(w_g.abs());
                            sum_abs += (w_g as f64).abs();
                            count += 1;
                            continue;
                        };

                        let (exclude, include) =
                            mask_weights_or_zero(masks, i, img_w, img_h, sx, sy)?;
                        if params.mask_behavior == MaskBehavior::Transparent && exclude >= 0.999 {
                            let w_g = weight_tiles[i][p];
                            max_abs = max_abs.max(w_g.abs());
                            sum_abs += (w_g as f64).abs();
                            count += 1;
                            continue;
                        }

                        let mut w_ref = if effective_seam == SeamEnable::Off || seam.is_none() {
                            let mut wf = crate::render::feather_weight(img_w, img_h, sx, sy) as f32;
                            // Blend Priority parity: must match the GPU
                            // band loop's feather-branch multiply above.
                            if let Some(factors) = blend_priority_factors.as_ref() {
                                wf *= factors[i];
                            }
                            wf
                        } else {
                            seam_weight
                        };
                        // Red excludes, green prefers (red wins when both
                        // are set) -- must match mask_adjusted_weight.
                        w_ref = mask_adjusted_weight(w_ref, exclude, include, params.mask_behavior);
                        if w_ref <= 1e-6 {
                            w_ref = 0.0;
                        }

                        // Compare at the kernel's effective hardware
                        // bilinear position (see `gpu_kernel_bilinear_pos`):
                        // since the center-sampling convention fix this is
                        // the CPU position itself; parity judges the lens
                        // math plus f32 arithmetic noise. The kernel
                        // folds the sampled source alpha (thresholded at
                        // ALPHA_MIN_COVERAGE) into its output alpha, so the
                        // reference folds the same sampled alpha into both
                        // the weight and the kernel's sampling mark.
                        let (qx, qy) = gpu_kernel_bilinear_pos(sx, sy, img_w, img_h);
                        let (rgb_s, a_s) = sources[i].sample_bilinear_linear_rgba(
                            qx,
                            qy,
                            params.color_policy.input_decode,
                        );
                        let a_ref = if crate::sample::alpha_is_coverage(a_s) {
                            a_s
                        } else {
                            0.0f32
                        };
                        w_ref *= a_ref;

                        // The kernel samples (and the coverage convention
                        // stores) whenever the KERNEL's own output alpha is
                        // positive — feather × (transparent-mode) mask ×
                        // source alpha when the seam is off, mask × source
                        // alpha when it is on — independently of the blend
                        // weight. The reference compares the real sample at
                        // those pixels too.
                        let kernel_alpha = if effective_seam == SeamEnable::On && seam.is_some() {
                            if params.mask_behavior == MaskBehavior::Transparent {
                                (1.0 - exclude) as f32
                            } else {
                                1.0f32
                            }
                        } else {
                            crate::render::feather_weight(img_w, img_h, sx, sy) as f32
                                * if params.mask_behavior == MaskBehavior::Transparent {
                                    (1.0 - exclude) as f32
                                } else {
                                    1.0f32
                                }
                        } * a_ref;
                        let rgb_ref = if kernel_alpha > 0.0 {
                            let mut rgb = rgb_s;
                            if let Some(vignette_res) = vignetting {
                                if let Some(vig_params) = vignette_res.vignetting_for_image(i) {
                                    let r_norm =
                                        crate::photometric::vignetting::radius_norm_for_pixel(
                                            &cameras[i],
                                            img_w,
                                            img_h,
                                            sx,
                                            sy,
                                        );
                                    rgb = apply_vignetting_correction(rgb, vig_params, r_norm);
                                }
                            }
                            rgb = SampleGain::new(gains, i, sources[i].clips_at_white())
                                .apply(rgb_s, rgb);
                            rgb
                        } else {
                            [0.0f32, 0.0, 0.0]
                        };

                        let w_g = weight_tiles[i][p];
                        let bi = p * 3;
                        let rgb_g = [
                            image_tiles_rgb[i][bi],
                            image_tiles_rgb[i][bi + 1],
                            image_tiles_rgb[i][bi + 2],
                        ];

                        let diffs = [
                            (w_g - w_ref).abs(),
                            (rgb_g[0] - rgb_ref[0]).abs(),
                            (rgb_g[1] - rgb_ref[1]).abs(),
                            (rgb_g[2] - rgb_ref[2]).abs(),
                        ];
                        for d in diffs {
                            max_abs = max_abs.max(d);
                            sum_abs += d as f64;
                            count += 1;
                        }
                    }
                }

                let mean_abs = if count == 0 {
                    0.0
                } else {
                    sum_abs / count as f64
                };
                let tol_max_abs: f32 = 2e-3;
                let tol_mean_abs: f64 = 5e-4;
                let tripped = max_abs > tol_max_abs || mean_abs > tol_mean_abs;

                if let Some(diag) = gpu.diag.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.parity = Some(GpuWarpParityDiagnostics {
                            enabled: true,
                            checked: true,
                            tripped,
                            samples: samples as u32,
                            max_abs,
                            mean_abs,
                            tolerance_max_abs: tol_max_abs,
                            tolerance_mean_abs: tol_mean_abs,
                            rgb_alpha_edge_skips: 0,
                        });
                    }
                }

                if tripped {
                    anyhow::bail!(
                        "gpu warp parity gate failed: max_abs={max_abs} mean_abs={mean_abs}"
                    );
                }
                *gpu.parity_checked = true;
            }

            Ok(())
        })();

        match res {
            Ok(()) => {
                used_gpu = true;
            }
            Err(e) => {
                gpu.failed = true;
                let msg = format!("{e:#}");
                if msg.contains("gpu warp parity gate failed") {
                    tracing::warn!(
                        "gpu warp parity gate tripped; disabling GPU for remainder of render"
                    );
                    *gpu.warp = None;
                    *gpu.cached_inputs = None;
                    *gpu.precomp = None;
                    if let Some(diag) = gpu.diag.as_deref_mut() {
                        if let Some(g) = diag.gpu_warp.as_mut() {
                            g.fallback_reason =
                                Some("gpu warp disabled: parity gate tripped".to_string());
                        }
                    }
                }
                tracing::warn!("gpu warp tile failed; falling back to CPU: {msg}");

                // IMPORTANT: the GPU path writes into the same per-tile buffers that the
                // CPU path uses. If the GPU attempt partially populated these buffers
                // before failing, we must clear them to avoid blending stale/incorrect
                // values after we fall back to CPU.
                for t in image_tiles_rgb.iter_mut() {
                    t.fill(0.0);
                }
                for t in weight_tiles.iter_mut() {
                    t.fill(0.0);
                }
                coverage.fill(0);
                // Gradient donors too: the GPU loop marks donor_valid for
                // every sample it staged, and the ownership fallback
                // trusts those marks — stale marks after a fallback would
                // promote donors whose RGB was just zeroed above.
                for t in donor_valid.iter_mut() {
                    t.fill(0);
                }
            }
        }
    }
    #[cfg(feature = "gpu")]
    drop(warp_guard);

    if !used_gpu {
        match warp_cache {
            Some(cache) => cache.fill(
                ctx,
                (work_x0, work_y0, work_w, work_h),
                &mut image_tiles_rgb,
                &mut weight_tiles,
                &mut validity_tiles,
                &mut coverage,
                &mut donor_valid,
            )?,
            None => warp_rect_cpu(
                ctx,
                (work_x0, work_y0, work_w, work_h),
                &mut image_tiles_rgb,
                &mut weight_tiles,
                &mut validity_tiles,
                &mut coverage,
                &mut donor_valid,
                true,
            )?,
        }
    }

    // Hole-area analysis pass (fill/area.rs): the per-tile coverage is
    // final right after sampling (blending does not touch it), so the
    // analysis records this tile's CENTER-crop hole bits here and
    // commits nothing — the blend/tonemap/encode/write tail is skipped.
    // Center crops of the chunk schedule tile the canvas exactly, so
    // the staging is schedule-independent by construction.
    if let Some(rec) = hole_recorder {
        rec.lock()
            .expect("hole-area recorder mutex poisoned")
            .record_tile_center(chunk, work_w, &coverage);
        // The warp stage already ran above; keep reporting that it ran
        // on the GPU (the sequential driver folds this into
        // `gpu_warp.used`), exactly as the pre-extraction loop did.
        return Ok(used_gpu);
    }

    // Gradient-seam ownership fallback: repair pixels whose every
    // weighted contributor missed (the pure hard cut leaves them with no
    // sample at all — exactly the pixels the multiband 8px crossfade used
    // to mask) by promoting the lowest-index image holding a valid
    // sample, and build the per-pixel actual-source map the staging
    // carries into the corrector solve. Weighted pixels are untouched:
    // where the owner covers, the blend inputs are byte-identical to the
    // pre-fallback composite.
    if gradient_post {
        staged_owner = gradient_ownership_fallback(
            &mut weight_tiles,
            &donor_valid,
            (work_w as usize) * (work_h as usize),
        );
    }

    let score_tiles = if params.exposure_fusion && params.exposure_fusion_single {
        // Fusion-single (`exposurefusesinglebrackets`): collapse
        // each image's 0/-1/+1 EV variants into one blend input — fused
        // colors go back into the image tiles, the summed normalized
        // variant score becomes the score tile. The variants inherit the
        // parent's (already seam-weighted) weight tile, so seams and
        // ownership are untouched; only the fusion weighting/compositing
        // inside each image's own footprint sees them.
        Some(crate::blend::score::fusion_single_fuse_tiles_and_validity(
            &mut image_tiles_rgb,
            &weight_tiles,
            Some(&validity_tiles),
            work_w,
            work_h,
            params.fusion_score_params(),
        ))
    } else {
        params.exposure_fusion.then(|| {
            crate::blend::score::fusion_score_tiles_with_params_and_validity(
                &image_tiles_rgb,
                &weight_tiles,
                work_w,
                work_h,
                params.fusion_score_params(),
                Some(&validity_tiles),
            )
        })
    };
    // Default fusion recipe: the fusion runs in gamma
    // (code) space, so the tiles are sRGB-encoded in place BEFORE the
    // blend (scores above were computed from the linear tiles — the
    // recipe's score encodes internally). Paired with the code-space
    // post-step below. Only this recipe's renders encode; `ExposureWeighted` tiles
    // are untouched. The GPU blend path consumes the SAME encoded tiles
    // and CPU-computed scores (the kernels are domain-agnostic weighted
    // averages).
    let fusion_code_space = params.exposure_fusion
        && params.exposure_fusion_algorithm == crate::blend::score::FusionAlgorithm::Default;
    if fusion_code_space {
        crate::blend::score::fusion_tiles_linear_to_code_space(&mut image_tiles_rgb);
    }
    if !highlight_offsets.is_empty() {
        capture_highlight_boost(&mut image_tiles_rgb, &validity_tiles, highlight_offsets);
    }
    crate::blend::soften_low_texture_seams(
        &image_tiles_rgb,
        &mut weight_tiles,
        &validity_tiles,
        work_w,
        work_h,
        auto_feather,
        auto_end.saturating_sub(work_y0),
    );
    let blend_ctx = BlendTileContext {
        tile_w: work_w,
        tile_h: work_h,
        image_tiles_rgb: &image_tiles_rgb,
        weight_tiles: &weight_tiles,
        score_tiles: score_tiles.as_deref(),
        validity_tiles: Some(&validity_tiles),
    };

    // GPU multiband blend attempt. Any failure (device loss, capacity
    // mismatch, dispatch error) records its reason and falls back to the
    // CPU blender for this tile AND the rest of the render (the CPU
    // blender is the reference and the fallback; --gpu off never enters
    // this branch because gpu_blend_supported requires params.gpu).
    #[cfg(feature = "gpu")]
    let mut blended = {
        let mut gpu_rgb: Option<Vec<f32>> = None;
        let mut gpu_guard = lock_gpu(gpu_shared);
        if let Some(b) = gpu_guard.as_deref_mut() {
            if let Some(phase) = b.blend.as_mut() {
                // The RAW weights go to the device for the feather-radius
                // softening; the score tiles (present for every fusion
                // render — the default recipe's pinned-port fusion kernels
                // consume them for the alpha) are uploaded alongside. Blend
                // order matches the CPU exactly: scores from RAW weights,
                // blending on SOFTENED weights. The fused tiles are already
                // sRGB-encoded for the default recipe (`fusion_code_space`
                // above) — the GPU operator runs in code space like the CPU
                // one, and the post-blend gain + decode below is unchanged.
                let inputs = aurastitch_gpu::blend::PreparedTileInputs {
                    tile_w: work_w,
                    tile_h: work_h,
                    image_tiles_rgb: &image_tiles_rgb,
                    weight_tiles: &weight_tiles,
                    score_tiles: score_tiles.as_deref(),
                    validity_tiles: Some(&validity_tiles),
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
                                    b.fallback_reason =
                                        Some(format!("gpu blend tile failed: {msg}"));
                                }
                            }
                        }
                        // Disable for the remainder of the render (mirrors the
                        // warp stage's disable-on-failure behavior).
                        *b.blend = None;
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
        match gpu_rgb {
            Some(rgb) => {
                let mut rgba = Vec::with_capacity(rgb.len() / 3 * 4);
                for px in rgb.as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 1.0]);
                }
                crate::blend::TileRGBA {
                    w: work_w,
                    h: work_h,
                    rgba,
                    image_index: None,
                }
            }
            None => blender.blend_tile(&blend_ctx)?,
        }
    };
    #[cfg(not(feature = "gpu"))]
    let mut blended = blender.blend_tile(&blend_ctx)?;

    if effective_blend == BlendMode::MultibandShadowLimit && !params.exposure_fusion {
        crate::blend::limit_blend_shadow_undershoot(
            &mut blended.rgba,
            &image_tiles_rgb,
            &validity_tiles,
            &coverage,
        );
    }

    // Output gain of the `ExposureWeighted` arm: its fused result carries a
    // 0.730 linear-light gain, applied here — the earliest shared point
    // where the fused tile exists as a whole (before hole
    // fill/patches/tonemap/encode). Only this arm's renders are scaled; the
    // default recipe's gain is the code-space constant below. RGB channels
    // only: alpha is coverage, not fused content.
    if params.exposure_fusion
        && params.exposure_fusion_algorithm
            == crate::blend::score::FusionAlgorithm::ExposureWeighted
    {
        for px in blended.rgba.as_chunks_mut::<4>().0 {
            px[0] *= crate::blend::score::EXPOSURE_WEIGHT_GAIN as f32;
            px[1] *= crate::blend::score::EXPOSURE_WEIGHT_GAIN as f32;
            px[2] *= crate::blend::score::EXPOSURE_WEIGHT_GAIN as f32;
        }
    }

    // Default fusion recipe post-step: the blended
    // result left the blender in gamma (code) space; fold the recipe's
    // 0.925 code-space gain in and decode back to linear here — the
    // earliest shared point where the fused tile exists as a whole (the
    // same site as the `ExposureWeighted` gain above). Only this recipe's renders
    // pass through it. RGB channels only: alpha is coverage, not fused
    // content.
    if fusion_code_space {
        crate::blend::score::fusion_output_code_space_to_linear(&mut blended.rgba);
    }

    // CPU-stays (GPU wiring note, 2026-10-13): the tested GPU fill kernel
    // (`aurastitch_gpu::render_kernels::fill_diffuse`) is near-exact but
    // NOT byte-exact vs this CPU reference (f32 neighbor sums vs the CPU's
    // f64; measured ≤1.2e-7 linear). The u8 path absorbs that residual in
    // the byte encode; these wide-precision inners keep byte-exact
    // contracts (the rgb16 GPU gate asserts EXACT), so the diffusion here
    // stays CPU this pass.
    if params.hole_fill.mode != crate::fill::HoleFillMode::Off
        && params.hole_fill.max_area != 0
        && coverage.contains(&0)
    {
        // Eligibility is per PIXEL and schedule-independent: a hole pixel
        // fills iff a valid (non-hole) pixel lies within the fill reach of
        // it — exactly the region the Jacobi diffusion can influence — AND
        // its global connected hole component's pixel area is within
        // `hole_fill.max_area` (`HoleAreaSource::Staged`; region-limited
        // preview renders run reach-only, a documented preview divergence).
        // The reach equals the iteration count and the halo is `max(128,
        // iterations)`, so the reach ball of every CENTER-crop pixel lies
        // fully inside the work tile and every tile commits the same
        // decision for the same pixel. The historical per-tile count could
        // disagree across a tile boundary inside one connected hole (one
        // side filled, the other stayed) — an alpha seam aligned to the
        // tile grid. Halo holes still diffuse (they are cropped; filling
        // them only improves neighboring tiles' boundary conditions), but
        // only reachable, area-eligible pixels commit.
        let reach = crate::fill::fill_reach_for_iterations(params.hole_fill.iterations);
        let cx0 = (chunk.tile_x0 - chunk.work_x0) as usize;
        let cy0 = (chunk.tile_y0 - chunk.work_y0) as usize;
        let cw = blended.w as usize;
        let mut is_hole = vec![0u8; coverage.len()];
        for (dst, src) in is_hole.iter_mut().zip(coverage.iter()) {
            *dst = if *src == 0 { 1 } else { 0 };
        }
        let mut reachable = vec![0u8; coverage.len()];
        crate::fill::reachable_hole_mask(blended.w, blended.h, &is_hole, reach, &mut reachable);
        let fillable = (0..chunk.tile_h as usize).any(|row| {
            let base = (cy0 + row) * cw + cx0;
            (0..chunk.tile_w as usize).any(|col| {
                reachable[base + col] == 1
                    && hole_area_eligible(chunk.tile_x0 + col as u32, chunk.tile_y0 + row as u32)
            })
        });
        if fillable {
            // GPU fill attempt (u8 path): the kernel mirrors
            // `fill::diffuse_fill_rgba` op-for-op (Jacobi ping-pong,
            // near-exact ≤1.2e-7 measured) and returns a fresh RGBA f32
            // buffer that replaces `blended.rgba`. Any Err records its
            // reason, counts this tile as CPU fallback, and disables the
            // stage for the remainder of the render — the CPU call below
            // stays the reference and the fallback.
            #[cfg(feature = "gpu")]
            let filled_on_gpu = if let Some(b) = lock_gpu(gpu_shared).as_deref_mut() {
                if let Some(phase) = b.pixel.as_mut() {
                    match phase.fill.as_ref() {
                        Some(runner) => {
                            match runner.run(
                                blended.w,
                                blended.h,
                                &blended.rgba,
                                &is_hole,
                                params.hole_fill.iterations,
                            ) {
                                Ok(out) => {
                                    blended.rgba = out;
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
                            }
                        }
                        None => false,
                    }
                } else {
                    false
                }
            } else {
                false
            };
            #[cfg(not(feature = "gpu"))]
            let filled_on_gpu = false;
            if !filled_on_gpu {
                crate::fill::diffuse_fill_rgba(
                    blended.w,
                    blended.h,
                    &mut blended.rgba,
                    &is_hole,
                    params.hole_fill.iterations,
                );
            }
            // Diffused pixels are real content now; without this the
            // alpha pass below would punch holes exactly where the
            // fill just repaired them. Only reachable, area-eligible
            // pixels commit: what the diffusion cannot influence — or
            // what belongs to an over-limit connected component — stays
            // unfilled instead of committing a near-black patch (the
            // schedule-independent eligibility contract above).
            for (idx, ((c, h), r)) in coverage
                .iter_mut()
                .zip(is_hole.iter())
                .zip(reachable.iter())
                .enumerate()
            {
                if *h == 1
                    && *r == 1
                    && hole_area_eligible(
                        chunk.work_x0 + (idx % cw) as u32,
                        chunk.work_y0 + (idx / cw) as u32,
                    )
                {
                    *c = 1;
                }
            }
        }
    }

    // Apply patches after blending and hole fill.
    if !params.patches.is_empty() {
        let patch_ctx = crate::patch::PatchContext {
            images: sources,
            cameras,
            localwarp: params.localwarp.as_ref(),
            editor,
            color_policy: params.color_policy,
            vignetting,
            gains,
            plane_axis: &params.viewpoint_plane_axis,
            external_layers: external_layers_ref,
        };
        crate::patch::apply_patches_to_tile(
            &patch_ctx,
            &params.patches,
            work_x0,
            work_y0,
            work_w,
            work_h,
            &mut blended.rgba,
        )
        .map_err(|e| Error::InvalidControlPoints {
            message: format!("patch application failed: {e}"),
        })?;
    }

    // Gradient-seam staging (prototype): skip the tonemap/encode/write
    // stages — the linear tile is collected, the correction field is
    // solved once over the whole canvas, and the skipped stages run in
    // the post-pass below (CPU-only: GPU pixel stages never see this
    // path; GPU blend is already Multiband-only, and warp GPU stays
    // active above).
    if gradient_post {
        let grad = gradient.expect("gradient staging missing");
        let mut grad = grad.lock().expect("gradient staging mutex poisoned");
        grad.staging.stage(
            x0,
            y0,
            tw,
            th,
            work_w,
            work_x0,
            work_y0,
            &blended.rgba,
            &coverage,
            &staged_owner,
        );
        let ci = (tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize);
        if let Some(staged) = grad.staged.as_mut() {
            staged[ci] = true;
        }
        // Same as the hole-recorder return above: the GPU warp result
        // must still reach the diagnostics.
        return Ok(used_gpu);
    }

    let crop_x = x0 - work_x0;
    let crop_y = y0 - work_y0;
    // Two-pass RAW detail: store the committed composite; pass B runs
    // the filter and the output stages over the assembled neighbourhood.
    if let Some(store) = detail_store {
        store_composed_tile(
            store,
            (tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize),
            &blended.rgba,
            &coverage,
            work_w,
            crop_x,
            crop_y,
            tw,
            th,
        );
        return Ok(used_gpu);
    }
    finish_tile_rgba8(
        params,
        out_mux,
        #[cfg(feature = "gpu")]
        gpu_shared,
        &mut blended.rgba,
        &coverage,
        TileWindow {
            work_w,
            work_h,
            crop_x,
            crop_y,
            x0,
            y0,
            tw,
            th,
        },
        raw_detail_radius,
        None,
    )?;
    Ok(used_gpu)
}
