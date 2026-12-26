//! CPU warp of a canvas rectangle: one plate of samples and weights per image.

use crate::photometric::clip::SampleGain;
use crate::photometric::vignetting::apply_vignetting_correction;
use crate::render::{
    feather_weight, project_world_dir_to_pixel, world_direction_for_output,
    world_direction_for_output_f64, world_direction_for_output_with_editor,
    world_direction_for_output_with_editor_f64,
};
use crate::seam::DEFAULT_TRANSITION_RADIUS_PX;
use crate::Error;

use super::context::TileLoopCtx;
use super::params::{MaskBehavior, SeamEnable};
use super::sample_weight::{
    mask_adjusted_weight, mask_weights_or_zero, seam_weight_for_output_pixel_shared,
};

/// Mutable rows `y0..` of one work tile's warp outputs (per-image plates,
/// weights, validity, gradient donors, and the coverage mask), so bands of
/// rows can be warped in parallel.
struct WarpBand<'b> {
    y0: u32,
    rgb: Vec<&'b mut [f32]>,
    weight: Vec<&'b mut [f32]>,
    valid: Vec<&'b mut [u8]>,
    coverage: &'b mut [u8],
    donor: Vec<&'b mut [u8]>,
}

/// Split the warp outputs into row bands starting at `starts` (ascending,
/// the first 0); the last band runs to the end of the tile.
fn split_warp_bands<'b>(
    rgb: &'b mut [Vec<f32>],
    weight: &'b mut [Vec<f32>],
    valid: &'b mut [Vec<u8>],
    coverage: &'b mut [u8],
    donor: &'b mut [Vec<u8>],
    work_w: u32,
    starts: impl Iterator<Item = u32>,
) -> Vec<WarpBand<'b>> {
    fn split<'s, T>(rest: &mut [&'s mut [T]], len: usize) -> Vec<&'s mut [T]> {
        rest.iter_mut()
            .map(|slice| {
                let (head, tail) = std::mem::take(slice).split_at_mut(len);
                *slice = tail;
                head
            })
            .collect()
    }
    let w = work_w as usize;
    let mut rest_rgb: Vec<&'b mut [f32]> = rgb.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_weight: Vec<&'b mut [f32]> = weight.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_valid: Vec<&'b mut [u8]> = valid.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_donor: Vec<&'b mut [u8]> = donor.iter_mut().map(|v| v.as_mut_slice()).collect();
    let mut rest_coverage = coverage;
    let starts: Vec<u32> = starts.collect();
    let mut bands = Vec::with_capacity(starts.len());
    for (k, &y0) in starts.iter().enumerate() {
        let rows = match starts.get(k + 1) {
            Some(&next) => (next - y0) as usize,
            None => rest_coverage.len() / w.max(1),
        };
        let take = rows * w;
        let (coverage_head, coverage_tail) = std::mem::take(&mut rest_coverage).split_at_mut(take);
        rest_coverage = coverage_tail;
        bands.push(WarpBand {
            y0,
            rgb: split(&mut rest_rgb, take * 3),
            weight: split(&mut rest_weight, take),
            valid: split(&mut rest_valid, take),
            coverage: coverage_head,
            donor: split(&mut rest_donor, take),
        });
    }
    bands
}

/// CPU warp of the canvas rect `(x0, y0, w, h)` into zeroed buffers of
/// that rect. Every stored value depends only on the canvas pixel (the
/// warp grid and its cell checks are canvas-aligned, the seam memo is
/// render-wide), so a tile warped directly and a tile copied out of
/// warped blocks hold the same bytes.
#[allow(clippy::too_many_arguments)]
pub(super) fn warp_rect_cpu(
    ctx: &TileLoopCtx<'_>,
    (work_x0, work_y0, work_w, work_h): (u32, u32, u32, u32),
    image_tiles_rgb: &mut [Vec<f32>],
    weight_tiles: &mut [Vec<f32>],
    validity_tiles: &mut [Vec<u8>],
    coverage: &mut [u8],
    donor_valid: &mut [Vec<u8>],
    parallel: bool,
) -> Result<(), Error> {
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
        seam_reach,
        seam_align,
        blend_priority_factors,
        effective_seam,
        gradient_post,
        n,
        out_w,
        out_h,
        legacy_view,
        has_localwarp,
        rot_inv,
        default_axis,
        depth_hints,
        parallax_px,
        ..
    } = *ctx;
    let output_dir = |x: u32, y: u32| {
        if legacy_view {
            world_direction_for_output(editor.projection, out_w, out_h, x, y)
        } else {
            world_direction_for_output_with_editor(editor, &rot_inv, x, y)
        }
    };
    let bent_dir = |bend: &crate::render::seam_align::Bend, x: u32, y: u32| {
        let (x, y) = bend.source_of(x, y);
        if legacy_view {
            world_direction_for_output_f64(editor.projection, out_w, out_h, x, y)
        } else {
            world_direction_for_output_with_editor_f64(editor, &rot_inv, x, y)
        }
    };
    let needed = |i: usize| {
        seam_reach.is_none_or(|reach| reach.needs_in(i, (work_x0, work_y0, work_w, work_h)))
    };
    // Coarse-grid warp (render::warp_grid): interpolate source
    // coordinates between exactly projected canvas-aligned nodes.
    // Needs a per-image map that depends only on the output pixel:
    // no localwarp displacement, no per-pixel parallax plane axis.
    let warp_grid = (!has_localwarp && !parallax_px.is_some_and(|p| p.enabled())).then(|| {
        crate::render::warp_grid::WarpGrid::build_subset(
            &crate::render::warp_grid::WarpGridInputs {
                rots,
                cameras,
                dims,
                plane_axis: default_axis.as_str(),
            },
            n,
            needed,
            work_x0,
            work_y0,
            work_w,
            work_h,
            out_w,
            out_h,
            output_dir,
        )
    });
    // Per-image vignetting parameters and radius constants, looked
    // up once per tile instead of per pixel and image (same values).
    let vignette_per_image: Vec<
        Option<(
            crate::photometric::vignetting::VignettingParams,
            crate::photometric::vignetting::RadiusNorm,
        )>,
    > = (0..n)
        .map(|i| {
            let params = vignetting?.vignetting_for_image(i)?;
            let (img_w, img_h) = dims[i];
            Some((
                params,
                crate::photometric::vignetting::RadiusNorm::new(&cameras[i], img_w, img_h),
            ))
        })
        .collect();
    let sample_gains: Vec<SampleGain> = (0..n)
        .map(|i| SampleGain::new(gains, i, sources[i].clips_at_white()))
        .collect();
    // Images the grid rules out for the whole tile (every cell Skip)
    // never yield a sample; dropping them once per tile instead of
    // testing them at every pixel leaves the samples unchanged.
    let tile_images: Vec<usize> = (0..n)
        .filter(|&i| needed(i) && warp_grid.as_ref().is_none_or(|grid| grid.samples_image(i)))
        .collect();
    // The per-sample body, shared by both loop orders below. It
    // writes only pixel `p` of each tile, so the visiting order of
    // (pixel, image) pairs does not change the result.
    let sample_into = |band: &mut WarpBand<'_>,
                       i: usize,
                       ox: u32,
                       oy: u32,
                       wx: u32,
                       wy: u32,
                       sx: f64,
                       sy: f64|
     -> Result<(), Error> {
        let (img_w, img_h) = dims[i];
        let (exclude, include) = mask_weights_or_zero(masks, i, img_w, img_h, sx, sy)?;

        if params.mask_behavior == MaskBehavior::Transparent && exclude >= 0.999 {
            return Ok(());
        }

        // A forced seam only applies when a seam map was actually
        // built by the caller; otherwise fall back to feather
        // weights (degenerate caller, not a broken render).
        let seam_active = effective_seam == SeamEnable::On && seam.is_some();
        let mut w = if seam_active {
            seam_weight_for_output_pixel_shared(
                SeamEnable::On,
                seam,
                i as u16,
                ox,
                oy,
                seam_memo,
                u32::from(!gradient_post) * DEFAULT_TRANSITION_RADIUS_PX,
            )
        } else {
            feather_weight(img_w, img_h, sx, sy) as f32
        };

        // Red excludes, green prefers (red wins when both are set).
        w = mask_adjusted_weight(w, exclude, include, params.mask_behavior);

        // Blend Priority (seam finding off): the
        // crossfade share scales by blend_priority/100, applied
        // after the mask adjustment so the green-preference
        // floor lives in feather space and the priority scales
        // the final share. Fusion scores (computed below from
        // these weights) still multiply the crossfade, and the
        // feather-radius softening passes the constant factor
        // through linearly.
        if !seam_active {
            if let Some(factors) = blend_priority_factors.as_ref() {
                w *= factors[i];
            }
        }

        // Gradient ownership-fallback validity (gradient_post
        // only): a sample is usable iff the projection lands
        // inside the source — the bilinear samplers return
        // black for out-of-bounds coordinates, so recording an
        // out-of-bounds "sample" would poison the staged
        // composite with a fake black pixel. Under the hard
        // cut such a pixel previously rendered black (or, when
        // the projection failed outright, transparent) with no
        // repair; the post-loop fallback now promotes a
        // covering neighbor's valid sample instead. Valid
        // zero-weight samples are kept as donors with an exact
        // zero blend weight.
        //
        // Coverage convention (blend::mod docs): in EVERY
        // mode a sample is stored for every covered pixel —
        // also where the blend weight is 0 (non-owner under
        // the seam crossfade, blend priority 0, seam_only
        // mask) — so the multiband/pyramid plates hold real
        // content over each image's full coverage instead of
        // an artificial content→black step at the weight
        // support boundary. The blend weight stays exact 0
        // there; `validity_tiles` records "sample present" for
        // the blenders (softening clip + fusion-score
        // contrast), and `coverage` keeps its historical
        // meaning (a weighted contributor exists) so hole
        // semantics are unchanged. narrows "covered":
        // source alpha ≤ ALPHA_MIN_COVERAGE is NOT a sample
        // (see the store site below).
        if gradient_post {
            let sample_in_bounds =
                sx >= 0.0 && sy >= 0.0 && sx <= f64::from(img_w - 1) && sy <= f64::from(img_h - 1);
            if !sample_in_bounds {
                return Ok(());
            }
            // A fully red-masked sample must not become a
            // repair donor either: the ownership fallback
            // promotes donors into the composite, which would
            // smuggle an excluded image's pixels back in
            // (transparent mode already skipped these above;
            // seam_only mode only zeroes the weight).
            if exclude >= 0.999 {
                return Ok(());
            }
        }

        let (sampled, src_alpha) =
            sources[i].sample_bilinear_linear_rgba(sx, sy, params.color_policy.input_decode);

        // Source alpha is coverage (blend::mod docs): at
        // or below the threshold the pixel is NOT a sample —
        // nothing is stored (the plate keeps its zero-fill:
        // garbage RGB under transparency must never become
        // pyramid content or a gradient donor), validity and
        // coverage are untouched, exactly as if the
        // projection had missed the source.
        if !crate::sample::alpha_is_coverage(src_alpha) {
            return Ok(());
        }
        // Weights-only model: the alpha enters exactly once,
        // as a multiplier on the effective blend weight (the
        // plate stays straight). Opaque sources sample alpha
        // == 1.0 exactly, so this multiply is exact and the
        // render is byte-identical to the previous behavior.
        w *= src_alpha;

        // Apply vignetting correction
        let mut rgb = sampled;
        if let Some((vig_params, radius)) = &vignette_per_image[i] {
            rgb = apply_vignetting_correction(rgb, *vig_params, radius.at(sx, sy));
        }

        rgb = sample_gains[i].apply(sampled, rgb);

        let p = ((wy - band.y0) as usize) * (work_w as usize) + (wx as usize);
        let bi = p * 3;
        band.rgb[i][bi] = rgb[0];
        band.rgb[i][bi + 1] = rgb[1];
        band.rgb[i][bi + 2] = rgb[2];
        if w <= 1e-6 {
            // Zero-weight sample: keep it (pyramid content +
            // softening-validity donor), force the blend
            // weight to exact zero. A seam_only fully-excluded
            // sample is stored but is NOT a softening donor
            // (the mask excludes the image's contribution
            // there); transparent mode never reaches this
            // point for those pixels.
            band.weight[i][p] = 0.0;
            if !(params.mask_behavior == MaskBehavior::SeamOnly && exclude >= 0.999) {
                band.valid[i][p] = 1;
            }
        } else {
            band.weight[i][p] = w;
            band.valid[i][p] = 1;
            band.coverage[p] = 1;
        }
        if gradient_post {
            band.donor[i][p] = 1;
            band.coverage[p] = 1;
        }
        Ok(())
    };
    if let Some(grid) = warp_grid.as_ref() {
        // Cell-major order (2026-12-09 render-speed work): each image's
        // mode and corner nodes are read once per 8x8 grid cell
        // instead of per pixel, and a skipped image skips the whole
        // cell. Same coordinates as `source_xy_at` per pixel
        // (`cell_major_lookup_matches_the_pixel_lookup`).
        let cols = grid.locate_columns(work_x0, work_w);
        let rows = grid.locate_rows(work_y0, work_h);
        let runs = |located: &[(u32, f64)]| {
            let mut out: Vec<(u32, std::ops::Range<u32>)> = Vec::new();
            for (k, &(cell, _)) in located.iter().enumerate() {
                match out.last_mut() {
                    Some((last, range)) if *last == cell => range.end = k as u32 + 1,
                    _ => out.push((cell, k as u32..k as u32 + 1)),
                }
            }
            out
        };
        let (col_runs, row_runs) = (runs(&cols), runs(&rows));
        // 2026-12-09: each run of grid rows writes only its own
        // pixel rows, so the runs are warped in parallel over split
        // row slices of the tile buffers. Errors keep their order
        // (the first failing run in row order wins).
        use rayon::prelude::*;
        let bands = split_warp_bands(
            image_tiles_rgb,
            weight_tiles,
            validity_tiles,
            coverage,
            donor_valid,
            work_w,
            row_runs.iter().map(|(_, ys)| ys.start),
        );
        let warp_band = |(mut band, (cj, ys)): (
            WarpBand<'_>,
            &(u32, std::ops::Range<u32>),
        )|
         -> Result<(), Error> {
                let band = &mut band;
                // Exact output directions, memoized per pixel of the cell
                // across images (the pixel-major loop's `wdir_memo`).
                let mut wdir_memo: Vec<Option<nalgebra::Vector3<f64>>> = Vec::new();
                for (ci, xs) in &col_runs {
                    let run_w = xs.len();
                    wdir_memo.clear();
                    wdir_memo.resize(run_w * ys.len(), None);
                    for &i in &tile_images {
                        let mut cell = grid.cell(i, *ci, *cj);
                        let (x, y) = (work_x0 + xs.start, work_y0 + ys.start);
                        if cell.skips()
                            || seam_reach.is_some_and(|reach| !reach.needs(i, x, y))
                        {
                            continue;
                        }
                        let (img_w, img_h) = dims[i];
                        let bend = seam_align.and_then(|align| align.cell(i, x, y));
                        if let Some(bend) = &bend {
                            cell = cell.moved(bend.corners(out_w, out_h).map(|(x, y)| {
                                crate::render::project_world_dir_to_pixel_unbounded(
                                    &rots[i],
                                    &cameras[i],
                                    img_w,
                                    img_h,
                                    bent_dir(bend, x, y),
                                    default_axis.as_str(),
                                )
                            }));
                        }
                        for wy in ys.clone() {
                            let ty = rows[wy as usize].1;
                            let oy = work_y0 + wy;
                            for wx in xs.clone() {
                                let tx = cols[wx as usize].1;
                                let ox = work_x0 + wx;
                                let memo = &mut wdir_memo[(wy - ys.start) as usize * run_w
                                    + (wx - xs.start) as usize];
                                let projected =
                                    crate::render::warp_grid::WarpGrid::cell_source_xy(
                                        &cell,
                                        tx,
                                        ty,
                                        img_w,
                                        img_h,
                                        || {
                                            project_world_dir_to_pixel(
                                                &rots[i],
                                                &cameras[i],
                                                img_w,
                                                img_h,
                                                match &bend {
                                                    Some(bend) => bent_dir(bend, ox, oy),
                                                    None => *memo.get_or_insert_with(|| {
                                                        output_dir(ox, oy)
                                                    }),
                                                },
                                                default_axis.as_str(),
                                            )
                                        },
                                    );
                                let Some((sx, sy)) = projected else {
                                    continue;
                                };
                                sample_into(band, i, ox, oy, wx, wy, sx, sy)?;
                            }
                        }
                    }
                }
                Ok(())
            };
        // Blocks of the warp cache are warped serially: a rayon wait
        // inside the block's one-time init could steal a task that
        // waits on that same block.
        let results: Vec<Result<(), Error>> = if parallel {
            bands
                .into_par_iter()
                .zip(row_runs.par_iter())
                .map(warp_band)
                .collect()
        } else {
            bands
                .into_iter()
                .zip(row_runs.iter())
                .map(warp_band)
                .collect()
        };
        results.into_iter().collect::<Result<(), Error>>()?;
    } else {
        let mut bands = split_warp_bands(
            image_tiles_rgb,
            weight_tiles,
            validity_tiles,
            coverage,
            donor_valid,
            work_w,
            std::iter::once(0),
        );
        let band = &mut bands[0];
        for wy in 0..work_h {
            for wx in 0..work_w {
                let ox = work_x0 + wx;
                let oy = work_y0 + wy;

                // No-localwarp projection is identical for every image: compute it
                // once per output pixel instead of n times (trig-heavy), and
                // only when some image projects this pixel exactly.
                let mut wdir_memo: Option<nalgebra::Vector3<f64>> = None;
                let mut wdir_no_lw = || *wdir_memo.get_or_insert_with(|| output_dir(ox, oy));
                // The parallax plane axis is likewise a pure function of
                // the OUTPUT pixel (it never uses the localwarp
                // displacement): once per pixel instead of n times.
                let plane_axis = if warp_grid.is_some() {
                    default_axis
                } else {
                    crate::parallax::axis_for_output_pixel(
                        parallax_px,
                        default_axis,
                        ox,
                        oy,
                        out_w,
                        out_h,
                        depth_hints,
                    )
                };

                let grid_px = warp_grid.as_ref().map(|g| g.pixel(ox, oy));
                for &i in &tile_images {
                    if seam_reach.is_some_and(|reach| !reach.needs(i, ox, oy)) {
                        continue;
                    }
                    let (img_w, img_h) = dims[i];
                    let projected = if let (Some(grid), Some(px)) =
                        (warp_grid.as_ref(), grid_px.as_ref())
                    {
                        grid.source_xy_at(px, i, img_w, img_h, || {
                            project_world_dir_to_pixel(
                                &rots[i],
                                &cameras[i],
                                img_w,
                                img_h,
                                wdir_no_lw(),
                                plane_axis.as_str(),
                            )
                        })
                    } else {
                        let wdir = if has_localwarp {
                            let (dx, dy) = params
                                .localwarp
                                .as_ref()
                                .and_then(|lw| lw.get(i as u32))
                                .map(|m| m.disp_at(ox as f64, oy as f64))
                                .unwrap_or((0.0, 0.0));
                            let x = (ox as f64) + dx;
                            let y = (oy as f64) + dy;
                            if legacy_view {
                                world_direction_for_output_f64(
                                    editor.projection,
                                    out_w,
                                    out_h,
                                    x,
                                    y,
                                )
                            } else {
                                world_direction_for_output_with_editor_f64(editor, &rot_inv, x, y)
                            }
                        } else {
                            wdir_no_lw()
                        };
                        project_world_dir_to_pixel(
                            &rots[i],
                            &cameras[i],
                            img_w,
                            img_h,
                            wdir,
                            plane_axis.as_str(),
                        )
                    };
                    let Some((sx, sy)) = projected else {
                        continue;
                    };

                    sample_into(band, i, ox, oy, wx, wy, sx, sy)?;
                }
            }
        }
    }
    Ok(())
}
