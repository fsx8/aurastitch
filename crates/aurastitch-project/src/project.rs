//! The project document: [`AuraProjectV1`] with its images and mask references.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{
    ColorManagementSettingsV1, ControlPointAssistantSettingsV1, EditorUiStateV1, OutputSettingsV1,
    PhotometricSettingsV1, ProjectMetadataV1, ProjectOptimizeV1, ProjectRigV1, SeamConstraintsV1,
    SequenceSettingsV1, StereoSettingsV1,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImageRef {
    pub path: PathBuf,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default = "default_hash_algorithm")]
    pub hash_algorithm: String,
    #[serde(default)]
    pub hash_mtime: Option<u64>,
    /// File length in bytes observed when the recorded content hash was
    /// computed. `None`
    /// marks a digest recorded by a policy that did not verify the size
    /// (pre-P1 v2 records, legacy records) or an invalidated record; the
    /// hash refresh then re-verifies the bytes once and fills it in.
    /// Together with `hash_mtime` and `hash_algorithm` this is the
    /// "recorded by the current verification policy" marker: the refresh
    /// fast path may reuse the recorded digest only when all three match
    /// the file's current metadata (see
    /// [`crate::refresh_image_hash_identities`]).
    #[serde(default)]
    pub hash_size: Option<u64>,
}

pub(crate) fn default_hash_algorithm() -> String {
    "sha256-first-1mb".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectImageV1 {
    pub id: u32,
    pub image: ImageRef,
    #[serde(default)]
    pub exif: Option<aurastitch_core::exif::ExifSummary>,
    /// Normalized capture metadata persisted from ingest before DB matches or overrides are applied.
    #[serde(default)]
    pub source_metadata: Option<aurastitch_core::exif::ExifSummary>,
    #[serde(default)]
    pub camera_metadata_override: Option<crate::camera_db::CameraMetadataOverrideV1>,
    #[serde(default)]
    pub lens_group_id: Option<String>,
    /// Optional grouping ID for exposure compensation.
    #[serde(default)]
    pub exposure_group_id: Option<String>,
    /// Optional grouping ID for white balance.
    #[serde(default)]
    pub wb_group_id: Option<String>,
    /// Per-image Kelvin offset for white balance.
    #[serde(default)]
    pub wb_kelvin_offset: i32,
    /// Per-image Tint offset for white balance.
    #[serde(default)]
    pub wb_tint_offset: f32,
    /// Whether this image participates in stitching (default: true).
    ///
    /// UI note: this is the "enabled" checkbox in the Source Images table.
    #[serde(default = "default_image_enabled")]
    pub enabled: bool,
    /// Whether this image uses viewpoint correction.
    #[serde(default)]
    pub viewpoint_correction: bool,
    /// Numeric priority for seam placement (default 0).
    /// Higher priority images are preferred in the final render.
    #[serde(default)]
    pub priority: i32,
    /// Per-image Blend Priority: a relative overlap-share weight for the
    /// crossfade blend, consulted ONLY while optimum seam finding is disabled
    /// (`photometric.seam = "off"`); ignored while seam finding is on. With
    /// priorities 150 and 100, more of the first image is used.
    ///
    /// Deliberately SEPARATE from `priority` above: `priority` feeds the seam
    /// solver's data cost (`SeamParams.priority_weight`), which only runs when
    /// seam finding is on. The default (100) is neutral; the render applies
    /// factors `blend_priority / 100` to the crossfade weights
    /// (`QualityRenderParams::blend_priority_factors`). Missing field (older
    /// projects) = 100 = exactly the pre-field render, byte-identical.
    #[serde(
        default = "default_image_blend_priority",
        skip_serializing_if = "image_blend_priority_is_default"
    )]
    pub blend_priority: u32,
    /// Manual exposure gain (R, G, B).
    #[serde(default)]
    pub exposure_gain_rgb: Option<[f32; 3]>,
    /// Optional bracket ID for grouping multiple exposures.
    #[serde(default)]
    pub bracket_id: Option<String>,
    /// Relative exposure value (linear scale).
    #[serde(default)]
    pub exposure_value: Option<f32>,
    /// Embedded lens correction profile if detected.
    #[serde(default)]
    pub embedded_lens_profile: Option<aurastitch_core::raw::EmbeddedLensProfile>,
    /// Why the alignment could not connect this image, which it left out
    /// (`enabled = false`). The next alignment tries it again; including or
    /// leaving it out by hand clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unplaced: Option<UnplacedReasonV1>,
}

/// See [`ProjectImageV1::unplaced`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnplacedReasonV1 {
    /// Nothing in it was found in another image.
    NoOverlap,
    /// It shares some points with another image, but too few to trust.
    FewPoints,
    /// It is too blurred to find points in.
    Blurred,
}

fn default_image_enabled() -> bool {
    true
}

/// Neutral Blend Priority (the
/// crossfade share factor `blend_priority / 100` is exactly 1.0 here).
fn default_image_blend_priority() -> u32 {
    100
}

fn image_blend_priority_is_default(v: &u32) -> bool {
    *v == default_image_blend_priority()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaskRefV1 {
    pub path: PathBuf,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuraProjectV1 {
    pub version: u32, // = 1

    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub app_version: Option<String>,

    /// Stitching geometry mode (panorama vs planar/mosaic).
    #[serde(default)]
    pub stitch_mode: aurastitch_core::types::StitchMode,

    /// Settings for planar/mosaic mode.
    #[serde(default)]
    pub planar: aurastitch_core::mosaic::PlanarMosaicSettingsV1,

    pub images: Vec<ProjectImageV1>,

    #[serde(default)]
    pub lens_groups: Vec<aurastitch_core::lens::LensGroup>,

    /// Optional camera/sensor overrides applied by lens group.
    #[serde(default)]
    pub lens_group_camera_overrides: BTreeMap<String, crate::camera_db::CameraMetadataOverrideV1>,

    /// Reusable lens profile assets.
    #[serde(default)]
    pub lens_profiles: Vec<crate::lens_profiles::LensProfileV1>,

    /// Optional binding of lens group -> lens profile.
    ///
    /// Renders always use `lens_groups` directly; bindings exist to support UX such as
    /// “apply profile”, “lock profile”, and detecting when a group is out-of-sync.
    #[serde(default)]
    pub lens_profile_bindings: BTreeMap<String, crate::lens_profiles::LensGroupProfileBindingV1>,

    /// Persisted lens DB match provenance per lens group.
    #[serde(default)]
    pub lens_db_decisions: BTreeMap<String, crate::lens_db::LensDbProjectDecisionV1>,

    /// Reusable HDR camera response curve assets.
    #[serde(default)]
    pub response_curves: Vec<aurastitch_core::hdr::ResponseCurveAssetV1>,

    /// Optional lens-group defaults for response-curve selection.
    #[serde(default)]
    pub lens_group_response_curves:
        BTreeMap<String, aurastitch_core::hdr::ResponseCurveSelectionV1>,

    /// Optional per-image response-curve selections.
    #[serde(default)]
    pub image_response_curves: BTreeMap<u32, aurastitch_core::hdr::ResponseCurveSelectionV1>,

    #[serde(default)]
    pub optimize: Option<ProjectOptimizeV1>,

    /// Optional sequence settings for time-lapse workflows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<SequenceSettingsV1>,

    #[serde(default)]
    pub control_points: Option<aurastitch_core::control_points::ControlPoints>,
    #[serde(default)]
    pub masks: BTreeMap<u32, MaskRefV1>, // image_id -> mask

    /// Control point assistant settings and exclusion semantics.
    #[serde(default)]
    pub control_point_assistant: ControlPointAssistantSettingsV1,

    #[serde(default)]
    pub patches: Vec<aurastitch_core::patch::Patch>,

    /// Optional rig definition.
    #[serde(default)]
    pub rig: Option<ProjectRigV1>,

    /// Optional stereoscopic panorama workflow settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stereo: Option<StereoSettingsV1>,

    #[serde(default)]
    pub photometric: PhotometricSettingsV1,
    #[serde(default)]
    pub output: OutputSettingsV1,

    /// Per-project display/view transform settings.
    #[serde(default)]
    pub color_management: ColorManagementSettingsV1,

    /// Metadata to embed into exports (GPS/heading/orientation, and 360 Photo Sphere XMP).
    #[serde(default)]
    pub metadata: ProjectMetadataV1,

    /// Persisted metadata-derived initial pose inputs and overlap restriction settings.
    #[serde(default)]
    pub metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1,

    #[serde(default)]
    pub editor: aurastitch_core::panorama::EditorState,

    /// Parallax-aware stitching settings.
    #[serde(default)]
    pub parallax: aurastitch_core::parallax::ParallaxSettingsV1,

    /// UI-only editor state (overlays + detail viewer). Does not affect renders.
    #[serde(default)]
    pub editor_ui: EditorUiStateV1,

    #[serde(default)]
    pub straighten_constraints: Option<Vec<aurastitch_core::types::StraightenConstraint>>,

    #[serde(default)]
    pub stitch_params: Option<aurastitch_core::types::StitchParams>,

    /// Persisted alignment solution: solved cameras written by `align`/`stitch`
    /// so render/export can skip re-solving when the alignment inputs are
    /// unchanged. Ignored whenever the stored inputs hash no longer matches
    /// (edited control points, changed images) or when the project asks for
    /// further optimization (self-calibration, fixed-image workflows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_solution: Option<aurastitch_core::observations::schema::ProjectCameraSolutionV1>,

    /// Paint-based hard seam constraints (ADR-0032). Solve-affecting
    /// for the seam stage only: never part of
    /// [`crate::camera_solution_inputs_hash`] (constraint edits keep stored camera
    /// solutions valid) and invalidating the seam stage through the seam
    /// cache key's constraint hash. Omitted when absent so constraint-free
    /// projects keep their golden JSON byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seam_constraints: Option<SeamConstraintsV1>,
}
