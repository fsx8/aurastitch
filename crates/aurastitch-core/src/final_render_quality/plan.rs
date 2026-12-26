//! The decisions of a render that come before its first tile: how to blend, how
//! large the tiles are and how much context they carry.

use crate::blend::{
    feather::FeatherBlender,
    multiband::{CoarseFeatherBlender, MultiBandBlender},
};
use crate::render::seam_reach::SeamReach;
use crate::seam::DEFAULT_TRANSITION_RADIUS_PX;
use crate::Error;

use super::context::RenderInputs;
use super::detail_pass::detail_pass_a_selection;
use super::params::{
    effective_gradient_seam_composite, effective_seam_enabled, effective_zero_overlap_blend,
    BlendMode, QualityRenderParams, SeamEnable,
};
use super::sample_weight::masks_have_green_preference;
use super::tiling::{
    auto_multiband_levels, coarse_feather_radius, extend_low_texture_halo, halo_for_levels,
    low_texture_feather_end, low_texture_feather_radius, raw_detail_radius, raw_detail_support,
    raw_detail_tile_context, render_workers_for,
};

/// How a render blends, with the settings that overrule each other resolved.
#[derive(Clone, Copy)]
pub(super) struct BlendPlan {
    pub(super) levels: u32,
    pub(super) effective_blend: BlendMode,
    pub(super) effective_seam: SeamEnable,
    pub(super) feather_radius: u16,
    /// The composite is a hard cut that a pass over the whole canvas corrects.
    pub(super) gradient_post: bool,
    pub(super) fusion_multires: bool,
    pub(super) auto_feather: u16,
    pub(super) auto_end: u32,
    coarse_feather: u16,
    /// Context the blend pyramid needs around a tile.
    pub(super) pyramid_halo: u32,
    /// The same for the rows above `auto_end`, which feather wider.
    pub(super) expanded_halo: u32,
}

impl BlendPlan {
    pub(super) fn new(
        inputs: &RenderInputs<'_>,
        dims: &[(u32, u32)],
        wide: bool,
    ) -> Result<Self, Error> {
        let RenderInputs {
            cameras,
            editor,
            params,
            ..
        } = *inputs;
        let (out_w, out_h) = editor.output_size();
        let levels = params
            .multiband_levels
            .unwrap_or_else(|| auto_multiband_levels(cameras, dims, out_w, out_h));

        // Zero-overlap mode: force feather blender (no smearing) and a seam (see
        // effective_seam_enabled). Shared helper so all three render loops and the
        // panorama entry point cannot drift.
        let (effective_blend, feather_radius) =
            effective_zero_overlap_blend(params.zero_overlap, params.blend, params.feather_radius);
        let effective_seam = effective_seam_enabled(params.zero_overlap, params.blend, params.seam);
        // Gradient-seam mode (prototype): the composite is the same hard cut as
        // zero-overlap; the correction field is solved and applied after the
        // tile loop (`GradientSeamStaging`). Requires the full in-memory tile set.
        if wide && effective_blend == BlendMode::GradientSeam {
            return Err(Error::InvalidControlPoints {
                message: "gradient seam blending requires the in-memory RGBA8 render path \
                      (8-bit outputs only for the prototype)"
                    .to_string(),
            });
        }
        let (effective_blend, feather_radius, gradient_post) =
            effective_gradient_seam_composite(effective_blend, feather_radius);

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
        let coarse_feather = coarse_feather_radius(effective_blend, out_w, out_h);
        let expanded_halo = extend_low_texture_halo(halo, auto_feather.max(coarse_feather));
        let fusion_multires = params.exposure_fusion
            && params.exposure_fusion_algorithm == crate::blend::score::FusionAlgorithm::Default;
        Ok(Self {
            levels,
            effective_blend,
            effective_seam,
            feather_radius,
            gradient_post,
            fusion_multires,
            auto_feather,
            auto_end,
            coarse_feather,
            pyramid_halo: halo,
            expanded_halo,
        })
    }

    pub(super) fn blender(&self, wide: bool) -> Box<dyn crate::blend::Blender> {
        let Self {
            levels,
            effective_blend,
            feather_radius,
            fusion_multires,
            coarse_feather,
            ..
        } = *self;
        if fusion_multires {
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
        }
    }

    /// Where each image can influence the blend; `None` = everywhere.
    pub(super) fn seam_reach(&self, inputs: &RenderInputs<'_>, n: usize) -> Option<SeamReach> {
        let RenderInputs {
            editor,
            masks,
            params,
            seam,
            ..
        } = *inputs;
        let Self {
            levels,
            effective_blend,
            effective_seam,
            feather_radius,
            gradient_post,
            auto_feather,
            coarse_feather,
            ..
        } = *self;
        let (out_w, out_h) = editor.output_size();
        // Samples that the seam blend multiplies by zero are not taken. Every other
        // reader of the plates (fusion scores, the gradient corrector's donors, the
        // capture-pass shadow floor, green mask preference, feather softening)
        // needs them wherever the image covers the canvas.
        seam.filter(|seam| {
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
            SeamReach::new(
                seam,
                n,
                DEFAULT_TRANSITION_RADIUS_PX
                    + softening
                    + crate::render::seam_reach::multiband_reach(levels),
            )
        })
    }
}

/// How a render is cut into tiles.
pub(super) struct TilePlan {
    pub(super) tile: u32,
    /// Context around a tile, and around tiles that reach above `auto_end`.
    pub(super) halo: u32,
    pub(super) expanded_halo: u32,
    pub(super) raw_detail_radius: u32,
    /// Reach of the RAW-detail filter around a committed pixel (0 = no filter).
    pub(super) detail_support: u32,
    /// Tiles to render first when the RAW-detail filter runs as a second pass;
    /// `None` = one pass.
    pub(super) detail_pass_a: Option<Vec<bool>>,
    pub(super) workers: usize,
    /// Largest work tile (tile and halo on each side, clamped to the output).
    pub(super) max_work: (u32, u32),
}

impl TilePlan {
    pub(super) fn new(
        params: &QualityRenderParams,
        editor: &crate::panorama::EditorState,
        blend: &BlendPlan,
        tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
        recording_holes: bool,
    ) -> Self {
        let BlendPlan {
            feather_radius,
            fusion_multires,
            auto_end,
            pyramid_halo,
            expanded_halo,
            ..
        } = *blend;
        let (out_w, out_h) = editor.output_size();
        let tile = params.tile_size.max(1);
        let halo = pyramid_halo.max(u32::from(feather_radius));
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
        let halo = if fusion_multires {
            halo.max(crate::blend::fusion_multires::FUSION_MULTIGRES_HALO)
        } else {
            halo
        };
        // RAW-detail filter: two passes when the stored composite fits the
        // budget (see `DetailComposite`), else the single-pass wide halo.
        let detail_support = raw_detail_support(params, raw_detail_radius(params, editor));
        let detail_pass_a = (detail_support > 0 && !recording_holes)
            .then(|| detail_pass_a_selection(out_w, out_h, tile, detail_support, tile_filter))
            .flatten();
        let (raw_detail_radius, halo, expanded_halo) = if detail_pass_a.is_some() {
            (raw_detail_radius(params, editor), halo, expanded_halo)
        } else {
            raw_detail_tile_context(params, editor, pyramid_halo, halo, expanded_halo)
        };
        let dispatch_halo = if auto_end > 0 {
            halo.max(expanded_halo)
        } else {
            halo
        };
        let workers = render_workers_for(
            params.render_threads,
            params.tile_size,
            dispatch_halo,
            out_w,
            out_h,
        );

        let max_work_w = tile
            .saturating_add(dispatch_halo.saturating_mul(2))
            .min(out_w)
            .max(1);
        let max_work_h = tile
            .saturating_add(dispatch_halo.saturating_mul(2))
            .min(out_h)
            .max(1);
        Self {
            tile,
            halo,
            expanded_halo,
            raw_detail_radius,
            detail_support,
            detail_pass_a,
            workers,
            max_work: (max_work_w, max_work_h),
        }
    }
}
