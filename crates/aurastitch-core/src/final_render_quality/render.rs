//! The render itself: decides how to blend and tile, then runs the tiles.

use std::collections::BTreeMap;

use image::{DynamicImage, GenericImageView as _};

use crate::blend::{
    feather::FeatherBlender,
    multiband::{CoarseFeatherBlender, MultiBandBlender},
};
use crate::photometric::clip::SampleGain;
use crate::photometric::exposure::{ExposureResult, ImageGain};
use crate::photometric::vignetting::VignettingResult;
use crate::render::{camera_rotation_matrix, MaskImage, RenderChunkSchedule};
use crate::seam::{SeamMap, DEFAULT_TRANSITION_RADIUS_PX};
use crate::types::{CameraPose, Projection};
use crate::Error;

use super::context::TileLoopCtx;
use super::detail_pass::*;
use super::diagnostics::*;
use super::gpu_setup::*;
use super::gpu_stages::*;
use super::gradient_pass::{GradientSeamStaging, GradientTileShared};
use super::output::{
    encode_rgb_to_f32, encode_rgb_to_u8, finish_tile_rgba8, QualityOutput, TileWindow,
};
use super::params::*;
use super::sample_weight::{masks_have_green_preference, validate_mask_dimensions, SeamOwnerMemo};
use super::tile::{capture_highlight_boost_enabled, capture_highlight_offsets, render_tile_rgba8};
use super::tiling::*;
use super::warp_cache::WarpBlockCache;

/// A one-thread rayon pool on the calling thread: parallel iterators run
/// inside its `install` execute inline, without the shared pool.
fn inline_rayon_pool() -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .use_current_thread()
        .build()
        .ok()
}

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
    mut tile_progress: Option<&mut dyn FnMut(usize, usize)>,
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
    let (seam_w, seam_h) = seam.map(|s| s.dimensions()).unwrap_or((0, 0));
    let mut seam_memo = SeamOwnerMemo::new(seam_w, seam_h);
    let parallax_px: Option<&crate::parallax::ParallaxSettingsV1> =
        params.parallax.enabled().then_some(&params.parallax);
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
    let rots: Vec<nalgebra::Matrix3<f64>> =
        cameras.iter().take(n).map(camera_rotation_matrix).collect();
    let dims: Vec<(u32, u32)> = images.iter().map(|img| img.dimensions()).collect();
    validate_mask_dimensions(masks, &dims)?;

    let gains: Vec<ImageGain> = exposure
        .map(|e| e.gains.clone())
        .unwrap_or_else(|| vec![ImageGain::default(); n]);

    // Preload any external patch layers once for the whole render.
    let external_layers = match crate::patch::preload_external_layers_for_patches(&params.patches) {
        Ok(v) => v,
        Err(e) => {
            return Err(Error::InvalidControlPoints {
                message: format!("patch preload failed: {e}"),
            });
        }
    };
    let external_layers_ref = (!external_layers.is_empty()).then_some(&external_layers);

    // Wide-precision sources: sampled decode-first to scene-linear, so 16-bit
    // and float inputs keep their precision through warp/blend.
    let sources: Vec<crate::sample::SampleImage> = images
        .iter()
        .map(crate::sample::SampleImage::from_dynamic)
        .collect();

    // Optional depth/plane hints. This is low-res and deterministic.
    let default_axis = crate::parallax::PlaneAxis::from_axis_str(&params.viewpoint_plane_axis);
    let depth_hints = if params.parallax.enabled()
        && params.parallax.mode_is_auto()
        && params.parallax.depth_hints.enabled
    {
        crate::parallax::estimate_depth_hint_axis_map(
            images,
            cameras,
            editor,
            masks,
            &gains,
            &params.parallax.depth_hints,
            params.color_policy.input_decode,
        )
    } else {
        None
    };

    if init_output {
        output
            .init(out_w, out_h)
            .map_err(|e| Error::InvalidControlPoints {
                message: format!("output init failed: {e}"),
            })?;
    } else {
        match output.dimensions() {
            Some((w, h)) if w == out_w && h == out_h => {}
            Some((w, h)) => {
                return Err(Error::InvalidControlPoints {
                    message: format!(
                        "output dimensions mismatch: got {w}x{h} expected {out_w}x{out_h}"
                    ),
                });
            }
            None => {
                return Err(Error::InvalidControlPoints {
                    message: "output not initialized".to_string(),
                });
            }
        }
    }

    let rot_inv = crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
        editor.global_yaw_deg,
        editor.global_pitch_deg,
        editor.global_roll_deg,
    )
    .transpose();

    let settings = editor.projection_settings_clamped();
    let settings_inactive = settings.equirectangular_compression == 0.0
        && settings.cylindrical_compression == 0.0
        && settings.mercator_compression == 0.0
        && settings.vedutismo_compression == 0.0;

    let legacy_view = editor.global_yaw_deg == 0.0
        && editor.global_pitch_deg == 0.0
        && editor.global_roll_deg == 0.0
        && editor.view_offset_u == 0.0
        && editor.view_offset_v == 0.0
        && editor.crop_rect.is_none()
        && settings_inactive
        && editor.projection != Projection::Rectilinear;
    let has_localwarp = params.localwarp.as_ref().is_some_and(|lw| !lw.is_empty());
    let seam_align = seam
        .filter(|seam| {
            params.seam_align
                && seam.dimensions() == (out_w, out_h)
                && effective_seam_enabled(params.zero_overlap, params.blend, params.seam)
                    == SeamEnable::On
                && !params.exposure_fusion
                && !has_localwarp
                && parallax_px.is_none()
                && hole_area_recorder.is_none()
        })
        .and_then(|seam| {
            crate::render::seam_align::SeamAlign::estimate(
                seam,
                n,
                &crate::render::seam_align::WarpFrames {
                    editor,
                    legacy_view: legacy_view.then_some((out_w, out_h)),
                    rot_inv: &rot_inv,
                    rots: &rots,
                    cameras,
                    dims: &dims,
                    plane_axis: default_axis.as_str(),
                    sources: &sources,
                    input_decode: params.color_policy.input_decode,
                    gains: (0..n)
                        .map(|i| SampleGain::new(&gains, i, sources[i].clips_at_white()))
                        .collect(),
                    vignetting: (0..n)
                        .map(|i| {
                            let params = vignetting?.vignetting_for_image(i)?;
                            Some((
                                params,
                                crate::photometric::vignetting::RadiusNorm::new(
                                    &cameras[i],
                                    dims[i].0,
                                    dims[i].1,
                                ),
                            ))
                        })
                        .collect(),
                    masks,
                },
            )
        });
    let nonopaque_sources = params.gpu && images.iter().any(has_nonopaque_pixels);
    let gpu_supported = params.gpu
        // The float output has no GPU surface (its radiance goldens stay
        // byte-exact CPU); the 8-bit and 16-bit outputs may warp on the GPU.
        && !matches!(output, QualityOutput::RgbF32(_))
        && editor.projection == Projection::Spherical
        && legacy_view
        && !has_localwarp
        && seam_align.is_none()
        && cameras.iter().all(|c| c.translation.is_none())
        // The GPU warp uploads 8-bit textures; keep CPU (wide sources) as the
        // reference for 16-bit/float inputs instead of silently quantizing.
        && !images
            .iter()
            .any(crate::sample::dynamic_image_needs_wide_source)
        // Hardware interpolation does not alpha-weight RGB like the CPU sampler.
        && !nonopaque_sources
        // The GPU path quantizes masks to 8-bit exclusion only; green
        // preference weights must run on the CPU or the parity gate bails.
        && (params.mask_behavior != MaskBehavior::Transparent
            || !masks_have_green_preference(masks));

    // GPU upload still needs 8-bit buffers; the wide-source guard in
    // `gpu_supported` guarantees the conversion is lossless (8-bit inputs).
    #[cfg(feature = "gpu")]
    let rgba: Option<Vec<image::RgbaImage>> =
        gpu_supported.then(|| images.iter().map(|i| i.to_rgba8()).collect());

    if let Some(diag) = diagnostics.as_deref_mut() {
        let mut g = GpuWarpDiagnostics {
            requested: params.gpu,
            supported: gpu_supported,
            enabled: false,
            used: false,
            requested_device_id: params.gpu_device_id.clone(),
            vram_cap_bytes: params.vram_cap_bytes,
            ..Default::default()
        };
        // These match the core GPU warp planner constants.
        g.per_dispatch_fixed_bytes = 1024 * 1024;
        g.per_pixel_bytes = 32;
        g.max_dispatch_pixels = u32::MAX;
        if params.gpu && !gpu_supported {
            g.fallback_reason = Some(if editor.projection != Projection::Spherical {
                "gpu warp unsupported: projection is not spherical".to_string()
            } else if !legacy_view {
                "gpu warp unsupported: editor view/crop active".to_string()
            } else if has_localwarp {
                "gpu warp unsupported: localwarp enabled".to_string()
            } else if seam_align.is_some() {
                "gpu warp unsupported: frames are bent along the seams".to_string()
            } else if cameras.iter().any(|c| c.translation.is_some()) {
                "gpu warp unsupported: camera translation present".to_string()
            } else if images
                .iter()
                .any(crate::sample::dynamic_image_needs_wide_source)
            {
                "gpu warp unsupported: inputs need >8-bit precision".to_string()
            } else if nonopaque_sources {
                "gpu warp unsupported: source alpha requires CPU interpolation".to_string()
            } else {
                "gpu warp unsupported: unknown".to_string()
            });
        }
        diag.gpu_warp = Some(g);
    }

    #[cfg(feature = "gpu")]
    let mut gpu_warp: Option<PhaseEGpuWarp> = None;
    #[cfg(feature = "gpu")]
    let mut gpu_cached_inputs: Option<Vec<aurastitch_gpu::warp::WarpInput>> = None;
    #[cfg(feature = "gpu")]
    let mut gpu_masks_u8: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    #[cfg(feature = "gpu")]
    let mut gpu_max_dispatch_pixels: u32 = u32::MAX;
    #[cfg(feature = "gpu")]
    let mut gpu_parity_checked: bool = false;

    #[cfg(not(feature = "gpu"))]
    if gpu_supported {
        tracing::warn!("--gpu on requested, but this build lacks `aurastitch-core/gpu`; using CPU");
        if let Some(diag) = diagnostics.as_deref_mut() {
            if let Some(g) = diag.gpu_warp.as_mut() {
                g.fallback_reason = Some("gpu feature not enabled in this build".to_string());
            }
        }
    }

    let levels = params
        .multiband_levels
        .unwrap_or_else(|| auto_multiband_levels(cameras, &dims, out_w, out_h));

    // Zero-overlap mode: force feather blender (no smearing) and a seam (see
    // effective_seam_enabled). Shared helper so all three render loops and the
    // panorama entry point cannot drift.
    let (effective_blend, feather_radius) =
        effective_zero_overlap_blend(params.zero_overlap, params.blend, params.feather_radius);
    let effective_seam = effective_seam_enabled(params.zero_overlap, params.blend, params.seam);
    // Blend Priority share factors (None = neutral: no multiply
    // happens anywhere, keeping the legacy weight path byte-identical).
    let blend_priority_factors =
        QualityRenderParams::blend_priority_factors(params.blend_priorities.as_deref());
    // Gradient-seam mode (prototype): the composite is the same hard cut as
    // zero-overlap; the correction field is solved and applied after the
    // tile loop (staging below). Requires the full in-memory tile set.
    if wide && effective_blend == BlendMode::GradientSeam {
        return Err(Error::InvalidControlPoints {
            message: "gradient seam blending requires the in-memory RGBA8 render path \
                      (8-bit outputs only for the prototype)"
                .to_string(),
        });
    }
    let (effective_blend, feather_radius, gradient_post) =
        effective_gradient_seam_composite(effective_blend, feather_radius);
    let mut gradient_staging = gradient_post.then(|| GradientSeamStaging::new(out_w, out_h));

    let auto_feather = low_texture_feather_radius(params, out_w, out_h);
    let halo = match effective_blend {
        BlendMode::Multiband
        | BlendMode::MultibandShadowLimit
        | BlendMode::MultibandCoarseFeather
        | BlendMode::MultibandLowTexture { .. } => halo_for_levels(levels),
        BlendMode::Feather => 0,
        // GradientSeam folds to a radius-0 hard cut above.
        BlendMode::GradientSeam => 0,
    };
    let auto_end = low_texture_feather_end(params.blend, out_h, halo, auto_feather);
    let highlight_offsets = if capture_highlight_boost_enabled(effective_blend, params)
        && hole_area_recorder.is_none()
    {
        capture_highlight_offsets(images, cameras, &dims, masks, &gains, params)?
    } else {
        Vec::new()
    };
    let pyramid_halo = halo;
    let coarse_feather = coarse_feather_radius(effective_blend, out_w, out_h);
    let expanded_halo = extend_low_texture_halo(halo, auto_feather.max(coarse_feather));
    // A wide low-texture/handoff halo makes the default tiles mostly halo
    // (VV-015: 448 px around 1024 px tiles, 3.5x overdraw). Such renders take
    // wider tiles, with fewer workers in flight (`render_workers_for`) and
    // the warp and blend parallel inside each tile (2026-12-09: VV-015
    // 32.3 -> 26.6 s cold). Bytes never depend on the tile size.
    let wide_tile_params;
    let params = match wide_halo_tile_size(params.tile_size, auto_end, expanded_halo, out_w, out_h)
    {
        Some(tile_size) => {
            wide_tile_params = QualityRenderParams {
                tile_size,
                ..params.clone()
            };
            &wide_tile_params
        }
        None => params,
    };
    let halo = halo.max(u32::from(feather_radius));
    // Diffuse hole fill needs cross-tile context of its own: the Jacobi
    // diffusion runs per work tile, so with the Feather default halo of 0 a
    // hole straddling a tile boundary is filled independently on each side
    // from disjoint valid-pixel sets — a visible rectangular seam through
    // the filled region. A context halo gives neighboring tiles shared
    // boundary conditions. The halo is derived from the iteration count
    // (`fill::context_halo_for_iterations`) so the truncated-boundary
    // influence on committed pixels stays below the documented erfc budget
    // at ANY user-selected iteration count, making the committed fill result
    // independent of the chunk schedule. Fusion-off, fill-off renders keep
    // the blend-mode halo byte-identically.
    let hole_fill_context = params.hole_fill.mode == crate::fill::HoleFillMode::Diffuse;
    let halo = if hole_fill_context {
        halo.max(crate::fill::context_halo_for_iterations(
            params.hole_fill.iterations,
        ))
    } else {
        halo
    };
    // Default-recipe fusion renders run the pinned multi-res operator (a
    // ~±30 px-support pyramid) and need their own minimum work-tile context;
    // fusion-off renders keep the blend-mode halo byte-identically.
    let fusion_multires = params.exposure_fusion
        && params.exposure_fusion_algorithm == crate::blend::score::FusionAlgorithm::Default;
    let halo = if fusion_multires {
        halo.max(crate::blend::fusion_multires::FUSION_MULTIGRES_HALO)
    } else {
        halo
    };
    // RAW-detail filter: two passes when the stored composite fits the
    // budget (see `DetailComposite`), else the single-pass wide halo.
    let detail_tile = params.tile_size.max(1);
    let detail_support = raw_detail_support(params, raw_detail_radius(params, editor));
    let detail_pass_a = (detail_support > 0 && hole_area_recorder.is_none())
        .then(|| {
            detail_pass_a_tiles(out_w, out_h, detail_tile, detail_support, |tx, ty| {
                let (x0, y0) = (tx * detail_tile, ty * detail_tile);
                let (tw, th) = (detail_tile.min(out_w - x0), detail_tile.min(out_h - y0));
                tile_filter.is_none_or(|f| f(x0, y0, tw, th))
            })
        })
        .filter(|needed| {
            let tiles_x = out_w.div_ceil(detail_tile).max(1);
            let pixels: u64 = needed
                .iter()
                .enumerate()
                .filter(|(_, &n)| n)
                .map(|(i, _)| {
                    let (tx, ty) = (i as u32 % tiles_x, i as u32 / tiles_x);
                    let tw = detail_tile.min(out_w - tx * detail_tile);
                    let th = detail_tile.min(out_h - ty * detail_tile);
                    u64::from(tw) * u64::from(th)
                })
                .sum();
            pixels.saturating_mul(DETAIL_COMPOSITE_PIXEL_BYTES) <= detail_composite_budget()
        });
    let (raw_detail_radius, halo, expanded_halo) = if detail_pass_a.is_some() {
        (raw_detail_radius(params, editor), halo, expanded_halo)
    } else {
        raw_detail_tile_context(params, editor, pyramid_halo, halo, expanded_halo)
    };
    let detail_store = detail_pass_a.as_ref().map(|needed| DetailComposite {
        tiles: needed.iter().map(|_| std::sync::Mutex::new(None)).collect(),
    });

    let dispatch_halo = if auto_end > 0 {
        halo.max(expanded_halo)
    } else {
        halo
    };
    let render_workers = render_workers_for(
        params.render_threads,
        params.tile_size,
        dispatch_halo,
        out_w,
        out_h,
    );

    if let Some(diag) = diagnostics.as_deref_mut() {
        if let Some(g) = diag.gpu_warp.as_mut() {
            // Worst-case dispatch tile size (tile + halo on each side, clamped to output).
            let tile = params.tile_size.max(1);
            let max_work_w = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_w)
                .max(1);
            let max_work_h = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_h)
                .max(1);
            g.requested_pixels = max_work_w.saturating_mul(max_work_h);
        }
    }

    let blender: Box<dyn crate::blend::Blender> = if fusion_multires {
        // The pinned multi-res fusion operator replaces the blend-mode
        // composite for this recipe (seams/feather enter through the
        // normalized contract weights; see blend::fusion_multires).
        if wide {
            // The operator works in sRGB-encoded code space and its
            // encode/decode brackets clamp to [0,1]: wide-precision exports
            // saturate at 1.0 linear. Fusion is LDR by design, so
            // the render proceeds, but the truncation must be loud.
            tracing::warn!(
                "exposure fusion on a wide-precision output: the code-space fusion clamps radiance to [0,1]; HDR content above 1.0 is truncated"
            );
        }
        Box::new(crate::blend::fusion_multires::FusionMultiResBlender {
            feather: feather_radius,
        })
    } else {
        match effective_blend {
            BlendMode::Feather => Box::new(FeatherBlender {
                radius: feather_radius,
            }),
            BlendMode::MultibandCoarseFeather => Box::new(CoarseFeatherBlender {
                levels,
                radius: coarse_feather,
            }),
            BlendMode::Multiband
            | BlendMode::MultibandShadowLimit
            | BlendMode::MultibandLowTexture { .. } => Box::new(MultiBandBlender {
                levels,
                feather: feather_radius,
            }),
            // GradientSeam folds to a radius-0 hard cut above; the composite
            // blender is therefore always feather here.
            BlendMode::GradientSeam => Box::new(FeatherBlender {
                radius: feather_radius,
            }),
        }
    };

    // ---- GPU multiband blend stage (u8 path only) ----
    //
    // Blend support is independent of warp support (the blender only sees
    // halo-padded work tiles; projection/mask semantics never reach it), and
    // it stays off the 16-bit/float inners on purpose: those keep the
    // byte-exact CPU blend contract (ADR-0027), which the blend kernels'
    // f32 accumulation would break. Boundary note: this covers the per-tile
    // in-core blend of THIS render loop; the tiled-output spill to disk and
    // the planar-mosaic blender path remain CPU/storage-side.
    let tile = params.tile_size.max(1);
    // GPU blend eligibility (u8 path): default-recipe fusion renders run the
    // pinned-port multi-res fusion kernels (`aurastitch_gpu::fusion_multires`,
    // see `fusion_gpu_parity`); fusion-off multiband renders keep the seam
    // multiband kernels. The `ExposureWeighted` fusion arm stays on the
    // CPU reference blend (no GPU kernel — the refusal is deliberate and
    // recorded), as does every non-multiband blend mode without fusion.
    let fusion_gpu_parity = params.fusion_gpu_parity();
    let multiband = matches!(
        effective_blend,
        BlendMode::Multiband
            | BlendMode::MultibandShadowLimit
            | BlendMode::MultibandLowTexture { .. }
    );
    let gpu_blend_eligible =
        params.gpu && !wide && (fusion_multires || (multiband && fusion_gpu_parity));
    // A multi-worker tile pool blends on the CPU (2026-12-09): every GPU
    // blend call holds the one GPU mutex, so the device serializes the
    // tiles the workers would blend side by side, and since the pyramid
    // kernel rewrites the CPU pool outruns it on every scorecard set
    // (M1, 6 workers, cold export: VV-013 5.0 s CPU vs 6.3 s GPU-prefer,
    // VV-024 9.7 vs 13.2 s, VV-017 13.1 vs 18.1 s, Malaga 2.15 vs 2.30 s).
    // A single-worker render (strict-cancel callers) keeps the GPU blend.
    let gpu_blend_pool_workers = render_workers;
    let gpu_blend_supported = gpu_blend_eligible && gpu_blend_pool_workers == 1;
    if let Some(diag) = diagnostics.as_deref_mut() {
        let mut b = GpuBlendDiagnostics {
            requested: params.gpu,
            supported: gpu_blend_eligible,
            requested_device_id: params.gpu_device_id.clone(),
            // The fusion stage runs the fixed 3-band pinned pyramid — the
            // blend-mode multiband level count is meaningless for it.
            multiband_levels: (!fusion_multires && multiband).then_some(levels),
            fusion_multires,
            ..Default::default()
        };
        if gpu_blend_eligible && !gpu_blend_supported {
            b.fallback_reason = Some(format!(
                "gpu blend skipped: the {gpu_blend_pool_workers}-worker CPU tile pool \
                 outruns the serialized GPU blend"
            ));
        } else if params.gpu && !gpu_blend_supported {
            b.fallback_reason = Some(if fusion_gpu_parity {
                "gpu blend unsupported: effective blend mode is feather (zero-overlap policy)"
                    .to_string()
            } else {
                // NOTE: must contain the phrase "exposure fusion" — the
                // gpu_parity refusal gate asserts on it.
                "gpu blend unsupported: the ptgui12 exposure fusion algorithm stays on \
                 the CPU reference blend (no GPU kernel)"
                    .to_string()
            });
        }
        diag.gpu_blend = Some(b);
    }

    #[cfg(feature = "gpu")]
    let mut gpu_blend: Option<PhaseEGpuBlend> = None;
    #[cfg(feature = "gpu")]
    if gpu_blend_supported {
        let max_work_w = tile
            .saturating_add(dispatch_halo.saturating_mul(2))
            .min(out_w)
            .max(1);
        let max_work_h = tile
            .saturating_add(dispatch_halo.saturating_mul(2))
            .min(out_h)
            .max(1);
        // Score planes are precomputed per tile on the CPU (the fusion
        // score for the selected algorithm — the default recipe or `ExposureWeighted`)
        // and fed to the GPU blender as extra weights; the winning-source
        // image_index the CPU blender computes is not consumed by any
        // render path, so the GPU tile carries rgba only.
        let res = PhaseEGpuBlend::new(
            params.gpu_device_id.as_deref(),
            n,
            max_work_w,
            max_work_h,
            levels,
            fusion_multires,
        );
        match res {
            Ok(phase) => {
                tracing::info!(
                    "gpu blend enabled (device={}, tile={}x{}, operator={}, levels={levels}, scores={})",
                    phase.info.id,
                    max_work_w,
                    max_work_h,
                    if fusion_multires { "fusion-multires" } else { "multiband" },
                    params.exposure_fusion
                );
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(b) = diag.gpu_blend.as_mut() {
                        b.enabled = true;
                        b.selected_device_id = Some(phase.info.id.clone());
                        b.selected_device_name = Some(phase.info.name.clone());
                        b.selected_backend = Some(phase.info.backend.clone());
                        b.max_work_tile = Some((max_work_w, max_work_h));
                        b.fallback_reason = None;
                    }
                }
                gpu_blend = Some(phase);
            }
            Err(e) => {
                tracing::warn!("gpu blend init failed; blending on CPU: {e:#}");
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(b) = diag.gpu_blend.as_mut() {
                        b.fallback_reason = Some(format!("gpu blend init failed: {e:#}"));
                    }
                }
            }
        }
    }
    #[cfg(not(feature = "gpu"))]
    if gpu_blend_supported {
        tracing::warn!(
            "--gpu on requested, but this build lacks `aurastitch-core/gpu`; blend on CPU"
        );
        if let Some(diag) = diagnostics.as_deref_mut() {
            if let Some(b) = diag.gpu_blend.as_mut() {
                b.fallback_reason =
                    Some("gpu blend: feature not enabled in this build".to_string());
            }
        }
    }

    // ---- GPU post-blend pixel stages (u8 path): fill / tonemap / dither ----
    //
    // u8-only by design (see [`GpuPixelStageDiagnostics`]): fill diffusion and
    // tonemap are near-exact vs the CPU but not byte-exact, so the 16-bit /
    // float inners (which keep byte-exact CPU contracts, rgb16 gates assert
    // EXACT) stay CPU; ordered-Bayer dither exists only on this path (16-bit /
    // f32 outputs are never dithered), Floyd–Steinberg stays CPU (sequential
    // error diffusion cannot hold the byte goldens under parallel reordering).
    // Each applicable stage counts tiles independently; a stage failure falls
    // back to its CPU call for this tile and disables the stage for the rest
    // of the render, mirroring the blend stage's disable-on-failure.
    // 8-bit output only: the wide outputs keep exact CPU pixel stages.
    let gpu_pixel_requested = params.gpu && !wide;
    let gpu_fill_applicable = params.hole_fill.mode != crate::fill::HoleFillMode::Off;
    let gpu_tonemap_applicable = params.tonemap.is_some();
    let gpu_dither_applicable = params.dither == crate::dither::DitherMode::OrderedBayer8;
    // Fused encode+quantize eligibility (ADR-0029 v2): the threshold-table
    // encode bakes in the output OETF and assumes the working-to-output
    // chain is view=None + BT.709 primaries (the CPU paths the tables were
    // built for); FS dither stays CPU (serial). Owner decision, 2026-10-14:
    // no tonemap/Bayer requirement — when the config qualifies, the fused
    // kernel replaces the separable tonemap dispatch (if any) + the CPU
    // per-pixel encode loop + the Bayer dispatch (if any) per tile, INCLUDING
    // the default render (no tonemap, dither Off), where it runs as a pure
    // encode+quantize stage: `tm_enabled=false` is the kernel's identity
    // representation and the table's Off row reproduces the CPU
    // round-to-nearest byte (both byte-exact-pinned in the kernel gates), so
    // the ±1-of-CPU envelope is unchanged. The config check is
    // feature-independent so the always-recorded telemetry slot carries the
    // same `supported` semantics in both builds.
    let fused_config_eligible = params.view_transform == crate::color::ViewTransform::None
        && params.color_policy.output_primaries == crate::color::spaces::OutputPrimaries::Bt709
        && matches!(
            params.dither,
            crate::dither::DitherMode::Off | crate::dither::DitherMode::OrderedBayer8
        );
    #[cfg(feature = "gpu")]
    let fused_applicable = fused_config_eligible;
    // Which table-eligibility condition failed (telemetry reason; only read
    // when `!fused_config_eligible`, so the catch-all arm is unreachable in
    // practice and exists to keep the value total).
    let fused_unsupported_reason: &str = if params.dither
        == crate::dither::DitherMode::FloydSteinberg
    {
        "gpu fused encode unsupported: FloydSteinberg dither stays CPU (serial)"
    } else if params.view_transform != crate::color::ViewTransform::None {
        "gpu fused encode unsupported: view transform is not None"
    } else if params.color_policy.output_primaries != crate::color::spaces::OutputPrimaries::Bt709 {
        "gpu fused encode unsupported: output primaries are not BT.709"
    } else {
        "gpu fused encode unsupported"
    };
    #[cfg(feature = "gpu")]
    // The runner (and its threshold table + pipeline) is built only when the
    // config is table-eligible; `None` keeps ineligible configs (e.g.
    // FloydSteinberg, non-None view transforms) from compiling an unused
    // fused stage — "runner present" then stays honest in the telemetry.
    let fused_encoding = if fused_applicable {
        Some(
            aurastitch_gpu::render_kernels::fused_pixel::encoding_discriminant(
                params.color_policy.output == crate::color::OutputEncoding::SRGB,
            ),
        )
    } else {
        None
    };

    if let Some(diag) = diagnostics.as_deref_mut() {
        let requested = params.gpu;
        for (slot, applicable, unsupported_msg) in [
            (
                &mut diag.gpu_fill,
                gpu_fill_applicable,
                "gpu fill unsupported: hole_fill mode is off",
            ),
            (
                &mut diag.gpu_tonemap,
                gpu_tonemap_applicable,
                "gpu tonemap unsupported: tonemap params are not set",
            ),
            (
                &mut diag.gpu_dither,
                gpu_dither_applicable,
                "gpu dither unsupported: dither mode is not OrderedBayer8",
            ),
            (
                &mut diag.gpu_fused,
                fused_config_eligible,
                fused_unsupported_reason,
            ),
        ] {
            // `supported` mirrors the blend contract (structural possibility):
            // the stage is feature-available on this path whenever the GPU is
            // requested AND its configuration gives it work at all; per-tile
            // workload (holes in range) is reflected in used/tiles_* instead.
            // Always recorded (like gpu_blend), with the inapplicable reason
            // when a requested stage has no work by configuration.
            let mut stage = GpuPixelStageDiagnostics {
                requested,
                supported: requested && applicable,
                requested_device_id: params.gpu_device_id.clone(),
                ..Default::default()
            };
            if requested && !applicable {
                stage.fallback_reason = Some(unsupported_msg.to_string());
            }
            *slot = Some(stage);
        }
    }

    #[cfg(feature = "gpu")]
    let mut gpu_pixel: Option<PhaseEGpuPixelStages> = None;
    #[cfg(feature = "gpu")]
    if gpu_pixel_requested
        && (gpu_fill_applicable
            || gpu_tonemap_applicable
            || gpu_dither_applicable
            || fused_applicable)
    {
        match PhaseEGpuPixelStages::new(
            params.gpu_device_id.as_deref(),
            gpu_fill_applicable,
            gpu_tonemap_applicable,
            gpu_dither_applicable,
            fused_encoding,
        ) {
            Ok((phase, stage_errors)) => {
                for (stage, err) in &stage_errors {
                    tracing::warn!("gpu {stage} init failed; stage on CPU: {err}");
                    if let Some(diag) = diagnostics.as_deref_mut() {
                        // The fused kernel's init failure is recorded on the
                        // dedicated fused slot (the separable stages that may
                        // keep covering the tonemap/dither work keep their own
                        // telemetry; their `fused` markers simply stay false).
                        let slot = match *stage {
                            "fill" => &mut diag.gpu_fill,
                            "tonemap" => &mut diag.gpu_tonemap,
                            "fused" => &mut diag.gpu_fused,
                            _ => &mut diag.gpu_dither,
                        };
                        if let Some(s) = slot.as_mut() {
                            s.fallback_reason = Some(format!("gpu {stage} init failed: {err}"));
                        }
                    }
                }
                if phase.fill.is_some()
                    || phase.tonemap.is_some()
                    || phase.dither.is_some()
                    || phase.fused.is_some()
                {
                    tracing::info!(
                        "gpu pixel stages enabled (device={}, fill={} tonemap={} dither={} fused={})",
                        phase.info.id,
                        phase.fill.is_some(),
                        phase.tonemap.is_some(),
                        phase.dither.is_some(),
                        phase.fused.is_some()
                    );
                    if let Some(diag) = diagnostics.as_deref_mut() {
                        for (slot, runner_present) in [
                            (&mut diag.gpu_fill, phase.fill.is_some()),
                            (&mut diag.gpu_tonemap, phase.tonemap.is_some()),
                            (&mut diag.gpu_dither, phase.dither.is_some()),
                        ] {
                            if let Some(s) = slot.as_mut().filter(|_| runner_present) {
                                s.enabled = true;
                                s.selected_device_id = Some(phase.info.id.clone());
                                s.selected_device_name = Some(phase.info.name.clone());
                                s.selected_backend = Some(phase.info.backend.clone());
                                s.fallback_reason = None;
                            }
                        }
                        // The dedicated fused slot: enabled ⇒ fused (the stage
                        // only exists as the fused kernel).
                        if let Some(s) = diag.gpu_fused.as_mut().filter(|_| phase.fused.is_some()) {
                            s.enabled = true;
                            s.fused = true;
                            s.selected_device_id = Some(phase.info.id.clone());
                            s.selected_device_name = Some(phase.info.name.clone());
                            s.selected_backend = Some(phase.info.backend.clone());
                            s.fallback_reason = None;
                        }
                    }
                    gpu_pixel = Some(phase);
                } else {
                    // Every requested runner failed to build: drop the phase
                    // entirely (the device itself is likely unusable).
                    if let Some(diag) = diagnostics.as_deref_mut() {
                        for slot in [
                            &mut diag.gpu_fill,
                            &mut diag.gpu_tonemap,
                            &mut diag.gpu_dither,
                            &mut diag.gpu_fused,
                        ] {
                            if let Some(s) = slot.as_mut() {
                                if s.fallback_reason.is_none() {
                                    s.fallback_reason =
                                        Some("gpu pixel stage init failed".to_string());
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!("gpu pixel stages init failed; stages on CPU: {e:#}");
                if let Some(diag) = diagnostics.as_deref_mut() {
                    for slot in [
                        &mut diag.gpu_fill,
                        &mut diag.gpu_tonemap,
                        &mut diag.gpu_dither,
                        &mut diag.gpu_fused,
                    ] {
                        if let Some(s) = slot.as_mut() {
                            s.fallback_reason =
                                Some(format!("gpu pixel stages init failed: {e:#}"));
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(feature = "gpu"))]
    if gpu_pixel_requested {
        tracing::warn!(
            "--gpu on requested, but this build lacks `aurastitch-core/gpu`; pixel stages on CPU"
        );
        if let Some(diag) = diagnostics.as_deref_mut() {
            for (slot, applicable, name) in [
                (&mut diag.gpu_fill, gpu_fill_applicable, "fill"),
                (&mut diag.gpu_tonemap, gpu_tonemap_applicable, "tonemap"),
                (&mut diag.gpu_dither, gpu_dither_applicable, "dither"),
                (&mut diag.gpu_fused, fused_config_eligible, "fused"),
            ] {
                if applicable {
                    if let Some(s) = slot.as_mut() {
                        s.fallback_reason =
                            Some(format!("gpu {name}: feature not enabled in this build"));
                    }
                }
            }
        }
    }

    let tiles_x = out_w.div_ceil(tile).max(1);
    let tiles_y = out_h.div_ceil(tile).max(1);
    let chunk_schedule = match RenderChunkSchedule::new(out_w, out_h, tile, halo) {
        Ok(s) => s.with_upper_halo(expanded_halo, auto_end),
        Err(e) => {
            return Err(Error::InvalidControlPoints {
                message: format!("chunk schedule failed: {e}"),
            })
        }
    };
    let schedule_chunks: Vec<crate::render::RenderChunk> = chunk_schedule.chunks().collect();
    let mut gradient_staged =
        gradient_post.then(|| vec![false; (tiles_x as usize) * (tiles_y as usize)]);

    let mut default_order: Vec<RenderTileId> = Vec::new();
    let order: &[RenderTileId] = if let Some(v) = tile_order {
        v
    } else {
        default_order.reserve((tiles_x as usize).saturating_mul(tiles_y as usize));
        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                default_order.push(RenderTileId { tx, ty });
            }
        }
        &default_order
    };

    // Tiles the main loop will actually render (bounds + filter pass); the
    // progress callback's denominator so filtered/resume runs stay honest.
    // Tiles pass B writes (every tile in the single-pass form) and tiles the
    // tile loop renders (two-pass: those plus their filter neighbourhood).
    let writes_tile = |tid: &RenderTileId| {
        tid.tx < tiles_x
            && tid.ty < tiles_y
            && tile_filter.is_none_or(|f| {
                let chunk =
                    schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                f(chunk.tile_x0, chunk.tile_y0, chunk.tile_w, chunk.tile_h)
            })
    };
    let renders_tile = |tid: &RenderTileId| match &detail_pass_a {
        Some(needed) => {
            tid.tx < tiles_x
                && tid.ty < tiles_y
                && needed[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)]
        }
        None => writes_tile(tid),
    };
    let detail_writes: usize = if detail_pass_a.is_some() {
        order.iter().filter(|tid| writes_tile(tid)).count()
    } else {
        0
    };
    let progress_total: usize =
        order.iter().filter(|tid| renders_tile(tid)).count() + detail_writes;
    let mut progress_done: usize = 0;

    #[cfg(feature = "gpu")]
    let mut gpu_precomp: Option<GpuWarpPrecomp> = None;

    #[cfg(feature = "gpu")]
    if gpu_supported {
        let input_decode = match params.color_policy.input_decode {
            crate::color::InputDecodePolicy::AssumeSRGB => {
                aurastitch_gpu::warp::InputDecode::AssumeSRGB
            }
            crate::color::InputDecodePolicy::AssumeLinear => {
                aurastitch_gpu::warp::InputDecode::AssumeLinear
            }
        };

        let use_feather = effective_seam == SeamEnable::Off || seam.is_none();

        let mut lens = Vec::with_capacity(n);
        let mut r_cw = Vec::with_capacity(n);
        let mut gain = Vec::with_capacity(n);
        let mut vig = Vec::with_capacity(n);
        gpu_masks_u8.clear();
        gpu_masks_u8.reserve(n);

        let mut cached_inputs_bytes = 0u64;
        let mut worst_streaming_input_bytes = 0u64;

        let mut ok = true;
        for i in 0..n {
            let (img_w, img_h) = dims[i];
            let Some(l) = camera_lens_to_gpu(&cameras[i], img_w, img_h) else {
                tracing::warn!(
                    "gpu warp unsupported for image {i}: cannot convert lens params; using CPU"
                );
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.fallback_reason =
                            Some("gpu warp unsupported: lens params conversion failed".to_string());
                    }
                }
                ok = false;
                break;
            };
            lens.push(l);

            let r_cw_f = rots[i].transpose();
            r_cw.push([
                [
                    r_cw_f[(0, 0)] as f32,
                    r_cw_f[(0, 1)] as f32,
                    r_cw_f[(0, 2)] as f32,
                ],
                [
                    r_cw_f[(1, 0)] as f32,
                    r_cw_f[(1, 1)] as f32,
                    r_cw_f[(1, 2)] as f32,
                ],
                [
                    r_cw_f[(2, 0)] as f32,
                    r_cw_f[(2, 1)] as f32,
                    r_cw_f[(2, 2)] as f32,
                ],
            ]);

            // Only 8-bit sources reach the GPU warp, and those clip at white.
            gain.push(SampleGain::new(&gains, i, true));

            // CPU path skips disabled vignetting entirely (`apply_vignetting_correction`
            // returns early); GPU must match or parity drifts between --gpu off/prefer.
            let (v_b, v_rmax, v_strength, v_terms) = if let Some(v_res) = vignetting {
                if let Some(p) = v_res.vignetting_for_image(i) {
                    if p.enabled {
                        (
                            [p.b1 as f32, p.b2 as f32, p.b3 as f32],
                            calculate_v_rmax(&cameras[i], img_w, img_h),
                            p.strength,
                            p.terms as u32,
                        )
                    } else {
                        ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
                    }
                } else {
                    ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
                }
            } else {
                ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
            };
            vig.push((v_b, v_rmax, v_strength, v_terms));

            let (mask_w, mask_h, mask_u8): (u32, u32, Vec<u8>) = if params.mask_behavior
                == MaskBehavior::Transparent
            {
                if let Some(mask) = masks.get(&(i as u32)) {
                    if mask.width != img_w || mask.height != img_h {
                        tracing::warn!(
                                "mask for image {i} has wrong dimensions: {}x{} expected {img_w}x{img_h}; using CPU",
                                mask.width,
                                mask.height
                            );
                        if let Some(diag) = diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.fallback_reason = Some(
                                    "gpu warp unsupported: mask dimensions mismatch".to_string(),
                                );
                            }
                        }
                        ok = false;
                        break;
                    }
                    let px = (img_w as usize) * (img_h as usize);
                    let mut u8m = vec![0u8; px];
                    for (p, u8m_p) in u8m.iter_mut().enumerate() {
                        *u8m_p = 255u8.wrapping_sub(mask.values[p * 3]);
                    }
                    (img_w, img_h, u8m)
                } else {
                    (1, 1, vec![255u8])
                }
            } else {
                // SeamOnly: do not apply the exclude mask during warp/blend weighting.
                (1, 1, vec![255u8])
            };
            gpu_masks_u8.push((mask_w, mask_h, mask_u8));

            let src_bytes = (img_w as u64)
                .saturating_mul(img_h as u64)
                .saturating_mul(4);
            let mask_bytes = (mask_w as u64).saturating_mul(mask_h as u64);
            cached_inputs_bytes = cached_inputs_bytes
                .saturating_add(src_bytes)
                .saturating_add(mask_bytes);
            worst_streaming_input_bytes =
                worst_streaming_input_bytes.max(src_bytes.saturating_add(mask_bytes));
        }

        if ok {
            if let Some(diag) = diagnostics.as_deref_mut() {
                if let Some(g) = diag.gpu_warp.as_mut() {
                    g.cached_inputs_bytes = cached_inputs_bytes;
                    g.worst_streaming_input_bytes = worst_streaming_input_bytes;
                }
            }

            let max_work_w = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_w)
                .max(1);
            let max_work_h = tile
                .saturating_add(dispatch_halo.saturating_mul(2))
                .min(out_h)
                .max(1);
            let requested_pixels = max_work_w.saturating_mul(max_work_h);

            let decision =
                crate::render::plan_gpu_warp_vram_budget(crate::render::GpuWarpVramBudgetRequest {
                    cap_bytes: params.vram_cap_bytes,
                    overhead_bytes: 16 * 1024 * 1024,
                    cached_inputs_bytes,
                    worst_streaming_input_bytes,
                    // Conservative headroom for non-pixel buffers.
                    per_dispatch_fixed_bytes: 1024 * 1024,
                    // Output buffer + readback buffer: vec4<f32> each.
                    per_pixel_bytes: 32,
                    requested_pixels,
                });

            if !decision.within_budget {
                tracing::warn!(
                    "gpu warp VRAM cap too small (cap={:?} bytes, need~{} bytes for 1px dispatch); using CPU",
                    decision.cap_bytes,
                    decision.estimated_peak_bytes
                );
                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.vram_decision = Some(decision);
                        g.fallback_reason =
                            Some("gpu warp disabled: VRAM cap too small".to_string());
                    }
                }
            } else {
                gpu_max_dispatch_pixels = if decision.cap_bytes.is_some() {
                    decision.max_dispatch_pixels.max(1)
                } else {
                    u32::MAX
                };

                if let Some(diag) = diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.vram_decision = Some(decision);
                        g.max_dispatch_pixels = gpu_max_dispatch_pixels;
                        g.requested_pixels = requested_pixels;
                    }
                }

                match PhaseEGpuWarp::new(params.gpu_device_id.as_deref()) {
                    Ok(ctx) => {
                        let selected_device_id = ctx.info.id.clone();
                        let selected_device_name = ctx.info.name.clone();
                        let selected_backend = ctx.info.backend.clone();
                        tracing::info!(
                            "gpu warp enabled (device={}, residency={:?}, max_dispatch_pixels={}, vram_cap_bytes={:?}, estimated_peak_bytes={})",
                            ctx.info.id,
                            decision.residency,
                            gpu_max_dispatch_pixels,
                            decision.cap_bytes,
                            decision.estimated_peak_bytes
                        );
                        if let Some(diag) = diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.enabled = true;
                                g.selected_device_id = Some(selected_device_id);
                                g.selected_device_name = Some(selected_device_name);
                                g.selected_backend = Some(selected_backend);
                                g.fallback_reason = None;
                            }
                        }
                        gpu_warp = Some(ctx);
                        gpu_precomp = Some(GpuWarpPrecomp {
                            input_decode,
                            use_feather,
                            lens,
                            r_cw,
                            gain,
                            vig,
                        });
                    }
                    Err(e) => {
                        tracing::warn!("gpu warp init failed; falling back to CPU: {e:#}");
                        if let Some(diag) = diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.fallback_reason = Some("gpu warp init failed".to_string());
                            }
                        }
                    }
                }

                if let Some(gpu) = gpu_warp.as_ref() {
                    if decision.residency == crate::render::GpuWarpInputResidency::CacheAll {
                        let mut cached = Vec::with_capacity(n);
                        let pre = gpu_precomp.as_ref().unwrap();
                        for i in 0..n {
                            let (mask_w, mask_h, mask_u8) = &gpu_masks_u8[i];
                            let (img_w, img_h) = dims[i];
                            let res = gpu.sampler.upload_rgba8_with_mask(
                                img_w,
                                img_h,
                                rgba.as_ref().expect("gpu rgba inputs")[i].as_raw(),
                                pre.input_decode,
                                *mask_w,
                                *mask_h,
                                mask_u8.as_slice(),
                            );
                            match res {
                                Ok(inp) => cached.push(inp),
                                Err(e) => {
                                    tracing::warn!(
                                        "gpu warp input upload failed for image {i}; using CPU: {e:#}"
                                    );
                                    if let Some(diag) = diagnostics.as_deref_mut() {
                                        if let Some(g) = diag.gpu_warp.as_mut() {
                                            g.fallback_reason =
                                                Some("gpu warp input upload failed".to_string());
                                        }
                                    }
                                    cached.clear();
                                    gpu_warp = None;
                                    gpu_precomp = None;
                                    break;
                                }
                            }
                        }
                        if !cached.is_empty() {
                            gpu_cached_inputs = Some(cached);
                        }
                    }
                }
            }
        }
    }

    #[cfg_attr(not(feature = "gpu"), allow(unused_mut))]
    let mut gpu_used_any = false;

    // ---- Tile execution drivers (2026-12-03 render-speed work) ----
    //
    // The seam-weight memo is precomputed once (pure function of the seam
    // map; identical values to the historical lazy fills) so the workers can
    // share it immutably, and the render either runs the legacy sequential
    // loop (any GPU stage active, or `render_threads <= 1`) or a worker pool
    // over the same schedule order. Both drivers call the same extracted
    // per-tile fn, so a tile's bytes are identical either way; only the GPU
    // stages' stateful behavior is pinned to the sequential loop.
    if let Some(seam_map) = seam.filter(|_| effective_seam == SeamEnable::On && !gradient_post) {
        seam_memo.precompute(seam_map);
    }
    let seam_memo = seam_memo;

    // Samples that the seam blend multiplies by zero are not taken. Every other
    // reader of the plates (fusion scores, the gradient corrector's donors, the
    // capture-pass shadow floor, green mask preference, feather softening)
    // needs them wherever the image covers the canvas.
    let seam_reach = seam
        .filter(|seam| {
            effective_seam == SeamEnable::On
                && seam.dimensions() == (out_w, out_h)
                && !gradient_post
                && !params.exposure_fusion
                && feather_radius == 0
                && !masks_have_green_preference(masks)
                && matches!(
                    effective_blend,
                    BlendMode::Multiband
                        | BlendMode::MultibandCoarseFeather
                        | BlendMode::MultibandLowTexture { .. }
                )
        })
        .map(|seam| {
            // The low-texture test compares samples two pixels apart.
            let softening = 2 + u32::from(auto_feather) + u32::from(coarse_feather);
            crate::render::seam_reach::SeamReach::new(
                seam,
                n,
                DEFAULT_TRANSITION_RADIUS_PX
                    + softening
                    + crate::render::seam_reach::multiband_reach(levels),
            )
        });

    let source_pixels: u64 = dims.iter().map(|&(w, h)| u64::from(w) * u64::from(h)).sum();
    let tile_ctx = TileLoopCtx {
        params,
        editor,
        masks,
        cameras,
        rots: &rots,
        dims: &dims,
        gains: &gains,
        sources: &sources,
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
        tiles_x,
        feather_radius,
        auto_feather,
        auto_end,
        highlight_offsets: &highlight_offsets,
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

    {
        // The shared-output/staging mutexes live only for the tile loop; the
        // gradient-seam post-pass below takes the staging back afterwards.
        let out_mux = std::sync::Mutex::new(output);
        let gradient_mux = gradient_post.then(|| {
            std::sync::Mutex::new(GradientTileShared {
                staging: gradient_staging.as_mut().expect("gradient staging missing"),
                staged: &mut gradient_staged,
            })
        });
        let hole_mux = hole_area_recorder.map(std::sync::Mutex::new);

        // 0 means the legacy sequential loop; the pool size is also capped at
        // the deliberate constant so a struct built directly by an SDK/cabi
        // consumer can never spawn an unbounded pool (each worker multiplies
        // the per-tile working set). Values 1..=CAP are unchanged.
        let render_threads = render_workers;
        #[cfg(feature = "gpu")]
        let gpu_stages_active = gpu_warp.is_some() || gpu_blend.is_some() || gpu_pixel.is_some();

        // The GPU stages' mutable state, shared by both drivers behind one
        // mutex; the tile body locks it only around each GPU stage.
        #[cfg(feature = "gpu")]
        let mut gpu_mux: Option<GpuShared<'_, '_>> = gpu_stages_active.then(|| {
            std::sync::Mutex::new(GpuTileBundle {
                warp: &mut gpu_warp,
                precomp: &mut gpu_precomp,
                cached_inputs: &mut gpu_cached_inputs,
                masks_u8: &mut gpu_masks_u8,
                max_dispatch_pixels: gpu_max_dispatch_pixels,
                blend: &mut gpu_blend,
                pixel: &mut gpu_pixel,
                parity_checked: &mut gpu_parity_checked,
                rgba: &rgba,
                diag: &mut diagnostics,
                fused_applicable,
                failed: false,
            })
        });
        #[cfg(not(feature = "gpu"))]
        let gpu_mux: Option<GpuTileBundle> = None;

        if render_threads > 1 {
            // ---- parallel driver: a worker pool over the schedule order ----
            // One pre-dispatched tile list with the bounds and tile-filter
            // checks applied once here (the filter is a caller `&dyn Fn` and
            // must not run on workers). Workers pull indices from an atomic;
            // per-tile results are pure, so tile ORDER never influences output
            // bytes, diagnostics counters or progress VALUES (the counter is
            // monotonic and truthful: it reports completed tiles).
            //
            // GPU stages run inside the pool (ADR-0038 addendum 2026-12-07):
            // the first dispatched tile renders alone on the calling thread
            // (it is the tile the GPU warp parity gate checks, as in the
            // sequential loop), then the workers share the GPU state. If any
            // GPU stage fails, the pool stops and every tile is rendered
            // again on the CPU, so the output is all-GPU or all-CPU per stage
            // and never depends on which tiles ran before the failure.
            let dispatch: Vec<usize> = order
                .iter()
                .enumerate()
                .filter(|(_, tid)| renders_tile(tid))
                .map(|(index, _)| index)
                .collect();
            // The caller-owned `tile_progress` (`&mut dyn FnMut`) stays on
            // the calling thread. `cancel` is `&(dyn Fn + Send + Sync)` and
            // is polled on every pull attempt by whichever worker pulls it:
            // once per dispatched tile, plus one final attempt per worker
            // when the dispatch is exhausted. Callers that need a strict
            // call-count contract should pass `render_threads = 1`.
            #[cfg(feature = "gpu")]
            let gpu_failed = || lock_gpu(gpu_mux.as_ref()).is_some_and(|b| b.failed);
            #[cfg(not(feature = "gpu"))]
            let gpu_failed = || false;
            // One pass over the dispatch; returns (tiles rendered, any tile
            // used a GPU stage).
            let mut run_pass = |use_gpu: bool| -> Result<(usize, bool), Error> {
                let gpu = if use_gpu { gpu_mux.as_ref() } else { None };
                let next_index = std::sync::atomic::AtomicUsize::new(0);
                let tiles_done = std::sync::atomic::AtomicUsize::new(0);
                let any_gpu = std::sync::atomic::AtomicBool::new(false);
                let cancel_hit = std::sync::atomic::AtomicBool::new(false);
                let stop_flag = std::sync::atomic::AtomicBool::new(false);
                let first_error: std::sync::Mutex<Option<Error>> = std::sync::Mutex::new(None);
                let warp_cache = WarpBlockCache::for_pass(
                    out_w,
                    out_h,
                    seam_reach.as_ref().map(|reach| reach.mean_images()),
                    source_pixels,
                    dispatch.iter().map(|&slot| {
                        let tid = order[slot];
                        let chunk = &schedule_chunks
                            [(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                        (chunk.work_x0, chunk.work_y0, chunk.work_w, chunk.work_h)
                    }),
                );
                let render_one = |slot: usize| -> Result<bool, Error> {
                    let tid = order[slot];
                    let chunk = &schedule_chunks
                        [(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                    render_tile_rgba8(
                        &tile_ctx,
                        &out_mux,
                        gradient_mux.as_ref(),
                        hole_mux.as_ref(),
                        gpu,
                        tid,
                        chunk,
                        warp_cache.as_ref(),
                    )
                };
                let record = |res: Result<bool, Error>| match res {
                    Ok(used) => {
                        tiles_done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if used {
                            any_gpu.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        if use_gpu && gpu_failed() {
                            stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    Err(e) => {
                        stop_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                        let mut q = first_error.lock().expect("tile error mutex poisoned");
                        if q.is_none() {
                            *q = Some(e);
                        }
                    }
                };
                let pull_slot = || -> Option<usize> {
                    if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                        return None;
                    }
                    if cancel.is_some_and(|c| c()) {
                        cancel_hit.store(true, std::sync::atomic::Ordering::Relaxed);
                        return None;
                    }
                    let index = next_index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    dispatch.get(index).copied()
                };
                // A pool that already fills the cores runs each tile's
                // nested parallel loops inline on its own worker thread
                // (2026-12-09: the shared rayon pool cost 5-7% there); fewer,
                // wider tiles (`wide_halo_tile_size`) share the rayon pool.
                let inline_nested =
                    render_threads >= std::thread::available_parallelism().map_or(1, |n| n.get());
                let render_tile = |pool: &Option<rayon::ThreadPool>, slot| match pool {
                    Some(pool) => pool.install(|| render_one(slot)),
                    None => render_one(slot),
                };
                let tile_pool = || inline_nested.then(inline_rayon_pool).flatten();
                let worker = || {
                    let pool = tile_pool();
                    while let Some(slot) = pull_slot() {
                        record(render_tile(&pool, slot));
                    }
                };
                // Drained counts stay strictly below the scheduled total:
                // the caller's stage move owns that final transition.
                let drained = || {
                    tiles_done
                        .load(std::sync::atomic::Ordering::Relaxed)
                        .min(progress_total.saturating_sub(1))
                };
                // GPU passes: the first tile renders alone (warp parity gate).
                if gpu.is_some() {
                    if let Some(cb) = tile_progress.as_mut() {
                        cb(drained(), progress_total);
                    }
                    if let Some(slot) = pull_slot() {
                        record(render_one(slot));
                    }
                }
                std::thread::scope(|scope| {
                    for _ in 1..render_threads {
                        scope.spawn(worker);
                    }
                    // The calling thread joins the pool as one worker and
                    // carries the caller-owned progress plumbing.
                    let pool = tile_pool();
                    loop {
                        if let Some(cb) = tile_progress.as_mut() {
                            cb(drained(), progress_total);
                        }
                        let Some(slot) = pull_slot() else {
                            break;
                        };
                        record(render_tile(&pool, slot));
                    }
                });
                if cancel_hit.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                if let Some(e) = first_error.into_inner().expect("tile error mutex poisoned") {
                    return Err(e);
                }
                Ok((
                    tiles_done.load(std::sync::atomic::Ordering::Relaxed),
                    any_gpu.load(std::sync::atomic::Ordering::Relaxed),
                ))
            };
            let (gpu_pass_tiles, gpu_pass_used) = run_pass(gpu_mux.is_some())?;
            let cpu_tiles = if gpu_mux.is_none() {
                Some(gpu_pass_tiles)
            } else if gpu_failed() {
                tracing::warn!(
                    "a gpu stage failed during the parallel render; rendering every tile again on the CPU"
                );
                Some(run_pass(false)?.0)
            } else {
                None
            };
            #[cfg(feature = "gpu")]
            let gpu_rerun = gpu_mux.take().is_some_and(|m| {
                m.into_inner()
                    .expect("gpu tile state mutex poisoned")
                    .failed
            });
            #[cfg(not(feature = "gpu"))]
            let gpu_rerun = false;
            #[cfg(feature = "gpu")]
            {
                gpu_used_any = gpu_pass_used && !gpu_rerun;
                if let Some(d) = diagnostics.as_deref_mut() {
                    if gpu_rerun {
                        reset_gpu_tile_counters_for_cpu_rerun(d);
                    }
                    // CPU-only passes count blend tiles after the join, so
                    // the same all-CPU render reports the same `tiles_cpu`
                    // with one worker or several (GPU passes count per tile).
                    if let (Some(tiles), Some(b)) = (cpu_tiles, d.gpu_blend.as_mut()) {
                        b.tiles_cpu += tiles as u64;
                    }
                }
            }
            #[cfg(not(feature = "gpu"))]
            let _ = (gpu_pass_used, cpu_tiles, gpu_rerun);
        } else {
            // ---- legacy sequential loop (render_threads <= 1) ----
            let mut rendered_tiles = 0u64;
            let sequential_chunk = |tid: &RenderTileId| {
                (tid.tx < tiles_x && tid.ty < tiles_y && renders_tile(tid)).then(|| {
                    &schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)]
                })
            };
            let warp_cache = WarpBlockCache::for_pass(
                out_w,
                out_h,
                seam_reach.as_ref().map(|reach| reach.mean_images()),
                source_pixels,
                order.iter().filter_map(|tid| {
                    sequential_chunk(tid)
                        .map(|chunk| (chunk.work_x0, chunk.work_y0, chunk.work_w, chunk.work_h))
                }),
            );
            for tid in order {
                if cancel.is_some_and(|c| c()) {
                    return Err(Error::Cancelled);
                }
                if tid.tx >= tiles_x || tid.ty >= tiles_y {
                    continue;
                }
                let chunk =
                    &schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                if !renders_tile(tid) {
                    continue;
                }
                // Report before starting the tile so the count reflects completed work
                // (the last tile's completion is reported by the caller moving on).
                if let Some(cb) = tile_progress.as_mut() {
                    cb(progress_done, progress_total);
                }
                progress_done += 1;
                let used = render_tile_rgba8(
                    &tile_ctx,
                    &out_mux,
                    gradient_mux.as_ref(),
                    hole_mux.as_ref(),
                    gpu_mux.as_ref(),
                    *tid,
                    chunk,
                    warp_cache.as_ref(),
                )?;
                rendered_tiles += 1;
                #[cfg(feature = "gpu")]
                if used {
                    gpu_used_any = true;
                }
                #[cfg(not(feature = "gpu"))]
                let _ = used;
            }
            // Without an active GPU stage no tile body sees the diagnostics,
            // so the CPU blend tiles are counted here (as the pool does).
            #[cfg(feature = "gpu")]
            if gpu_mux.is_none() {
                if let Some(b) = diagnostics
                    .as_deref_mut()
                    .and_then(|d| d.gpu_blend.as_mut())
                {
                    b.tiles_cpu += rendered_tiles;
                }
            }
            #[cfg(not(feature = "gpu"))]
            let _ = rendered_tiles;
        }
        // Two-pass RAW detail, pass B: filter + output stages per written
        // tile over the stored composite (CPU; per-tile results are pure, so
        // worker order never changes bytes).
        if let Some(store) = detail_store.as_ref() {
            let writes: Vec<RenderTileId> = order
                .iter()
                .filter(|tid| writes_tile(tid))
                .copied()
                .collect();
            let rendered = progress_total - writes.len();
            let units = detail_pass_b_units(&writes, tiles_x, tiles_y);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let done = std::sync::atomic::AtomicUsize::new(0);
            let stop = std::sync::atomic::AtomicBool::new(false);
            let cancel_hit = std::sync::atomic::AtomicBool::new(false);
            let first_error: std::sync::Mutex<Option<Error>> = std::sync::Mutex::new(None);
            let chunk_of = |tid: &RenderTileId| {
                &schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)]
            };
            let finish_one = |unit: &[RenderTileId]| -> Result<(), Error> {
                if let [tid] = unit {
                    let (mut window, win) = assemble_detail_window(
                        store,
                        out_w,
                        out_h,
                        tile,
                        chunk_of(tid),
                        detail_support,
                    )?;
                    return finish_tile_rgba8(
                        params,
                        &out_mux,
                        #[cfg(feature = "gpu")]
                        None,
                        &mut window.rgba,
                        &window.coverage,
                        win,
                        raw_detail_radius,
                        None,
                    );
                }
                // A block of tiles shares one filter window: the filter's
                // output does not depend on the window (the same property
                // that makes it independent of the tile size), and the
                // support is paid once per block instead of once per tile.
                let x0 = unit.iter().map(|t| chunk_of(t).tile_x0).min().unwrap_or(0);
                let y0 = unit.iter().map(|t| chunk_of(t).tile_y0).min().unwrap_or(0);
                let x1 = unit
                    .iter()
                    .map(|t| chunk_of(t).tile_x0 + chunk_of(t).tile_w)
                    .max()
                    .unwrap_or(0);
                let y1 = unit
                    .iter()
                    .map(|t| chunk_of(t).tile_y0 + chunk_of(t).tile_h)
                    .max()
                    .unwrap_or(0);
                let (mut window, block) = assemble_detail_rect(
                    store,
                    out_w,
                    out_h,
                    tile,
                    [x0, y0, x1 - x0, y1 - y0],
                    detail_support,
                )?;
                let view = crate::color::local_contrast::apply(
                    &mut window.rgba,
                    &window.coverage,
                    block.work_w,
                    block.work_h,
                    raw_detail_radius,
                    params.view_transform,
                );
                for tid in unit {
                    let chunk = chunk_of(tid);
                    let win = TileWindow {
                        crop_x: block.crop_x + (chunk.tile_x0 - x0),
                        crop_y: block.crop_y + (chunk.tile_y0 - y0),
                        x0: chunk.tile_x0,
                        y0: chunk.tile_y0,
                        tw: chunk.tile_w,
                        th: chunk.tile_h,
                        ..block
                    };
                    finish_tile_rgba8(
                        params,
                        &out_mux,
                        #[cfg(feature = "gpu")]
                        None,
                        &mut window.rgba,
                        &window.coverage,
                        win,
                        raw_detail_radius,
                        Some(view),
                    )?;
                }
                Ok(())
            };
            let pull = || -> Option<&[RenderTileId]> {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    return None;
                }
                if cancel.is_some_and(|c| c()) {
                    cancel_hit.store(true, std::sync::atomic::Ordering::Relaxed);
                    return None;
                }
                units
                    .get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    .map(Vec::as_slice)
            };
            let run = |unit: &[RenderTileId]| match finish_one(unit) {
                Ok(()) => {
                    done.fetch_add(unit.len(), std::sync::atomic::Ordering::Relaxed);
                }
                Err(e) => {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    let mut q = first_error.lock().expect("tile error mutex poisoned");
                    if q.is_none() {
                        *q = Some(e);
                    }
                }
            };
            std::thread::scope(|scope| {
                for _ in 1..render_threads {
                    scope.spawn(|| {
                        while let Some(tid) = pull() {
                            run(tid);
                        }
                    });
                }
                loop {
                    if let Some(cb) = tile_progress.as_mut() {
                        let finished = rendered + done.load(std::sync::atomic::Ordering::Relaxed);
                        cb(
                            finished.min(progress_total.saturating_sub(1)),
                            progress_total,
                        );
                    }
                    let Some(tid) = pull() else {
                        break;
                    };
                    run(tid);
                }
            });
            if cancel_hit.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if let Some(e) = first_error.into_inner().expect("tile error mutex poisoned") {
                return Err(e);
            }
        }
        // The gradient-seam post-pass runs inside the driver block so the
        // shared-output/staging borrows stay scoped; the staging mutex is
        // released before the staging is taken back. (`map`, not `drop`: the
        // Linux mutex has no destructor and clippy rejects the drop there.)
        let _ = gradient_mux.map(std::sync::Mutex::into_inner);
        let _ = hole_mux.map(std::sync::Mutex::into_inner);
        if let Some(mut staging) = gradient_staging.take() {
            let staged = gradient_staged
                .as_deref()
                .expect("gradient staged marker missing");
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
            let gradient_progress_total = order
                .iter()
                .filter(|tid| tid.tx < tiles_x && tid.ty < tiles_y)
                .count();
            let mut gradient_progress_done: usize = 0;
            for tid in order {
                if tid.tx >= tiles_x || tid.ty >= tiles_y {
                    continue;
                }
                let chunk =
                    schedule_chunks[(tid.ty as usize) * (tiles_x as usize) + (tid.tx as usize)];
                let x0 = chunk.tile_x0;
                let y0 = chunk.tile_y0;
                let tw = chunk.tile_w;
                let th = chunk.tile_h;
                if let Some(cb) = tile_progress.as_mut() {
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
                            rgb = crate::hdr::apply_tonemap_to_pixel_with_mode(
                                rgb,
                                tm,
                                params.tonemap_mode,
                            );
                        }
                        let di = (row * (tw as usize) + col) * 4;
                        if dither_tile_f32.is_empty() {
                            let c =
                                encode_rgb_to_u8(rgb, params.color_policy, params.view_transform);
                            out_tile[di] = c[0];
                            out_tile[di + 1] = c[1];
                            out_tile[di + 2] = c[2];
                        } else {
                            let e =
                                encode_rgb_to_f32(rgb, params.color_policy, params.view_transform);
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
                out_mux
                    .lock()
                    .expect("tile output mutex poisoned")
                    .write_tile_rgba8(x0, y0, tw, th, &out_tile)
                    .map_err(|e| Error::InvalidControlPoints {
                        message: format!("tile write failed: {e}"),
                    })?;
            }
        }
    }

    if let Some(diag) = diagnostics {
        if let Some(g) = diag.gpu_warp.as_mut() {
            g.used = gpu_used_any;
        }
    }

    Ok(())
}
