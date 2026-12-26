//! GPU warp of a canvas rectangle, compared with the CPU warp once per render.

use crate::photometric::clip::SampleGain;
use crate::photometric::vignetting::apply_vignetting_correction;
use crate::seam::DEFAULT_TRANSITION_RADIUS_PX;

use super::context::TileLoopCtx;
use super::diagnostics::GpuWarpParityDiagnostics;
use super::gpu_stages::GpuTileBundle;
use super::params::{MaskBehavior, SeamEnable};
use super::sample_weight::{
    mask_adjusted_weight, mask_weights_or_zero, seam_weight_for_output_pixel_shared,
};

/// GPU counterpart of `warp_rect_cpu`. Returns false when the GPU failed; the
/// colours, weights and coverage are then cleared for the CPU warp.
#[allow(clippy::too_many_arguments)]
pub(super) fn warp_rect_gpu(
    ctx: &TileLoopCtx<'_>,
    gpu: &mut GpuTileBundle<'_, '_>,
    rect: (u32, u32, u32, u32),
    image_tiles_rgb: &mut [Vec<f32>],
    weight_tiles: &mut [Vec<f32>],
    validity_tiles: &mut [Vec<u8>],
    coverage: &mut [u8],
    donor_valid: &mut [Vec<u8>],
) -> bool {
    let res = sample_rect(
        ctx,
        gpu,
        rect,
        image_tiles_rgb,
        weight_tiles,
        validity_tiles,
        coverage,
        donor_valid,
    )
    .and_then(|()| check_parity(ctx, gpu, rect, image_tiles_rgb, weight_tiles));

    match res {
        Ok(()) => true,
        Err(e) => {
            gpu.failed = true;
            let msg = format!("{e:#}");
            if msg.contains("gpu warp parity gate failed") {
                tracing::warn!(
                    "gpu warp parity gate tripped; disabling GPU for remainder of render"
                );
                gpu.stages.warp = None;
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
            false
        }
    }
}

/// Sample every image over the rect, in bands that fit one dispatch.
#[allow(clippy::too_many_arguments)]
fn sample_rect(
    ctx: &TileLoopCtx<'_>,
    gpu: &GpuTileBundle<'_, '_>,
    (work_x0, work_y0, work_w, work_h): (u32, u32, u32, u32),
    image_tiles_rgb: &mut [Vec<f32>],
    weight_tiles: &mut [Vec<f32>],
    validity_tiles: &mut [Vec<u8>],
    coverage: &mut [u8],
    donor_valid: &mut [Vec<u8>],
) -> anyhow::Result<()> {
    let TileLoopCtx {
        dims,
        seam,
        seam_memo,
        blend_priority_factors,
        effective_seam,
        gradient_post,
        n,
        out_w,
        out_h,
        ..
    } = *ctx;
    let warp = gpu
        .stages
        .warp
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("gpu warp ctx missing"))?;
    let gpu_ctx = &warp.phase;
    let pre = &warp.precomp;

    let max_rows = if warp.max_dispatch_pixels == u32::MAX {
        work_h
    } else {
        (warp.max_dispatch_pixels / work_w).max(1).min(work_h)
    };

    for i in 0..n {
        let (img_w, img_h) = dims[i];
        let (mask_w, mask_h, mask_u8) = &warp.masks_u8[i];
        let (v_b, v_rmax, v_strength, v_terms) = pre.vig[i];

        #[allow(unused_assignments)]
        let mut tmp_input: Option<aurastitch_gpu::warp::WarpInput> = None;
        let input: &aurastitch_gpu::warp::WarpInput =
            if let Some(cached) = warp.cached_inputs.as_ref() {
                &cached[i]
            } else {
                tmp_input = Some(gpu_ctx.sampler.upload_rgba8_with_mask(
                    img_w,
                    img_h,
                    warp.rgba[i].as_raw(),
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
    Ok(())
}

/// Compare a few samples of the first GPU tile with the CPU warp; an error
/// means the GPU must not be used.
fn check_parity(
    ctx: &TileLoopCtx<'_>,
    gpu: &mut GpuTileBundle<'_, '_>,
    (work_x0, work_y0, work_w, work_h): (u32, u32, u32, u32),
    image_tiles_rgb: &[Vec<f32>],
    weight_tiles: &[Vec<f32>],
) -> anyhow::Result<()> {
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
        gradient_post,
        n,
        out_w,
        out_h,
        default_axis,
        depth_hints,
        parallax_px,
        ..
    } = *ctx;
    let parity_env = std::env::var("AURASTITCH_GPU_PARITY").ok();
    let parity_cfg_on = parity_env.as_deref() != Some("0") && parity_env.as_deref() != Some("off");
    let parity_checked = gpu
        .stages
        .warp
        .as_ref()
        .is_some_and(|warp| warp.parity_checked);
    let parity_enabled = !parity_checked && parity_cfg_on;
    if !parity_checked && !parity_cfg_on {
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
                if effective_seam == SeamEnable::On && seam.is_some() && seam_weight <= 1e-6 {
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

                let (exclude, include) = mask_weights_or_zero(masks, i, img_w, img_h, sx, sy)?;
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
                            let r_norm = crate::photometric::vignetting::radius_norm_for_pixel(
                                &cameras[i],
                                img_w,
                                img_h,
                                sx,
                                sy,
                            );
                            rgb = apply_vignetting_correction(rgb, vig_params, r_norm);
                        }
                    }
                    rgb = SampleGain::new(gains, i, sources[i].clips_at_white()).apply(rgb_s, rgb);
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
            anyhow::bail!("gpu warp parity gate failed: max_abs={max_abs} mean_abs={mean_abs}");
        }
        if let Some(warp) = gpu.stages.warp.as_mut() {
            warp.parity_checked = true;
        }
    }

    Ok(())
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
pub(super) fn gpu_kernel_bilinear_pos(sx: f64, sy: f64, img_w: u32, img_h: u32) -> (f64, f64) {
    let wf = img_w.max(2) as f64;
    let hf = img_h.max(2) as f64;
    let qx = sx.clamp(0.0, wf - 1.0);
    let qy = sy.clamp(0.0, hf - 1.0);
    (qx, qy)
}
