//! What a render derives once and every tile reads.

use std::collections::BTreeMap;

use crate::photometric::exposure::ImageGain;
use crate::photometric::vignetting::VignettingResult;
use crate::render::MaskImage;
use crate::seam::SeamMap;
use crate::types::CameraPose;

use super::detail_pass::DetailComposite;
use super::params::{BlendMode, QualityRenderParams, SeamEnable};
use super::sample_weight::SeamOwnerMemo;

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
