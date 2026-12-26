//! What a render derives once and every tile reads.

use std::collections::BTreeMap;

use image::{DynamicImage, GenericImageView as _};

use crate::photometric::clip::SampleGain;
use crate::photometric::exposure::{ExposureResult, ImageGain};
use crate::photometric::vignetting::VignettingResult;
use crate::render::{camera_rotation_matrix, MaskImage};
use crate::seam::SeamMap;
use crate::types::{CameraPose, Projection};
use crate::Error;

use super::detail_pass::DetailComposite;
use super::params::{effective_seam_enabled, BlendMode, QualityRenderParams, SeamEnable};
use super::sample_weight::{validate_mask_dimensions, SeamOwnerMemo};

/// Immutable per-render inputs of one quality-render work tile. Built once
/// before the tile loop; every field is shared read-only by the tile
/// workers. The per-tile seam-weight memo is PRECOMPUTED before the loop
/// (`SeamOwnerMemo::precompute`) so it can be shared immutably.
pub(super) struct TileLoopCtx<'a> {
    pub(super) params: &'a QualityRenderParams,
    pub(super) editor: &'a crate::panorama::EditorState,
    pub(super) masks: &'a BTreeMap<u32, MaskImage>,
    pub(super) cameras: &'a [CameraPose],
    pub(super) rots: &'a [nalgebra::Matrix3<f64>],
    pub(super) dims: &'a [(u32, u32)],
    pub(super) gains: &'a [ImageGain],
    pub(super) sources: &'a [crate::sample::SampleImage<'a>],
    pub(super) vignetting: Option<&'a VignettingResult>,
    pub(super) seam: Option<&'a SeamMap>,
    pub(super) seam_memo: &'a SeamOwnerMemo,
    /// Where each image can influence the blend; `None` = everywhere.
    pub(super) seam_reach: Option<&'a crate::render::seam_reach::SeamReach>,
    /// Bends that bring the frames of a seam together; `None` = none.
    pub(super) seam_align: Option<&'a crate::render::seam_align::SeamAlign>,
    pub(super) blend_priority_factors: Option<&'a [f32]>,
    pub(super) effective_seam: SeamEnable,
    pub(super) effective_blend: BlendMode,
    pub(super) gradient_post: bool,
    pub(super) n: usize,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
    pub(super) tiles_x: u32,
    pub(super) feather_radius: u16,
    pub(super) auto_feather: u16,
    pub(super) auto_end: u32,
    pub(super) highlight_offsets: &'a [f32],
    pub(super) raw_detail_radius: u32,
    pub(super) detail_store: Option<&'a DetailComposite>,
    pub(super) legacy_view: bool,
    pub(super) has_localwarp: bool,
    pub(super) rot_inv: nalgebra::Matrix3<f64>,
    pub(super) default_axis: crate::parallax::PlaneAxis,
    pub(super) depth_hints: Option<&'a crate::parallax::DepthHintAxisMap>,
    pub(super) parallax_px: Option<&'a crate::parallax::ParallaxSettingsV1>,
    pub(super) hole_area: &'a crate::fill::area::HoleAreaSource<'a>,
    pub(super) blender: &'a dyn crate::blend::Blender,
    pub(super) external_layers_ref: Option<&'a BTreeMap<String, crate::patch::ExternalLayerImage>>,
}

/// A caller's `(tiles completed, tiles scheduled)` callback; it stays on the
/// calling thread.
pub(super) type TileProgress<'p> = Option<&'p mut dyn FnMut(usize, usize)>;

/// What the caller hands to a render.
#[derive(Clone, Copy)]
pub(super) struct RenderInputs<'a> {
    pub(super) images: &'a [DynamicImage],
    pub(super) cameras: &'a [CameraPose],
    pub(super) editor: &'a crate::panorama::EditorState,
    pub(super) masks: &'a BTreeMap<u32, MaskImage>,
    pub(super) params: &'a QualityRenderParams,
    pub(super) exposure: Option<&'a ExposureResult>,
    pub(super) seam: Option<&'a SeamMap>,
    pub(super) vignetting: Option<&'a VignettingResult>,
}

impl<'a> RenderInputs<'a> {
    pub(super) fn has_localwarp(&self) -> bool {
        self.params
            .localwarp
            .as_ref()
            .is_some_and(|lw| !lw.is_empty())
    }

    /// The parallax settings, when they are switched on.
    pub(super) fn parallax(&self) -> Option<&'a crate::parallax::ParallaxSettingsV1> {
        self.params
            .parallax
            .enabled()
            .then_some(&self.params.parallax)
    }
}

/// Everything about the source images that does not depend on the tile; the
/// lists are indexed like the images.
pub(super) struct PreparedSources<'a> {
    pub(super) rots: Vec<nalgebra::Matrix3<f64>>,
    pub(super) dims: Vec<(u32, u32)>,
    pub(super) gains: Vec<ImageGain>,
    pub(super) external_layers: BTreeMap<String, crate::patch::ExternalLayerImage>,
    pub(super) sources: Vec<crate::sample::SampleImage<'a>>,
    pub(super) default_axis: crate::parallax::PlaneAxis,
    pub(super) depth_hints: Option<crate::parallax::DepthHintAxisMap>,
}

impl<'a> PreparedSources<'a> {
    pub(super) fn new(inputs: &RenderInputs<'a>) -> Result<Self, Error> {
        let RenderInputs {
            images,
            cameras,
            editor,
            masks,
            params,
            exposure,
            ..
        } = *inputs;
        let n = images.len().min(cameras.len());
        let rots: Vec<nalgebra::Matrix3<f64>> =
            cameras.iter().take(n).map(camera_rotation_matrix).collect();
        let dims: Vec<(u32, u32)> = images.iter().map(|img| img.dimensions()).collect();
        validate_mask_dimensions(masks, &dims)?;

        let gains: Vec<ImageGain> = exposure
            .map(|e| e.gains.clone())
            .unwrap_or_else(|| vec![ImageGain::default(); n]);

        // Preload any external patch layers once for the whole render.
        let external_layers =
            match crate::patch::preload_external_layers_for_patches(&params.patches) {
                Ok(v) => v,
                Err(e) => {
                    return Err(Error::InvalidControlPoints {
                        message: format!("patch preload failed: {e}"),
                    });
                }
            };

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
        Ok(Self {
            rots,
            dims,
            gains,
            external_layers,
            sources,
            default_axis,
            depth_hints,
        })
    }
}

/// Whether the output shows the whole projection without turning, shifting,
/// cropping or squeezing it.
pub(super) fn is_plain_view(editor: &crate::panorama::EditorState) -> bool {
    let settings = editor.projection_settings_clamped();
    let settings_inactive = settings.equirectangular_compression == 0.0
        && settings.cylindrical_compression == 0.0
        && settings.mercator_compression == 0.0
        && settings.vedutismo_compression == 0.0;

    editor.global_yaw_deg == 0.0
        && editor.global_pitch_deg == 0.0
        && editor.global_roll_deg == 0.0
        && editor.view_offset_u == 0.0
        && editor.view_offset_v == 0.0
        && editor.crop_rect.is_none()
        && settings_inactive
        && editor.projection != Projection::Rectilinear
}

/// The bends that bring the frames of a seam together, where the settings ask
/// for them and nothing else moves the frames.
pub(super) fn estimate_seam_align(
    inputs: &RenderInputs<'_>,
    prepared: &PreparedSources<'_>,
    rot_inv: &nalgebra::Matrix3<f64>,
    legacy_view: bool,
) -> Option<crate::render::seam_align::SeamAlign> {
    let RenderInputs {
        cameras,
        editor,
        masks,
        params,
        seam,
        vignetting,
        ..
    } = *inputs;
    let PreparedSources {
        rots,
        dims,
        gains,
        sources,
        default_axis,
        ..
    } = prepared;
    let n = rots.len();
    let (out_w, out_h) = editor.output_size();
    seam.filter(|seam| {
        params.seam_align
            && seam.dimensions() == (out_w, out_h)
            && effective_seam_enabled(params.zero_overlap, params.blend, params.seam)
                == SeamEnable::On
            && !params.exposure_fusion
            && !inputs.has_localwarp()
            && inputs.parallax().is_none()
    })
    .and_then(|seam| {
        crate::render::seam_align::SeamAlign::estimate(
            seam,
            n,
            &crate::render::seam_align::WarpFrames {
                editor,
                legacy_view: legacy_view.then_some((out_w, out_h)),
                rot_inv,
                rots,
                cameras,
                dims,
                plane_axis: default_axis.as_str(),
                sources,
                input_decode: params.color_policy.input_decode,
                gains: (0..n)
                    .map(|i| SampleGain::new(gains, i, sources[i].clips_at_white()))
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
    })
}
