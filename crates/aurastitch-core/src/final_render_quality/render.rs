//! The render itself: decides how to blend and tile, then runs the tiles.

use std::collections::BTreeMap;

use image::DynamicImage;

use crate::photometric::exposure::ExposureResult;
use crate::photometric::vignetting::VignettingResult;
use crate::render::MaskImage;
use crate::seam::SeamMap;
use crate::types::CameraPose;
use crate::Error;

use super::context::{
    is_plain_view, plain_seam, warp_frames, PreparedSources, RenderInputs, TileLoopCtx,
    TileProgress,
};
use super::detail_pass::DetailComposite;
use super::diagnostics::QualityRenderDiagnostics;
use super::gpu_setup::{decide_gpu_warp, GpuStart};
#[cfg(feature = "gpu")]
use super::gpu_stages::reset_gpu_tile_counters_for_cpu_rerun;
use super::gpu_stages::GpuStages;
use super::gradient_pass::{correct_gradient_seams, GradientSeamStaging, GradientTileShared};
use super::output::QualityOutput;
use super::params::{QualityRenderParams, SeamEnable};
use super::plan::{BlendPlan, TilePlan};
use super::sample_weight::SeamOwnerMemo;
use super::tile::{capture_highlight_boost_enabled, capture_highlight_offsets};
use super::tile_loop::{TileLoop, TileSinks};
use super::tiling::{wide_halo_tile_size, RenderTileId, TileGrid, TileSelection};

/// Shared gate condition of the hole-area analysis: identical
/// in every render inner and in
/// [`compute_hole_area_staging_with_cancel`], so the analysis provably
/// activates for exactly the same parameter set everywhere.
fn hole_area_gate_active(params: &QualityRenderParams) -> bool {
    params.hole_fill.mode == crate::fill::HoleFillMode::Diffuse
        && params.hole_fill.max_area > 0
        && params.hole_fill.max_area < u32::MAX
}

/// Run the full-canvas hole-area analysis pass STANDALONE:
/// the schedule-ordered coverage-only pass over ALL chunks plus the bounded
/// classification — exactly the machinery the render inners use for their
/// in-render `Auto` analysis, so a caller (e.g. the preview tier) can cache
/// a staging that provably agrees with the final render's eligibility.
///
/// - The pass renders each work tile with [`crate::render::NullTiledOutput`]
///   in `Record` mode (coverage final right after sampling; nothing is
///   committed) and then classifies under `params.hole_fill.max_area`.
/// - `cancel` is threaded to BOTH the per-chunk render loop AND the
///   classification (which polls between components, per BFS wavefront and
///   during verdict assignment). Cancellation propagates as
///   [`Error::Cancelled`]; a cancelled staging is reset by the classifier
///   and never published.
/// - [`crate::fill::area::HoleAreaAnalysis::GateInactive`] is returned when
///   the area gate is inactive for these params (fill off, `max_area == 0`,
///   or `u32::MAX`) — callers fall back to
///   [`crate::fill::area::HoleAreaSource::ReachOnly`].
/// - `exposure`/`seam`/`vignetting` are the caller's blend inputs: the
///   seam weights feed the coverage convention (a zero-weight sample is not
///   a coverage donor), so the staging is a function of the SAME inputs the
///   render consults — pass what the paired render would pass.
#[allow(clippy::too_many_arguments)]
pub fn compute_hole_area_staging_with_cancel(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> Result<crate::fill::area::HoleAreaAnalysis, Error> {
    if !hole_area_gate_active(params) {
        return Ok(crate::fill::area::HoleAreaAnalysis::GateInactive);
    }
    let (out_w, out_h) = editor.output_size();
    let mut staging = crate::fill::area::HoleAreaStaging::try_new(out_w, out_h).map_err(|e| {
        Error::InvalidControlPoints {
            message: format!("hole-area staging: {e}"),
        }
    })?;
    render_quality_to_output_inner(
        images,
        cameras,
        editor,
        masks,
        params,
        QualityOutput::Rgba8(&mut crate::render::NullTiledOutput),
        exposure,
        seam,
        vignetting,
        None,
        None,
        cancel,
        true,
        None,
        None,
        crate::fill::area::HoleAreaSource::Record(&mut staging),
    )?;
    staging
        .classify_with_cancel(
            params.hole_fill.max_area,
            cancel.map(|c| c as &dyn Fn() -> bool),
        )
        .map_err(|_| Error::Cancelled)?;
    Ok(crate::fill::area::HoleAreaAnalysis::Staged(staging))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_quality_to_output_inner(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &crate::panorama::EditorState,
    masks: &BTreeMap<u32, MaskImage>,
    params: &QualityRenderParams,
    mut output: QualityOutput<'_>,
    exposure: Option<&ExposureResult>,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
    tile_order: Option<&[RenderTileId]>,
    cancel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    init_output: bool,
    mut diagnostics: Option<&mut QualityRenderDiagnostics>,
    // Observation only: (tiles completed, tiles scheduled) reported between
    // chunk iterations. Never influences render output or ordering.
    mut tile_progress: TileProgress<'_>,
    // Hole-area eligibility source (fill/area.rs). The u8 inner is the
    // analysis host: `Auto` runs the coverage-only analysis pass here (this
    // same function in `Record` mode) when the area gate is active; the
    // wide-precision inners delegate their `Auto` to this function.
    hole_area: crate::fill::area::HoleAreaSource<'_>,
) -> Result<(), Error> {
    let wide = output.is_wide();
    if images.is_empty() || cameras.is_empty() {
        return Err(Error::InvalidControlPoints {
            message: "need at least one image and camera".to_string(),
        });
    }
    let inputs = RenderInputs {
        images,
        cameras,
        editor,
        masks,
        params,
        exposure,
        seam,
        vignetting,
    };
    let (seam_w, seam_h) = seam.map(|s| s.dimensions()).unwrap_or((0, 0));
    let mut seam_memo = SeamOwnerMemo::new(seam_w, seam_h);
    let parallax_px = inputs.parallax();
    if images.len() != cameras.len() {
        return Err(Error::InvalidControlPoints {
            message: format!(
                "images/cameras length mismatch: {} vs {}",
                images.len(),
                cameras.len()
            ),
        });
    }
    let (out_w, out_h) = editor.output_size();
    if out_w == 0 || out_h == 0 {
        return Err(Error::InvalidControlPoints {
            message: "output size must be non-zero".to_string(),
        });
    }

    // Hole-area eligibility (fill/area.rs): the area rule is a full-canvas
    // property, so `Auto` runs the schedule-ordered analysis pass through
    // the shared standalone helper (`compute_hole_area_staging_with_cancel`
    // — this same function in `Record` mode over ALL chunks (subsets/
    // filters ignored), then the bounded classification with the cancellation
    // callback threaded through both the per-chunk loop and the classifier).
    // The staging is recomputed deterministically every render, which keeps
    // interrupted/resumed renders consistent without checkpoint schema
    // changes. `max_area == 0` disables filling entirely and `u32::MAX`
    // disables the area limit, so both skip the analysis pass.
    let analysis_staging: crate::fill::area::HoleAreaStaging;
    let (hole_area_resolved, hole_area_recorder) = match hole_area {
        crate::fill::area::HoleAreaSource::Auto if hole_area_gate_active(params) => {
            match compute_hole_area_staging_with_cancel(
                images, cameras, editor, masks, params, exposure, seam, vignetting, cancel,
            )? {
                crate::fill::area::HoleAreaAnalysis::Staged(staging) => {
                    analysis_staging = staging;
                    (
                        crate::fill::area::HoleAreaSource::Staged(&analysis_staging),
                        None,
                    )
                }
                crate::fill::area::HoleAreaAnalysis::GateInactive => {
                    // Unreachable: this branch is gated on the same
                    // condition the helper checks; treat as reach-only.
                    (crate::fill::area::HoleAreaSource::ReachOnly, None)
                }
            }
        }
        crate::fill::area::HoleAreaSource::Auto => {
            // Area gate inactive (fill off, max_area 0 or u32::MAX): the
            // reach rule alone applies.
            (crate::fill::area::HoleAreaSource::ReachOnly, None)
        }
        crate::fill::area::HoleAreaSource::Staged(s) => {
            (crate::fill::area::HoleAreaSource::Staged(s), None)
        }
        crate::fill::area::HoleAreaSource::ReachOnly => {
            (crate::fill::area::HoleAreaSource::ReachOnly, None)
        }
        crate::fill::area::HoleAreaSource::Record(staging) => {
            (crate::fill::area::HoleAreaSource::ReachOnly, Some(staging))
        }
    };
    // Per-pixel area eligibility consult for the fill gate: the tile body
    // rebuilds this closure from `hole_area_resolved` (shared via the
    // TileLoopCtx) so parallel workers do not capture caller closures.

    let n = images.len().min(cameras.len());
    let prepared = PreparedSources::new(&inputs)?;
    let PreparedSources {
        rots,
        dims,
        gains,
        external_layers,
        sources,
        default_axis,
        depth_hints,
    } = &prepared;
    let default_axis = *default_axis;
    let external_layers_ref = (!external_layers.is_empty()).then_some(external_layers);

    output.start(init_output, out_w, out_h)?;

    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();

    let legacy_view = is_plain_view(editor);
    let has_localwarp = inputs.has_localwarp();
    let seam_frames = plain_seam(&inputs)
        .filter(|_| hole_area_recorder.is_none())
        .map(|seam| {
            let frames = warp_frames(&inputs, &prepared, &rot_inv, legacy_view);
            (seam, frames)
        });
    let seam_align = seam_frames
        .as_ref()
        .filter(|_| params.seam_align)
        .and_then(|(seam, frames)| crate::render::seam_align::SeamAlign::estimate(seam, n, frames));
    let gpu_supported = decide_gpu_warp(
        &inputs,
        matches!(output, QualityOutput::RgbF32(_)),
        legacy_view,
        seam_align.is_some(),
        &mut diagnostics,
    );
    let mut gpu_stages = GpuStages::default();

    let blend_plan = BlendPlan::new(&inputs, dims, wide)?;
    // Blend Priority share factors (None = neutral: no multiply
    // happens anywhere, keeping the legacy weight path byte-identical).
    let blend_priority_factors =
        QualityRenderParams::blend_priority_factors(params.blend_priorities.as_deref());
    let BlendPlan {
        effective_blend,
        effective_seam,
        feather_radius,
        gradient_post,
        auto_feather,
        auto_end,
        ..
    } = blend_plan;
    let gradient_staging = gradient_post.then(|| GradientSeamStaging::new(out_w, out_h));

    let highlight_offsets = if capture_highlight_boost_enabled(effective_blend, params)
        && hole_area_recorder.is_none()
    {
        capture_highlight_offsets(images, cameras, dims, masks, gains, params)?
    } else {
        Vec::new()
    };
    // Where capture passes get offsets of their own, the plates differ from the
    // frames as they are compared here.
    let seam_level = seam_frames
        .as_ref()
        .filter(|_| params.seam_level && !gradient_post && highlight_offsets.is_empty())
        .and_then(|(seam, frames)| {
            crate::render::seam_level::SeamLevel::estimate(
                seam,
                n,
                blend_plan.expanded_halo,
                frames.canvas_wraps(n, out_w, out_h),
                frames,
            )
        });
    // A wide low-texture/handoff halo makes the default tiles mostly halo
    // (VV-015: 448 px around 1024 px tiles, 3.5x overdraw). Such renders take
    // wider tiles, with fewer workers in flight (`render_workers_for`) and
    // the warp and blend parallel inside each tile (2026-12-09: VV-015
    // 32.3 -> 26.6 s cold). Bytes never depend on the tile size.
    let wide_tile_params;
    let params = match wide_halo_tile_size(
        params.tile_size,
        auto_end,
        blend_plan.expanded_halo,
        out_w,
        out_h,
    ) {
        Some(tile_size) => {
            wide_tile_params = QualityRenderParams {
                tile_size,
                ..params.clone()
            };
            &wide_tile_params
        }
        None => params,
    };
    let tile_plan = TilePlan::new(
        params,
        editor,
        &blend_plan,
        tile_filter,
        hole_area_recorder.is_some(),
    );
    let detail_store = tile_plan.detail_pass_a.as_deref().map(DetailComposite::new);
    let TilePlan {
        tile,
        raw_detail_radius,
        detail_support,
        workers: render_workers,
        max_work: (max_work_w, max_work_h),
        ..
    } = tile_plan;

    if let Some(diag) = diagnostics.as_deref_mut() {
        if let Some(g) = diag.gpu_warp.as_mut() {
            g.requested_pixels = max_work_w.saturating_mul(max_work_h);
        }
    }

    let blender = blend_plan.blender(wide);

    let mut gpu_start = GpuStart {
        inputs: &inputs,
        prepared: &prepared,
        blend: &blend_plan,
        tiles: &tile_plan,
        wide,
        stages: &mut gpu_stages,
        diagnostics: &mut diagnostics,
    };
    gpu_start.blend();
    gpu_start.pixel_stages();
    let grid = TileGrid::new(
        out_w,
        out_h,
        tile,
        tile_plan.halo,
        tile_plan.expanded_halo,
        auto_end,
    )?;
    let default_order;
    let order: &[RenderTileId] = match tile_order {
        Some(v) => v,
        None => {
            default_order = grid.row_major_order();
            &default_order
        }
    };

    let selection = TileSelection {
        grid: &grid,
        filter: tile_filter,
        detail_pass_a: tile_plan.detail_pass_a.as_deref(),
    };
    let progress_total = selection.progress_total(order);

    #[cfg(feature = "gpu")]
    if gpu_supported {
        gpu_start.warp();
    }
    #[cfg(not(feature = "gpu"))]
    let _ = gpu_supported;

    // The seam-weight memo is precomputed once (pure function of the seam
    // map; identical values to the historical lazy fills) so the workers can
    // share it immutably.
    if let Some(seam_map) = seam.filter(|_| effective_seam == SeamEnable::On && !gradient_post) {
        seam_memo.precompute(seam_map);
    }
    let seam_memo = seam_memo;

    let seam_reach = blend_plan.seam_reach(&inputs, n);

    let source_pixels: u64 = dims.iter().map(|&(w, h)| u64::from(w) * u64::from(h)).sum();
    let tile_ctx = TileLoopCtx {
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
        seam_memo: &seam_memo,
        seam_reach: seam_reach.as_ref(),
        seam_align: seam_align.as_ref(),
        blend_priority_factors: blend_priority_factors.as_deref(),
        effective_seam,
        effective_blend,
        gradient_post,
        n,
        out_w,
        out_h,
        tiles_x: grid.tiles_x,
        feather_radius,
        auto_feather,
        auto_end,
        highlight_offsets: &highlight_offsets,
        seam_level: seam_level.as_ref(),
        raw_detail_radius,
        detail_store: detail_store.as_ref(),
        legacy_view,
        has_localwarp,
        rot_inv,
        default_axis,
        depth_hints: depth_hints.as_ref(),
        parallax_px,
        hole_area: &hole_area_resolved,
        blender: blender.as_ref(),
        external_layers_ref,
    };

    let sinks = TileSinks {
        out: std::sync::Mutex::new(output),
        gradient: gradient_staging.map(|staging| {
            std::sync::Mutex::new(GradientTileShared {
                staging,
                staged: vec![false; grid.len()],
            })
        }),
        holes: hole_area_recorder.map(std::sync::Mutex::new),
    };
    let tile_loop = TileLoop {
        ctx: &tile_ctx,
        grid: &grid,
        order,
        sinks: &sinks,
        workers: render_workers,
        source_pixels,
        cancel,
        progress_total,
    };
    let outcome = {
        let gpu_mux = gpu_stages.share(&mut diagnostics);
        tile_loop.run(&selection, gpu_mux.as_ref(), &mut tile_progress)?
    };
    #[cfg(feature = "gpu")]
    if let Some(d) = diagnostics.as_deref_mut() {
        if outcome.cpu_rerun {
            reset_gpu_tile_counters_for_cpu_rerun(d);
        }
        // Without an active GPU stage no tile body sees the diagnostics, so
        // the CPU blend tiles are counted here; the same all-CPU render
        // reports the same `tiles_cpu` with one worker or several.
        if let (Some(tiles), Some(b)) = (outcome.cpu_tiles, d.gpu_blend.as_mut()) {
            b.tiles_cpu += tiles as u64;
        }
    }

    tile_loop.run_detail_pass(&selection, tile, detail_support, &mut tile_progress)?;
    if let Some(gradient) = sinks.gradient {
        let gradient = gradient
            .into_inner()
            .expect("gradient staging mutex poisoned");
        correct_gradient_seams(
            gradient,
            &tile_ctx,
            &grid,
            order,
            &sinks.out,
            &mut tile_progress,
        )?;
    }

    if let Some(diag) = diagnostics {
        if let Some(g) = diag.gpu_warp.as_mut() {
            g.used = outcome.used_gpu;
        }
    }

    Ok(())
}
