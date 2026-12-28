use std::collections::BTreeMap;

use rayon::prelude::*;

use crate::{
    parallax::{
        axis_for_output_pixel, estimate_depth_hint_axis_map,
        estimate_parallax_stress_from_localwarp, PlaneAxis,
    },
    photometric::clip::apply_image_gain,
    render::{
        camera_rotation_matrix, feather_weight, project_world_dir_to_pixel,
        world_direction_for_output_with_editor, world_direction_for_output_with_editor_f64,
        MaskImage,
    },
    seam::{
        cost::{
            compute_sobel_grad_mag_with_decode, luma_linear, sample_bilinear_f32,
            sample_bilinear_linear_rgb_with_decode, sample_bilinear_linear_rgba_with_decode,
        },
        label::{
            majority_filter, reassign_small_regions, MORPHOLOGICAL_KERNEL_SIZE,
            SMALL_REGION_THRESHOLD,
        },
        refine_mincut::{refine_pair_band_changes, MincutRefineParams},
        SeamContext, SeamFinder, SeamInit, SeamMap,
    },
    Error,
};

mod init_cost;
mod mincut;
mod sampling;
#[cfg(test)]
mod tests;

use init_cost::*;
use mincut::*;
use sampling::*;

/// Optimum seam finder using energy minimization with multi-resolution support.
///
/// This implementation uses a greedy initial pass followed by local refinement
/// (approximating graph-cut alpha-expansion). Multi-resolution allows it to
/// find global structure at low resolution and refine details at high resolution.
#[derive(Debug, Default)]
pub struct OptimumSeamFinder;

impl SeamFinder for OptimumSeamFinder {
    fn compute_seam(&self, ctx: &SeamContext) -> Result<SeamMap, Error> {
        let n = ctx.images.len().min(ctx.cameras.len());
        let (full_w, full_h) = ctx.editor.output_size();
        if n == 0 || full_w == 0 || full_h == 0 {
            return Ok(SeamMap::LabelMap {
                width: full_w,
                height: full_h,
                labels: Vec::new(),
            });
        }

        // Back-compat: seam selection historically assumed "z" even when viewpoint correction
        // was enabled. Only switch to plane-aware axis selection when parallax guidance is
        // explicitly enabled.
        let default_axis = ctx
            .parallax
            .filter(|p| p.enabled())
            .map(|_| PlaneAxis::from_axis_str(ctx.viewpoint_plane_axis))
            .unwrap_or(PlaneAxis::Z);

        let depth_hints = ctx
            .parallax
            .filter(|p| p.enabled() && p.mode_is_auto() && p.depth_hints.enabled)
            .and_then(|p| {
                estimate_depth_hint_axis_map(
                    ctx.images,
                    ctx.cameras,
                    ctx.editor,
                    ctx.masks,
                    ctx.gains,
                    &p.depth_hints,
                    ctx.input_decode,
                )
            });
        let stress_field =
            estimate_parallax_stress_from_localwarp(ctx.localwarp, full_w, full_h, 0.125);

        // Per-image conversions and gradients are independent: run them on
        // the rayon pool (order-preserving collect, byte-identical).
        let rgba: Vec<Option<image::RgbaImage>> = ctx.images[..n]
            .par_iter()
            .map(|i| (!wide_source(i)).then(|| i.to_rgba8()))
            .collect();
        let dims: Vec<(u32, u32)> = ctx
            .images
            .iter()
            .take(n)
            .map(|img| (img.width(), img.height()))
            .collect();
        let rots: Vec<nalgebra::Matrix3<f64>> = ctx
            .cameras
            .iter()
            .take(n)
            .map(camera_rotation_matrix)
            .collect();
        let grads: Vec<Vec<f32>> = rgba
            .par_iter()
            .zip(ctx.images[..n].par_iter())
            .map(|(rgba, img)| seam_gradients(img, rgba.as_ref(), ctx.input_decode))
            .collect();

        let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
            ctx.editor.global_yaw_deg,
            ctx.editor.global_pitch_deg,
            ctx.editor.global_roll_deg,
        )
        .transpose();
        let has_localwarp = ctx.localwarp.is_some_and(|lw| !lw.is_empty());

        let seam_params = ctx.seam_params.unwrap_or_default();
        // Public entry: a short `priorities` slice would panic the `&p[..n]`
        // below — reject it with the caller-facing error instead.
        let priorities = match ctx.priorities {
            None => None,
            Some(p) if p.len() >= n => Some(&p[..n]),
            Some(p) => {
                return Err(Error::InvalidControlPoints {
                    message: format!(
                        "seam priorities length {} does not cover {} images",
                        p.len(),
                        n
                    ),
                })
            }
        };

        // ADR-0032: hard label pins at the solve's full resolution.
        // Pins referencing an image index at or beyond `n` are dropped
        // (deterministically treated as unconstrained); the field dimensions
        // must match the solve resolution exactly.
        let constraints: Option<Vec<u16>> = match ctx.constraints {
            None => None,
            Some(c) => {
                if c.width != full_w
                    || c.height != full_h
                    || c.pins.len() != c.width as usize * c.height as usize
                {
                    return Err(Error::InvalidControlPoints {
                        message: format!(
                            "seam constraints have wrong dimensions {}x{} (len {}) expected {full_w}x{full_h}",
                            c.width, c.height,
                            c.pins.len()
                        ),
                    });
                }
                let mut pins = c.pins.clone();
                for p in pins.iter_mut() {
                    if *p != 0 && (*p as usize) > n {
                        *p = 0;
                    }
                }
                Some(pins)
            }
        };

        // Clamp the pyramid depth: seam_levels arrives from project JSON, and a
        // value >= 32 would shift-overflow below (panic in debug, garbage scale
        // in release). More than ~16 levels is meaningless for image pyramids.
        let levels = seam_params.levels.clamp(1, 16);
        // solve resolution (`precision_log2 <= 0`, see
        // `SeamParams::precision_log2`): the finest solved level becomes
        // `full / 2^(-precision_log2)`; the `levels` pyramid keeps its step
        // count above that floor (coarsest = finest + levels - 1). `0` keeps
        // the legacy loop bounds `(0..levels)` exactly. The magnitude is
        // clamped defensively (project/CLI validation already rejects > 0)
        // and further reduced so the finest solve grid still has >= 1 px.
        let mut min_level = (-seam_params.precision_log2).clamp(0, 16) as u32;
        while min_level > 0 && ((full_w >> min_level) == 0 || (full_h >> min_level) == 0) {
            min_level -= 1;
        }
        let mut current_labels = Vec::new();
        let mut current_w = 0;
        let mut current_h = 0;

        for level in (min_level..min_level + levels).rev() {
            // 1u64 (not 1i32): level can reach min_level + levels - 1 <= 31,
            // which would overflow a 32-bit shift.
            let scale = 1.0 / (1u64 << level) as f64;
            let target_w = ((full_w as f64) * scale).round() as u32;
            let target_h = ((full_h as f64) * scale).round() as u32;

            if target_w == 0 || target_h == 0 {
                continue;
            }

            let mut labels = if current_labels.is_empty() {
                // Initial greedy pass for the lowest resolution.
                vec![u16::MAX; (target_w as usize) * (target_h as usize)]
            } else {
                // Upscale current_labels to target resolution.
                self.upscale_labels(&current_labels, current_w, current_h, target_w, target_h)
            };
            let level_pins = constraints.as_ref().map(|pins| {
                crate::seam::downsample_pin_field(pins, full_w, full_h, target_w, target_h)
            });
            // Re-enforce pins at this level's resolution: coarse pyramid
            // levels may drop thin strokes by nearest-downsampling, and the
            // upscaled guess of a dropped stroke carries a foreign label.
            // Finest-level re-enforcement keeps every pin exact regardless.
            if let Some(pins) = level_pins.as_ref() {
                for (l, &p) in labels.iter_mut().zip(pins.iter()) {
                    if p != 0 {
                        *l = p - 1;
                    }
                }
            }

            self.refine_seams(
                &mut labels,
                target_w,
                target_h,
                n,
                &rgba,
                &grads,
                &dims,
                &rots,
                &rot_inv,
                ctx,
                default_axis,
                depth_hints.as_ref(),
                stress_field
                    .as_ref()
                    .map(|(sw, sh, s)| (*sw, *sh, s.as_slice())),
                priorities,
                &seam_params,
                has_localwarp,
                level_pins.as_deref(),
                level == min_level, // only do greedy if first time or maybe every time?
                // Actually, if we upscaled, we already have a good guess.
                current_labels.is_empty(),
            )?;

            current_labels = labels;
            current_w = target_w;
            current_h = target_h;
        }

        // Final cleanup runs at the SOLVED finest scale (see
        // `SeamParams::precision_log2`), so
        // the full-resolution pin field is nearest-downsampled to match.
        let cleanup_pins_storage;
        let cleanup_pins: Option<&[u16]> = match constraints.as_ref() {
            None => None,
            Some(pins) if current_w == full_w && current_h == full_h => Some(pins.as_slice()),
            Some(pins) => {
                cleanup_pins_storage = Some(crate::seam::downsample_pin_field(
                    pins, full_w, full_h, current_w, current_h,
                ));
                cleanup_pins_storage.as_deref()
            }
        };
        reassign_small_regions(
            &mut current_labels,
            current_w,
            current_h,
            SMALL_REGION_THRESHOLD,
            cleanup_pins,
        );
        majority_filter(
            &mut current_labels,
            current_w,
            current_h,
            MORPHOLOGICAL_KERNEL_SIZE,
            cleanup_pins,
        );

        if seam_params.mincut_band > 0 && current_w > 0 && current_h > 0 {
            let mincut_editor = scaled_target_editor(ctx, current_w, current_h);
            // One cost model per rayon worker: the model's one-entry memo is
            // a RefCell, and memoized values are pure (identical per copy).
            let make_model = || MincutCostModel {
                ctx,
                editor: &mincut_editor,
                rgba: &rgba,
                grads: &grads,
                dims: &dims,
                rots: &rots,
                rot_inv: &rot_inv,
                default_axis,
                depth_hints: depth_hints.as_ref(),
                priorities,
                priority_weight: seam_params.priority_weight,
                interior_weight: MINCUT_INTERIOR_SUPPORT_WEIGHT,
                stress_field: stress_field
                    .as_ref()
                    .map(|(sw, sh, s)| (*sw, *sh, s.as_slice())),
                has_localwarp,
                out_w: current_w,
                out_h: current_h,
                pixel_ctx_memo: std::cell::RefCell::new(None),
            };
            for (i, (img_w, img_h)) in dims.iter().enumerate().take(n) {
                mask_weights_or_zero(ctx.masks, i, *img_w, *img_h, 0.0, 0.0)?;
            }
            // First on coarse cells, so that the seam can leave the band and
            // go around an object, then on pixels. The finer coarse cells are
            // no larger than the band, so the pixel pass reaches across their
            // steps.
            let cell = seam_params.mincut_band.min(MINCUT_COARSE_CELL);
            let coarse = [2 * cell, cell].into_iter().filter(|_| cell > 1);
            for cell in coarse.chain([1]) {
                mincut_pass(
                    &mut current_labels,
                    CellGrid::new(current_w, current_h, cell),
                    n,
                    &MincutRefineParams {
                        band: seam_params.mincut_band,
                        lambda: MincutRefineParams::default().lambda
                            * f64::from(seam_params.smoothness_weight),
                    },
                    cleanup_pins,
                    &make_model,
                );
            }
        }

        // Apply: nearest-upscale the solved label map to full resolution,
        // then re-enforce the full-resolution
        // pin contract exactly — the coarse solve may drop thin strokes that
        // nearest-downsampling cannot represent.
        if current_w < full_w || current_h < full_h {
            let upscaled =
                self.upscale_labels(&current_labels, current_w, current_h, full_w, full_h);
            current_labels = upscaled;
            current_w = full_w;
            current_h = full_h;
            if let Some(pins) = constraints.as_ref() {
                for (l, &p) in current_labels.iter_mut().zip(pins.iter()) {
                    if p != 0 {
                        *l = p - 1;
                    }
                }
            }
        }

        // A coarse cell may straddle a source boundary, transparent region,
        // or exclusion mask. Its nearest-upscaled owner is not necessarily a
        // sample at every full-resolution pixel. Repair only invalid owners;
        // keep the solved seam everywhere else.
        if min_level > 0 {
            let sources: Vec<_> = ctx
                .images
                .iter()
                .take(n)
                .map(crate::sample::SampleImage::from_dynamic)
                .collect();
            let editor = scaled_target_editor(ctx, full_w, full_h);
            // 2026-12-08 seam-speed work: rows are independent (each reads
            // and writes only its own pixels), so they run on the rayon pool
            // with one cost model per worker (the model's one-entry memo is
            // a RefCell and is pure, so per-worker copies give identical
            // values). Errors are reported in row-major order, exactly as
            // the sequential loop returned the first one.
            let make_model = || MincutCostModel {
                ctx,
                editor: &editor,
                rgba: &rgba,
                grads: &grads,
                dims: &dims,
                rots: &rots,
                rot_inv: &rot_inv,
                default_axis,
                depth_hints: depth_hints.as_ref(),
                priorities,
                priority_weight: seam_params.priority_weight,
                interior_weight: INTERIOR_SUPPORT_WEIGHT,
                stress_field: stress_field
                    .as_ref()
                    .map(|(w, h, s)| (*w, *h, s.as_slice())),
                has_localwarp,
                out_w: full_w,
                out_h: full_h,
                pixel_ctx_memo: std::cell::RefCell::new(None),
            };
            let pins_ref = constraints.as_deref();
            // The repair reads only the owner's
            // coverage for almost every pixel. Without localwarp or parallax
            // planes the source map depends on the output pixel only, so each
            // band of rows takes the render's canvas-aligned warp grid
            // (`render::warp_grid`, ADR-0043) for the band's unmasked opaque
            // owners: its coverage decision is the exact projection's at
            // every pixel (interpolated coordinates near an edge fall back to
            // the exact projection). Masked or alpha sources, uncovered
            // owners and the donor search keep the exact per-pixel path.
            let grid_ok = seam_grid_valid(ctx, has_localwarp);
            let grid_image: Vec<bool> = (0..n)
                .map(|i| {
                    !ctx.masks.contains_key(&(i as u32))
                        && matches!(
                            sources[i],
                            crate::sample::SampleImage::Rgb8(_)
                                | crate::sample::SampleImage::Rgb16(_)
                                | crate::sample::SampleImage::Rgb32F(_)
                        )
                })
                .collect();
            let band_len = full_w as usize * GRID_BAND_ROWS;
            // Bands run on the rayon pool; rows inside a band run in order, so
            // the first error (row-major) is the one the sequential loop hit.
            let band_results: Vec<Result<(), Error>> = current_labels
                .par_chunks_mut(band_len)
                .enumerate()
                .map_init(make_model, |model, (band, band_labels)| -> Result<(), Error> {
                    let y0 = (band * GRID_BAND_ROWS) as u32;
                    let rows = (band_labels.len() / full_w as usize) as u32;
                    let grid = grid_ok
                        .then(|| {
                            // Owners in the band, plus every image when an
                            // uncovered pixel (no owner) needs a donor search.
                            let mut owners = vec![false; n];
                            let mut uncovered = false;
                            for &l in band_labels.iter() {
                                match owners.get_mut(l as usize) {
                                    Some(o) => *o = true,
                                    None => uncovered = true,
                                }
                            }
                            let wanted = |i: usize| (owners[i] || uncovered) && grid_image[i];
                            (0..n).any(wanted).then(|| {
                                seam_band_grid(
                                    ctx,
                                    &rots,
                                    &dims,
                                    n,
                                    default_axis,
                                    &editor,
                                    &rot_inv,
                                    (y0, rows),
                                    (full_w, full_h),
                                    wanted,
                                )
                            })
                        })
                        .flatten();
                    // Coverage through the grid for an image it was built for
                    // (`None` = ask the exact path).
                    let grid_covers = |px: Option<&crate::render::warp_grid::GridPixel>,
                                       i: usize,
                                       x: u32,
                                       y: u32|
                     -> Option<bool> {
                        let (g, px) = (grid.as_ref()?, px?);
                        if !grid_image[i] || !g.has_image(i) {
                            return None;
                        }
                        let (w, h) = dims[i];
                        Some(
                            g.source_xy_at(px, i, w, h, || model.project(i, x, y))
                                .is_some(),
                        )
                    };
                    for (row_i, row) in band_labels.chunks_mut(full_w as usize).enumerate() {
                        let y = y0 + row_i as u32;
                        for x in 0..full_w {
                            let grid_px = grid.as_ref().map(|g| g.pixel(x, y));
                            let pos = y as usize * full_w as usize + x as usize;
                            // 0 = no eligible sample, 1 = red-masked fallback,
                            // 2 = unmasked sample. Seam-only must prefer unmasked
                            // owners but keep coverage where no alternative exists.
                            let eligibility = |i: usize| -> Result<u8, Error> {
                                let Some((sx, sy)) = model.project(i, x, y) else {
                                    return Ok(0);
                                };
                                let (w, h) = dims[i];
                                let (exclude, _) = mask_weights_or_zero(ctx.masks, i, w, h, sx, sy)?;
                                if exclude >= 0.999 && !seam_params.mask_seam_only {
                                    return Ok(0);
                                }
                                let rank = if exclude >= 0.999 { 1 } else { 2 };
                                // Projected samples from RGB formats are always opaque.
                                if matches!(
                                    sources[i],
                                    crate::sample::SampleImage::Rgb8(_)
                                        | crate::sample::SampleImage::Rgb16(_)
                                        | crate::sample::SampleImage::Rgb32F(_)
                                ) {
                                    return Ok(rank);
                                }
                                let (_, alpha) =
                                    sources[i].sample_bilinear_linear_rgba(sx, sy, ctx.input_decode);
                                Ok(if crate::sample::alpha_is_coverage(alpha) {
                                    rank
                                } else {
                                    0
                                })
                            };
                            let slot = &mut row[x as usize];
                            let owner = *slot as usize;
                            // For an unmasked opaque image, rank 2 is exactly
                            // "the image covers this pixel" (else 0), the
                            // decision the grid reproduces (`grid_covers`).
                            let owner_rank = if owner < n {
                                match grid_covers(grid_px.as_ref(), owner, x, y) {
                                    Some(true) => 2,
                                    Some(false) => 0,
                                    None => eligibility(owner)?,
                                }
                            } else {
                                0
                            };
                            if owner_rank == 2 {
                                continue;
                            }
                            if pins_ref.is_some_and(|pins| pins[pos] != 0) {
                                if owner_rank != 0 {
                                    continue;
                                }
                                return Err(Error::InvalidControlPoints {
                                    message: format!(
                                        "seam pin at ({x},{y}) selects a source without eligible coverage"
                                    ),
                                });
                            }
                            let mut best: Option<(u8, f64, u16)> = None;
                            for i in 0..n {
                                let rank = match grid_covers(grid_px.as_ref(), i, x, y) {
                                    Some(true) => 2,
                                    Some(false) => 0,
                                    None => eligibility(i)?,
                                };
                                if rank != 0 {
                                    let candidate = (rank, model.data_cost(x, y, i as u16), i as u16);
                                    if best.is_none_or(|b| {
                                        candidate.0 > b.0 || (candidate.0 == b.0 && candidate.1 < b.1)
                                    }) {
                                        best = Some(candidate);
                                    }
                                }
                            }
                            *slot = best.map_or(u16::MAX, |(_, _, i)| i);
                        }
                    }
                    Ok(())
                })
                .collect();
            for result in band_results {
                result?;
            }
        }

        Ok(SeamMap::LabelMap {
            width: current_w,
            height: current_h,
            labels: current_labels,
        })
    }
}

impl OptimumSeamFinder {
    fn upscale_labels(
        &self,
        src: &[u16],
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
    ) -> Vec<u16> {
        // Nearest source index per axis: the same f64 expression as the
        // historical per-pixel loop, evaluated once per column / row; rows
        // fill in parallel (2026-12-08 seam-speed work, byte-identical).
        let nearest = |d: u32, src_n: u32, dst_n: u32| -> usize {
            let s = ((d as f64 * src_n as f64) / dst_n as f64).floor() as u32;
            s.min(src_n - 1) as usize
        };
        let col: Vec<usize> = (0..dst_w).map(|x| nearest(x, src_w, dst_w)).collect();
        let mut dst = vec![u16::MAX; (dst_w as usize) * (dst_h as usize)];
        if dst_w == 0 {
            return dst;
        }
        dst.par_chunks_mut(dst_w as usize)
            .enumerate()
            .for_each(|(y, row)| {
                let sy = nearest(y as u32, src_h, dst_h);
                let src_row = &src[sy * src_w as usize..(sy + 1) * src_w as usize];
                for (d, &sx) in row.iter_mut().zip(&col) {
                    *d = src_row[sx];
                }
            });
        dst
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn refine_seams(
        &self,
        labels: &mut [u16],
        out_w: u32,
        out_h: u32,
        n: usize,
        rgba: &[Option<image::RgbaImage>],
        grads: &[Vec<f32>],
        dims: &[(u32, u32)],
        rots: &[nalgebra::Matrix3<f64>],
        rot_inv: &nalgebra::Matrix3<f64>,
        ctx: &SeamContext,
        default_axis: PlaneAxis,
        depth_hints: Option<&crate::parallax::DepthHintAxisMap>,
        stress_field: Option<(u32, u32, &[f32])>,
        priorities: Option<&[i32]>,
        seam_params: &crate::seam::SeamParams,
        has_localwarp: bool,
        pins: Option<&[u16]>,
        is_final_res: bool,
        do_greedy: bool,
    ) -> Result<(), Error> {
        let target_editor = scaled_target_editor(ctx, out_w, out_h);
        if do_greedy {
            // Per-label data cost shared by both initializations. This is a
            // pure code motion of the historical greedy loop body; the ICM
            // sweeps below keep their own inlined copy.
            let init = InitCostModel {
                ctx,
                editor: &target_editor,
                rgba,
                grads,
                dims,
                rots,
                rot_inv,
                default_axis,
                depth_hints,
                priorities,
                priority_weight: seam_params.priority_weight,
                has_localwarp,
                out_w,
                out_h,
            };
            match seam_params.init {
                SeamInit::Greedy => {
                    // Greedy init is per-pixel independent (each pixel's
                    // argmin reads only immutable inputs), so rows run on the
                    // rayon pool byte-identically (2026-12-03 render-speed
                    // work): the per-pixel scan order over labels is
                    // unchanged and the strict `<` keeps the lowest label on
                    // exact ties regardless of thread scheduling. Row errors
                    // are the caller-facing mask/priority validation errors
                    // and carry no row identity.
                    // 2026-12-08 seam-speed work: bands of rows take a warp
                    // grid for every image ([`seam_band_grid`]); an image the
                    // grid shows cannot cover a pixel is skipped without its
                    // exact projection (`cost_at` would return `None` there),
                    // every covering image is costed exactly as before.
                    let grid_ok = seam_grid_valid(ctx, has_localwarp);
                    let row_err: Result<(), Error> = labels
                        .par_chunks_mut(out_w as usize * GRID_BAND_ROWS)
                        .enumerate()
                        .try_for_each(|(band, band_labels)| -> Result<(), Error> {
                            let y0 = band * GRID_BAND_ROWS;
                            let rows = band_labels.len() / out_w as usize;
                            let grid = grid_ok.then(|| {
                                seam_band_grid(
                                    ctx,
                                    rots,
                                    dims,
                                    n,
                                    default_axis,
                                    &target_editor,
                                    rot_inv,
                                    (y0 as u32, rows as u32),
                                    (out_w, out_h),
                                    |_| true,
                                )
                            });
                            for (row_i, row) in band_labels.chunks_mut(out_w as usize).enumerate() {
                                let y = y0 + row_i;
                                for (x, slot) in row.iter_mut().enumerate() {
                                    let x = x as u32;
                                    let idx = (y * out_w as usize) + x as usize;
                                    // ADR-0032: pinned pixels skip cost
                                    // evaluation and take their pinned label directly
                                    // (the pin field has already been sanitized:
                                    // 0 = free, else label < n).
                                    if let Some(p) = pins {
                                        if p[idx] != 0 {
                                            *slot = p[idx] - 1;
                                            continue;
                                        }
                                    }
                                    let mut best_cost = f32::INFINITY;
                                    let mut best_label = u16::MAX;

                                    // Pixel-only context, hoisted out of the
                                    // label loop (see cost_at; byte-identical).
                                    let plane_axis = axis_for_output_pixel(
                                        init.ctx.parallax,
                                        init.default_axis,
                                        x,
                                        y as u32,
                                        init.out_w,
                                        init.out_h,
                                        init.depth_hints,
                                    );
                                    let mut wdir_memo = None;
                                    let mut wdir_no_lw = || {
                                        (!init.has_localwarp).then(|| {
                                            *wdir_memo.get_or_insert_with(|| {
                                                world_direction_for_output_with_editor(
                                                    init.editor,
                                                    init.rot_inv,
                                                    x,
                                                    y as u32,
                                                )
                                            })
                                        })
                                    };
                                    let grid_px = grid.as_ref().map(|g| g.pixel(x, y as u32));
                                    for i in 0..n {
                                        if let (Some(g), Some(px)) =
                                            (grid.as_ref(), grid_px.as_ref())
                                        {
                                            let (w, h) = dims[i];
                                            let covered = g
                                                .source_xy_at(px, i, w, h, || {
                                                    project_world_dir_to_pixel(
                                                        &rots[i],
                                                        &ctx.cameras[i],
                                                        w,
                                                        h,
                                                        wdir_no_lw()
                                                            .expect("grid implies no localwarp"),
                                                        plane_axis.as_str(),
                                                    )
                                                })
                                                .is_some();
                                            if !covered {
                                                continue;
                                            }
                                        }
                                        let Some(cost) =
                                            init.cost_at(x, y as u32, i, plane_axis, wdir_no_lw())?
                                        else {
                                            continue;
                                        };
                                        if cost < best_cost || best_label == u16::MAX {
                                            best_cost = cost;
                                            best_label = i as u16;
                                        }
                                    }
                                    *slot = best_label;
                                }
                            }
                            Ok(())
                        });
                    row_err?;
                }
                SeamInit::Watershed => {
                    crate::seam::watershed::watershed_init(
                        n,
                        out_w,
                        out_h,
                        pins,
                        labels,
                        |x, y, label| init.cost(x, y, label as usize),
                    )?;
                }
            }
        }

        // Iterative refinement.
        let passes = if is_final_res { 2 } else { 1 };
        for _pass in 0..passes {
            for y in 0..out_h {
                for x in 0..out_w {
                    let curr_idx = (y as usize) * (out_w as usize) + (x as usize);
                    let curr_label = labels[curr_idx];
                    if curr_label == u16::MAX {
                        continue;
                    }
                    // ADR-0032: a constrained pixel is never a relabel
                    // candidate — it keeps its pin. It still participates as a
                    // neighbor, so its fixed label remains in the candidate
                    // sets of adjacent pixels and the seam routes around it.
                    if pins.is_some_and(|p| p[curr_idx] != 0) {
                        continue;
                    }

                    // At most the current label and four neighbors can be
                    // candidates. Keep them sorted for the same deterministic
                    // tie-breaks without allocating a tree at every pixel.
                    let mut candidates = [u16::MAX; 5];
                    candidates[0] = curr_label;
                    let mut candidate_count = 1usize;
                    for (nx, ny) in [
                        (x.wrapping_sub(1), y),
                        (x + 1, y),
                        (x, y.wrapping_sub(1)),
                        (x, y + 1),
                    ] {
                        if nx < out_w && ny < out_h {
                            let l = labels[(ny as usize) * (out_w as usize) + (nx as usize)];
                            if l != u16::MAX && !candidates[..candidate_count].contains(&l) {
                                let pos = candidates[..candidate_count].partition_point(|&v| v < l);
                                candidates.copy_within(pos..candidate_count, pos + 1);
                                candidates[pos] = l;
                                candidate_count += 1;
                            }
                        }
                    }

                    if candidate_count <= 1 {
                        continue;
                    }

                    // Pixel-only context, hoisted out of the candidate loop
                    // (2026-12-03 render-speed work): the plane axis and the
                    // world direction are pure functions of the OUTPUT pixel
                    // — label-independent unless localwarp — so computing
                    // them once per pixel instead of once per candidate is
                    // byte-identical. With localwarp the per-image offset
                    // stays inside the loop.
                    let plane_axis = axis_for_output_pixel(
                        ctx.parallax,
                        default_axis,
                        x,
                        y,
                        out_w,
                        out_h,
                        depth_hints,
                    );
                    let wdir_no_lw = if has_localwarp {
                        None
                    } else {
                        Some(world_direction_for_output_with_editor(
                            &target_editor,
                            rot_inv,
                            x,
                            y,
                        ))
                    };

                    let mut best_energy = f32::INFINITY;
                    let mut best_label = curr_label;

                    for &cand in &candidates[..candidate_count] {
                        let i = cand as usize;
                        let (img_w, img_h) = dims[i];
                        let wdir = if has_localwarp {
                            let (dx, dy) = ctx
                                .localwarp
                                .and_then(|lw| lw.get(i as u32))
                                .map(|m| m.disp_at(x as f64, y as f64))
                                .unwrap_or((0.0, 0.0));
                            world_direction_for_output_with_editor_f64(
                                &target_editor,
                                rot_inv,
                                (x as f64) + dx,
                                (y as f64) + dy,
                            )
                        } else {
                            wdir_no_lw.expect("no-localwarp direction present")
                        };
                        let Some((sx, sy)) = project_world_dir_to_pixel(
                            &rots[i],
                            &ctx.cameras[i],
                            img_w,
                            img_h,
                            wdir,
                            plane_axis.as_str(),
                        ) else {
                            continue;
                        };
                        let vis = feather_weight(img_w, img_h, sx, sy);
                        if vis <= 0.0 {
                            continue;
                        }
                        let (exclude, include) =
                            mask_weights_or_zero(ctx.masks, i, img_w, img_h, sx, sy)?;

                        let mut data_cost = -interior_support(img_w, img_h, sx, sy)
                            * INTERIOR_SUPPORT_WEIGHT
                            + sample_bilinear_f32(&grads[i], img_w, img_h, sx, sy)
                                * GRAD_TIE_BREAK_WEIGHT;
                        if let Some(p) = priorities {
                            data_cost -= (p[i] as f32) * seam_params.priority_weight;
                        }
                        data_cost += (exclude as f32) * 1000.0;
                        // A transparent sample is not a sample — the
                        // same exclusion the mask term applies (see
                        // `sample::alpha_is_coverage`); keeps the ICM sweep in
                        // lockstep with `InitCostModel::cost`.
                        if !seam_sample_has_coverage(
                            &ctx.images[i],
                            rgba[i].as_ref(),
                            sx,
                            sy,
                            ctx.input_decode,
                        ) {
                            data_cost += 1000.0;
                        }
                        data_cost -= (include as f32) * 10.0;
                        if let Some(deghost) = ctx.deghost {
                            data_cost += deghost.bias_cost_at_size(i, x, y, out_w, out_h);
                        }

                        let mut smooth_cost = 0.0f32;
                        for (nx, ny) in [
                            (x.wrapping_sub(1), y),
                            (x + 1, y),
                            (x, y.wrapping_sub(1)),
                            (x, y + 1),
                        ] {
                            if nx < out_w && ny < out_h {
                                let neighbor_label =
                                    labels[(ny as usize) * (out_w as usize) + (nx as usize)];
                                if neighbor_label == u16::MAX {
                                    continue;
                                }
                                if cand != neighbor_label {
                                    let j = neighbor_label as usize;
                                    let color_i = {
                                        let mut rgb = if wide_source(&ctx.images[i]) {
                                            seam_sample(
                                                &ctx.images[i],
                                                rgba[i].as_ref(),
                                                sx,
                                                sy,
                                                ctx.input_decode,
                                            )
                                            .0
                                        } else {
                                            sample_bilinear_linear_rgb_with_decode(
                                                rgba[i].as_ref().expect("8-bit seam buffer"),
                                                sx,
                                                sy,
                                                ctx.input_decode,
                                            )
                                        };
                                        rgb = apply_image_gain(ctx.gains, i, &ctx.images[i], rgb);
                                        luma_linear(rgb)
                                    };

                                    let wdir_j = if has_localwarp {
                                        let (dx, dy) = ctx
                                            .localwarp
                                            .and_then(|lw| lw.get(j as u32))
                                            .map(|m| m.disp_at(x as f64, y as f64))
                                            .unwrap_or((0.0, 0.0));
                                        world_direction_for_output_with_editor_f64(
                                            &target_editor,
                                            rot_inv,
                                            (x as f64) + dx,
                                            (y as f64) + dy,
                                        )
                                    } else {
                                        world_direction_for_output_with_editor(
                                            &target_editor,
                                            rot_inv,
                                            x,
                                            y,
                                        )
                                    };
                                    let (jw, jh) = dims[j];
                                    let color_j = if let Some((jsx, jsy)) =
                                        project_world_dir_to_pixel(
                                            &rots[j],
                                            &ctx.cameras[j],
                                            jw,
                                            jh,
                                            wdir_j,
                                            plane_axis.as_str(),
                                        ) {
                                        // A transparent sample is not a
                                        // sample — treat it like the
                                        // non-projecting fallback below
                                        // instead of letting garbage RGB
                                        // drive the smoothness cost.
                                        let (rgb, a_j) = seam_sample(
                                            &ctx.images[j],
                                            rgba[j].as_ref(),
                                            jsx,
                                            jsy,
                                            ctx.input_decode,
                                        );
                                        if crate::sample::alpha_is_coverage(a_j) {
                                            let mut rgb = rgb;
                                            rgb =
                                                apply_image_gain(ctx.gains, j, &ctx.images[j], rgb);
                                            luma_linear(rgb)
                                        } else {
                                            color_i + 1.0
                                        }
                                    } else {
                                        color_i + 1.0
                                    };

                                    smooth_cost +=
                                        (color_i - color_j).abs() * seam_params.smoothness_weight;
                                    smooth_cost += 0.01 * seam_params.smoothness_weight;

                                    if let Some(px) = ctx.parallax {
                                        let w_par = px.seam.parallax_smoothness_weight;
                                        if w_par > 0.0 {
                                            if let Some((sw, sh, field)) = stress_field {
                                                if sw > 0 && sh > 0 {
                                                    let u =
                                                        ((x as f64) + 0.5) / (out_w.max(1) as f64);
                                                    let v =
                                                        ((y as f64) + 0.5) / (out_h.max(1) as f64);
                                                    let fx = (u * (sw as f64))
                                                        .clamp(0.0, (sw as f64) - 1e-9);
                                                    let fy = (v * (sh as f64))
                                                        .clamp(0.0, (sh as f64) - 1e-9);
                                                    let ix = fx.floor().clamp(0.0, (sw - 1) as f64)
                                                        as u32;
                                                    let iy = fy.floor().clamp(0.0, (sh - 1) as f64)
                                                        as u32;
                                                    let si = (iy as usize) * (sw as usize)
                                                        + (ix as usize);
                                                    let s = field.get(si).copied().unwrap_or(0.0);
                                                    smooth_cost += s * w_par;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        let total_energy = data_cost + smooth_cost;
                        if total_energy < best_energy || best_label == u16::MAX {
                            best_energy = total_energy;
                            best_label = cand;
                        }
                    }
                    labels[curr_idx] = best_label;
                }
            }
        }
        Ok(())
    }
}
