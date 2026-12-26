use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use aurastitch_core::input_guard::{
    open_regular_file, read_regular_file, read_regular_file_up_to, MAX_DOCUMENT_BYTES,
};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

pub mod adapters;
pub mod annotations;
pub mod append;
pub mod camera_db;
pub mod external_tools;
pub mod factory_db;
pub mod global_db;
pub mod hooks;
pub mod index_remap;
pub mod lens_db;
pub mod lens_profiles;
pub mod managed_config;
pub mod metadata_placement;
pub mod project_fs;
pub mod ptgui_lens_db;
pub mod ptgui_mask;
pub mod ptgui_pose_bridge;
pub mod ptgui_project_writer;
pub mod recipes;
pub mod review;
pub mod samples;

pub use recipes::RecipeV1;
pub use samples::{fixture_project, SampleProjectKind, WrittenSampleProject};

pub use camera_db::{
    load_or_create_global_camera_sensor_db, resolve_project_camera_metadata, seed_camera_sensor_db,
    CameraIdentityAliasV1, CameraMetadataOverrideV1, CameraSensorDbEntryV1, CameraSensorDbV1,
};
pub use global_db::{default_camera_sensor_db_path, default_lens_db_path, default_user_config_dir};
pub use index_remap::project_enabled_only;
pub use index_remap::remap_project_image_indices_inplace;
pub use lens_db::{
    apply_variant_to_lens_group, load_or_create_global_lens_db, LensDatabaseV1,
    LensDbAutoMatchOutcomeV1, LensDbCorpusItemV1, LensDbMatchQueryV1, LensDbProjectDecisionV1,
};
pub use managed_config::{
    default_global_config_dir, default_user_templates_dir, global_config_dir,
    load_managed_defaults, managed_defaults_search_paths, ManagedDefaultsLoad, ManagedDefaultsV1,
    ENV_GLOBAL_CONFIG_DIR, MANAGED_DEFAULTS_FILENAME, USER_TEMPLATES_DIRNAME,
};
pub use metadata_placement::{
    build_alignment_metadata_placement_config, refresh_project_metadata_placement,
    MetadataPlacementImageV1, MetadataPlacementModeV1, MetadataPlacementSettingsV1,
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
    /// [`refresh_image_hash_identities`]).
    #[serde(default)]
    pub hash_size: Option<u64>,
}

fn default_hash_algorithm() -> String {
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TemplateResponseCurveBehaviorV1 {
    #[serde(default = "default_true")]
    pub copy_assets: bool,
    #[serde(default = "default_true")]
    pub apply_lens_group_assignments: bool,
    #[serde(default = "default_true")]
    pub apply_image_assignments: bool,
}

impl Default for TemplateResponseCurveBehaviorV1 {
    fn default() -> Self {
        Self {
            copy_assets: true,
            apply_lens_group_assignments: true,
            apply_image_assignments: true,
        }
    }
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

fn normalized_camera_model_key(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(make) = make.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(make.to_ascii_lowercase());
    }
    if let Some(model) = model.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(model.to_ascii_lowercase());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("::"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhotometricSettingsV1 {
    #[serde(default = "default_exposure_comp")]
    pub exposure_comp: String, // "off"|"on"|"strong"
    #[serde(default = "default_exposure_mode")]
    pub exposure_mode: String, // "scalar"|"rgb"
    #[serde(default = "default_seam")]
    pub seam: String, // "off"|"on"
    #[serde(default = "default_seam_mode")]
    pub seam_mode: String, // "simple"|"graphcut"
    /// Behavior of red masks (exclude).
    #[serde(default = "default_mask_behavior")]
    pub mask_behavior: String, // "transparent"|"seam_only"
    /// Bias weight for image priority during seam placement.
    #[serde(default = "default_seam_priority_weight")]
    pub seam_priority_weight: f32,
    /// Smoothness weight for optimum seam placement (graph cut).
    #[serde(default = "default_seam_smoothness_weight")]
    pub seam_smoothness_weight: f32,
    /// Number of multi-resolution levels for seam finding (default 1).
    #[serde(default = "default_seam_levels")]
    pub seam_levels: u32,
    /// Band-limited graph-cut seam refinement width in pixels (0 = off).
    #[serde(default)]
    pub seam_mincut_band: u32,
    /// Negative log2 downscale of the whole optimum seam solve
    /// (`seam_precision`). `0` = full resolution (default,
    /// byte-identical legacy behavior); `-3` = solve at 1/8 resolution, then
    /// upscale the label map. Must be `<= 0` (validated).
    #[serde(default)]
    pub seam_precision: i32,
    /// Initial labeling for the optimum seam solver: `"greedy"` (default,
    /// per-pixel argmin) or `"watershed"` (opt-in segmented-watershed init over
    /// the same per-pixel data cost, see `aurastitch_core::seam::watershed`).
    #[serde(default)]
    pub seam_init: aurastitch_core::seam::SeamInit,
    #[serde(default = "default_blend")]
    pub blend: String, // "feather"|"multiband"|"gradient"
    #[serde(default)]
    pub multiband_levels: Option<u32>,
    #[serde(default)]
    pub feather_radius: u16,
    #[serde(default)]
    pub exposure_fusion: bool,
    /// Auto-enable exposure fusion when the decoded inputs measure as
    /// high-dynamic-range (ADR-0012). Only consulted when `exposure_fusion`
    /// is false — an explicit `exposure_fusion = true` always wins, and
    /// setting this false pins the pre-ADR-0012 behavior. Default true.
    #[serde(default = "default_exposure_fusion_auto")]
    pub exposure_fusion_auto: bool,
    /// Exposure fusion for single exposures: fuses each image with artificial
    /// darker and brighter copies of itself, which shows more detail in shadows
    /// and highlights. A fusion MODIFIER: requires `exposure_fusion = true`
    /// (validation error otherwise). The copies are a symmetric pair at ±1 EV
    /// (copies at 0/-1/+1 EV, linear-light scale `2^EV`,
    /// `blend::score::FUSION_SINGLE_EV_STEP`). Active only on non-bracketed
    /// projects: where any bracket group exists, the flag is a documented no-op
    /// (see [`AuraProjectV1::fusion_single_effective`]). Default false = absent
    /// = byte-identical legacy behavior.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exposure_fusion_single: bool,
    /// Exposure-fusion well-exposedness sigma (`sigma`, UI default 0.2): width
    /// of the Mertens-style well-exposedness Gaussian in
    /// `aurastitch_core::blend::score`. Low sigma → only the best-exposed
    /// pixels dominate; higher sigma → a more gradual merge with slightly lower
    /// contrast. f64 (not f32) so the default is bit-exact with the historical
    /// `blend::score::WELL_EXPOSED_SIGMA` constant and default renders stay
    /// byte-identical. Validated to `0 < sigma <= 1` (the slider range; zero
    /// would degenerate the Gaussian).
    #[serde(
        default = "default_exposure_fusion_sigma",
        skip_serializing_if = "exposure_fusion_sigma_is_default"
    )]
    pub exposure_fusion_sigma: f64,
    /// Exposure-fusion algorithm selector. `"default"` is the default recipe;
    /// `"ptgui12"` weights by exposure only (score `exp(0.890·L)` in linear
    /// light, 0.730 linear-light output gain), the look of PTGui 12 projects.
    /// Unknown strings are rejected at deserialize time by serde (strict enum
    /// validation, like `seam_init`).
    #[serde(
        default,
        skip_serializing_if = "aurastitch_core::blend::score::FusionAlgorithm::is_default"
    )]
    pub exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm,
    /// Global white balance temperature in Kelvin.
    /// Zero uses source white balance. Older project files with an omitted
    /// field retain their historical 5500 K setting.
    #[serde(default = "default_wb_kelvin")]
    pub wb_kelvin: u32,
    /// Global white balance tint.
    #[serde(default = "default_wb_tint")]
    pub wb_tint: f32,
    /// If true, use zero-overlap blending mode for minimal overlap areas.
    #[serde(default)]
    pub zero_overlap: bool,
    /// ID of the reference image for exposure compensation (locks its gain).
    #[serde(default)]
    pub exposure_reference_id: Option<u32>,
    /// Per-image photometric exclusions: image ids held out of the
    /// exposure-compensation solve. They render with an identity gain
    /// (uncorrected) and contribute no edges to the solve, so they cannot
    /// influence the gains of included images. `None` (older projects,
    /// migration default) = every image participates — historical behavior, no
    /// change. Original-session image ids like `optimize.excluded_images`;
    /// remapped by `index_remap`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_images: Option<Vec<u32>>,
    /// Global vignetting correction strength (0.0 to 1.0+).
    #[serde(default = "default_vignetting_strength")]
    pub vignetting_strength: f32,

    /// Near-saturation exclusion for radiometric solves. RAW uses the
    /// fraction of sensor white after black-level subtraction, tracked
    /// through development. Other inputs compare working RGB to this value.
    /// Default 0.999. Values above 1 can retain nominal white samples.
    #[serde(default = "default_saturation_threshold")]
    pub saturation_threshold: f64,

    /// Input response handling: `"srgb"` (default)
    /// keeps today's fixed sRGB decode — byte-identical legacy behavior;
    /// `"emor"` runs the joint EMoR response + radiometric fit
    /// (`photometric::response_fit`) and linearizes the inputs through the
    /// fitted curve. Any other value reads as `"srgb"`.
    #[serde(default = "default_photometric_response")]
    pub response: String,

    /// HDR workflow to use.
    #[serde(default)]
    pub hdr_workflow: aurastitch_core::hdr::HdrWorkflow,
    /// Reject motion in registered RAW HDR brackets using the first member
    /// as reference. Disabled by default for compatibility.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hdr_raw_motion_rejection: bool,
    /// "Merge the blend planes using": how HDR blend planes are combined when
    /// the desktop Create blend-then-merge arm is active. `None` (default, the
    /// serialized-skip state) keeps HDR planes as **output-only** artifacts —
    /// the main render is untouched. `Some(_)` requires
    /// `output.hdr_blend_planes` and `hdr_workflow = none` (bracket merging and
    /// plane grouping are opposite arms; validation rejects the mix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr_merge_using: Option<aurastitch_core::hdr::HdrMergeUsing>,
    /// Tone mapping parameters.
    #[serde(default)]
    pub tonemap: aurastitch_core::hdr::ToneMapParams,
    /// RAW preprocessing parameters.
    #[serde(default)]
    pub raw_preprocess: aurastitch_core::raw::RawPreprocessParams,

    // Local warp (historical: Phase G)
    #[serde(default = "default_localwarp")]
    pub localwarp: String, // "off"|"mesh"
    #[serde(default = "default_overlap_min")]
    pub overlap_min: f32,
    #[serde(default = "default_flow_pairs_max")]
    pub flow_pairs_max: u32,
    #[serde(default = "default_flow_res")]
    pub flow_res: f32,
    #[serde(default = "default_flow_algo")]
    pub flow_algo: String, // "block" (v1)
    #[serde(default = "default_flow_max_mag_px")]
    pub flow_max_mag_px: i32,
    #[serde(default = "default_flow_sample_step")]
    pub flow_sample_step: u32,
    #[serde(default = "default_flow_patch_radius")]
    pub flow_patch_radius: u32,
    #[serde(default = "default_flow_conf_min")]
    pub flow_conf_min: f32,
    #[serde(default = "default_flow_texture_grad_min")]
    pub flow_texture_grad_min: f32,
    #[serde(default)]
    pub mesh_nx: Option<u32>,
    #[serde(default)]
    pub mesh_ny: Option<u32>,
    #[serde(default = "default_mesh_fit_iterations")]
    pub mesh_fit_iterations: u32,
    #[serde(default = "default_mesh_fit_step")]
    pub mesh_fit_step: f32,
    #[serde(default = "default_mesh_lambda_smooth")]
    pub mesh_lambda_smooth: f32,
    #[serde(default = "default_mesh_lambda_mag")]
    pub mesh_lambda_mag: f32,
    #[serde(default = "default_mesh_max_disp_px")]
    pub mesh_max_disp_px: f32,
    #[serde(default = "default_mesh_conf_min")]
    pub mesh_conf_min: f32,

    // Deghost + hole fill (historical: Phase H)
    #[serde(default = "default_deghost")]
    pub deghost: String, // "off"|"on"
    /// Deghost preset.
    ///
    /// - custom: use the explicit numeric deghost_* fields.
    /// - crowds|foliage|waves: motion-aware presets that override numeric fields.
    #[serde(default = "default_deghost_preset")]
    pub deghost_preset: String,
    #[serde(default = "default_ghost_res")]
    pub ghost_res: f32,
    #[serde(default = "default_deghost_mode")]
    pub deghost_mode: String, // "soft"|"hard"
    #[serde(default = "default_deghost_bias_weight")]
    pub deghost_bias_weight: f32,
    #[serde(default = "default_deghost_smooth_radius")]
    pub deghost_smooth_radius: u32,
    #[serde(default = "default_deghost_min_views")]
    pub deghost_min_views: u8,
    #[serde(default = "default_deghost_threshold")]
    pub deghost_threshold: f32,
    #[serde(default = "default_deghost_dev_max")]
    pub deghost_dev_max: f32,
    #[serde(default = "default_deghost_texture_grad_min")]
    pub deghost_texture_grad_min: f32,

    #[serde(default = "default_hole_fill")]
    pub hole_fill: String, // "off"|"diffuse"
    #[serde(default = "default_hole_fill_iterations")]
    pub hole_fill_iterations: u32,
    /// Maximum connected hole component area (output-canvas pixels) the
    /// diffuse hole fill may repair, inclusive (`area <= max_area`).
    /// RESTORED 2026-11-12 as a schedule-independent
    /// global rule: components are classified once per render over the full
    /// output canvas (4-connected, no projection wrap), so every pixel of a
    /// component receives the same fill/stay decision regardless of the
    /// render chunk schedule. `0` disables automatic filling entirely;
    /// `u32::MAX` disables the area limit (reach-only eligibility). The
    /// historical per-tile center-crop count this field fed before the
    /// 2026-11-11 follow-up could disagree across tile boundaries inside one
    /// connected hole; the restored rule replaces that count, and the
    /// 2026-11-11 interim deprecation (field ignored) is reverted. See
    ///
    /// `aurastitch_core::fill::area`.
    #[serde(default = "default_hole_fill_max_area")]
    pub hole_fill_max_area: u32,
}

fn default_exposure_comp() -> String {
    "on".to_string()
}

/// Map legacy Phase-C stitch params onto the current photometric settings.
///
/// The legacy schema defaulted exposure compensation to OFF while the current
/// schema defaults it to ON, so a plain `PhotometricSettingsV1::default()`
/// migration would silently change rendered output; every legacy knob with a
/// current counterpart is carried over explicitly.
#[allow(clippy::field_reassign_with_default)] // migration mapping: each field derives from a match on the legacy value
fn photometric_from_legacy_stitch_params(
    legacy: &aurastitch_core::types::StitchParams,
) -> PhotometricSettingsV1 {
    use aurastitch_core::photometric::exposure::{ExposureCompStrength, ExposureMode};
    let mut photometric = PhotometricSettingsV1::default();
    photometric.exposure_comp = match legacy.exposure_comp.strength {
        ExposureCompStrength::Off => "off",
        ExposureCompStrength::Strong => "strong",
        ExposureCompStrength::On => "on",
    }
    .to_string();
    photometric.exposure_mode = match legacy.exposure_comp.mode {
        ExposureMode::Rgb => "rgb",
        ExposureMode::Scalar => "scalar",
    }
    .to_string();
    photometric.exposure_reference_id = legacy.exposure_comp.reference_image_idx;
    photometric.wb_kelvin = legacy.white_balance.kelvin;
    photometric.wb_tint = legacy.white_balance.tint;
    if let Some(v) = legacy.vignetting.as_ref() {
        photometric.vignetting_strength = if v.enabled { v.strength } else { 0.0 };
    }
    photometric
}
fn default_exposure_mode() -> String {
    "scalar".to_string()
}
fn default_seam() -> String {
    // The in-core seam solvers remain opt-in until their real-capture quality
    // gates are mature. A continuous overlap blend is the safe default: it
    // avoids turning an uncertain pixel-label map into visible contouring.
    "off".to_string()
}
fn default_seam_mode() -> String {
    "simple".to_string()
}
fn default_mask_behavior() -> String {
    "transparent".to_string()
}
fn default_seam_priority_weight() -> f32 {
    1.0
}
fn default_seam_smoothness_weight() -> f32 {
    0.1
}
fn default_seam_levels() -> u32 {
    1
}
fn default_blend() -> String {
    "multiband".to_string()
}
fn default_exposure_fusion_auto() -> bool {
    true
}
fn default_exposure_fusion_sigma() -> f64 {
    aurastitch_core::blend::score::WELL_EXPOSED_SIGMA
}
fn exposure_fusion_sigma_is_default(sigma: &f64) -> bool {
    *sigma == default_exposure_fusion_sigma()
}
fn default_wb_kelvin() -> u32 {
    5500
}
fn default_wb_tint() -> f32 {
    0.0
}
fn default_vignetting_strength() -> f32 {
    1.0
}
fn default_localwarp() -> String {
    "off".to_string()
}
fn default_overlap_min() -> f32 {
    0.01
}
fn default_flow_pairs_max() -> u32 {
    200
}
fn default_flow_res() -> f32 {
    0.125
}
fn default_flow_algo() -> String {
    "block".to_string()
}
fn default_flow_max_mag_px() -> i32 {
    12
}
fn default_flow_sample_step() -> u32 {
    4
}
fn default_flow_patch_radius() -> u32 {
    2
}
fn default_flow_conf_min() -> f32 {
    0.2
}
fn default_flow_texture_grad_min() -> f32 {
    0.02
}
fn default_mesh_fit_iterations() -> u32 {
    60
}
fn default_mesh_fit_step() -> f32 {
    0.08
}
fn default_mesh_lambda_smooth() -> f32 {
    0.35
}
fn default_mesh_lambda_mag() -> f32 {
    0.02
}
fn default_mesh_max_disp_px() -> f32 {
    64.0
}
fn default_mesh_conf_min() -> f32 {
    0.25
}
fn default_deghost() -> String {
    "off".to_string()
}

fn default_deghost_preset() -> String {
    "custom".to_string()
}
fn default_ghost_res() -> f32 {
    0.125
}
fn default_deghost_mode() -> String {
    "soft".to_string()
}
fn default_deghost_bias_weight() -> f32 {
    1.0
}
fn default_deghost_smooth_radius() -> u32 {
    2
}
fn default_deghost_min_views() -> u8 {
    2
}
fn default_deghost_threshold() -> f32 {
    0.15
}
fn default_deghost_dev_max() -> f32 {
    0.35
}
fn default_deghost_texture_grad_min() -> f32 {
    0.02
}
fn default_hole_fill() -> String {
    "off".to_string()
}
fn default_hole_fill_iterations() -> u32 {
    200
}
fn default_hole_fill_max_area() -> u32 {
    50_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputSettingsV1 {
    #[serde(default = "default_output_format")]
    pub format: String, // "png"|"png16"|"jpg"|"tiff16"|"tiff16f"|"tiff32f"|"exr"|"dng"|"jxl"|"jxl16"|"jp2"|"psd"|"psd16"|"psb"|"psb16"

    /// Requested LDR (SDR) output profile.
    ///
    /// Supported values:
    /// - "auto"
    /// - "srgb" | "linear"
    /// - "display_p3" | "linear_display_p3"
    /// - "rec2020" | "linear_rec2020"
    /// - "aces_cg" | "aces2065_1" (scene-linear ACES encodings)
    ///
    /// If omitted, AuraStitch falls back to the legacy `output.colorspace` field.
    #[serde(default)]
    pub ldr_profile: Option<String>,

    /// Requested HDR (float) output profile.
    ///
    /// Supported values are the same as `ldr_profile`, but HDR exports must be
    /// linear (this includes the scene-linear ACES encodings "aces_cg" and
    /// "aces2065_1").
    /// If omitted, AuraStitch defaults to "linear" for backwards compatibility.
    #[serde(default)]
    pub hdr_profile: Option<String>,

    #[serde(default = "default_colorspace")]
    pub colorspace: String, // "srgb"|"linear"
    #[serde(default = "default_input_assume")]
    pub input_assume: String, // "srgb"|"linear"

    /// Preferred layout for stereoscopic exports.
    ///
    /// Supported values:
    /// - "separate" (default): write per-eye files ("*_L" and "*_R")
    /// - "sbs": side-by-side (combined)
    /// - "ou": over-under (combined)
    #[serde(default = "default_output_stereo_layout")]
    pub stereo_layout: String,

    /// Dithering applied at the 8-bit output quantization boundary
    /// ("dither"). Only affects 8-bit RGB(A) outputs
    /// (png / jpeg / 8-bit tiff); 16-bit and float outputs are never
    /// dithered. Default `off` = historical round-to-nearest, byte-identical.
    #[serde(
        default,
        skip_serializing_if = "aurastitch_core::dither::DitherMode::is_off"
    )]
    pub dither: aurastitch_core::dither::DitherMode,

    /// Blend planes output: when enabled, the create/export flow additionally
    /// writes one full-canvas RGBA 8-bit LZW TIFF **per exposure group**
    /// (distinct exposure-time/ISO/aperture triple; no bracketing = a single
    /// plane) next to the main output as `<stem>_exposure_<n>.tif`. Default false
    /// — skipped at serialization so legacy JSON round-trips byte-identically.
    /// Rejected by validation for DNG output (blend planes are not available
    /// for DNG output).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blend_planes: bool,

    /// HDR blend planes: when enabled INSTEAD of `blend_planes`, the plane
    /// emission renders each exposure group's composite in **scene-linear f32**
    /// and writes it as a 32-bit-float TIFF at the same `<stem>_exposure_<n>.tif`
    /// names, normalized by the group's exposure scale so plane luminances
    /// match the merged HDR panorama. Mutually exclusive with
    /// `blend_planes` (same files, one format) and rejected for DNG output like
    /// the LDR flag. Default false, skipped at serialization.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hdr_blend_planes: bool,
}

fn default_cm_display() -> String {
    "sRGB".to_string()
}

fn default_cm_view() -> String {
    "Unmanaged".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorManagementSettingsV1 {
    /// Override the automatic display policy with the selected OCIO view.
    #[serde(default)]
    pub enabled: bool,

    /// OCIO config reference.
    ///
    /// - None/empty: use built-in defaults.
    /// - Otherwise: path to an `.ocio` config, absolute or relative to the project directory.
    #[serde(default)]
    pub ocio_config: Option<String>,

    /// Selected OCIO display name.
    #[serde(default = "default_cm_display")]
    pub display: String,

    /// Selected OCIO view name.
    #[serde(default = "default_cm_view")]
    pub view: String,
}

impl Default for ColorManagementSettingsV1 {
    fn default() -> Self {
        Self {
            enabled: false,
            ocio_config: None,
            display: default_cm_display(),
            view: default_cm_view(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GpsMetadataV1 {
    pub lat_deg: f64,
    pub lon_deg: f64,
    #[serde(default)]
    pub alt_m: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ProjectMetadataV1 {
    #[serde(default)]
    pub gps: Option<GpsMetadataV1>,
    #[serde(default)]
    pub heading_deg: Option<f64>,
    #[serde(default)]
    pub pitch_deg: Option<f64>,
    #[serde(default)]
    pub roll_deg: Option<f64>,
    /// Whether the output embeds the GPS/location data.
    /// `None` (older projects, migration default) keeps the historical
    /// behavior (embed when present); `Some(false)` suppresses the GPS tags
    /// at export; `Some(true)` is explicit keep.
    #[serde(default)]
    pub use_source_gps: Option<bool>,
    /// Whether the output embeds the orientation data
    /// (heading/pitch/roll). `None` keeps the historical behavior.
    #[serde(default)]
    pub use_source_orientation: Option<bool>,
    /// Output resolution in pixels per inch. Informational metadata only — the
    /// engine never resamples based on this field.
    #[serde(default)]
    pub resolution_ppi: Option<f32>,
    /// Whether outputs carry the source camera's EXIF (make, model, capture
    /// date, aperture, ISO). `None` (default) = copy; `Some(false)` = write no
    /// EXIF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_source_exif: Option<bool>,
}

fn default_output_format() -> String {
    "png".to_string()
}
fn default_colorspace() -> String {
    "srgb".to_string()
}
fn default_input_assume() -> String {
    "srgb".to_string()
}
fn default_output_stereo_layout() -> String {
    "separate".to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum DetailViewerModeV1 {
    #[default]
    Zoom,
    Perspective,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum EditorPreviewModeV1 {
    #[default]
    DisplayReferred,
    TrueHdr,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailViewerStateV1 {
    #[serde(default)]
    pub mode: DetailViewerModeV1,
    /// Zoom factor for the detail viewer patch (e.g. 1.0, 2.0, 4.0, 8.0).
    #[serde(default = "default_detail_zoom")]
    pub zoom: f32,
    /// Preferred contributing source image id (best-effort; may be absent at a location).
    #[serde(default)]
    pub source_image_id: Option<u32>,
}

fn default_detail_zoom() -> f32 {
    4.0
}

impl Default for DetailViewerStateV1 {
    fn default() -> Self {
        Self {
            mode: DetailViewerModeV1::default(),
            zoom: default_detail_zoom(),
            source_image_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct EditorPostProcessStateV1 {
    #[serde(default)]
    pub preview_mode: EditorPreviewModeV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditorOverlayPrefsV1 {
    #[serde(default = "default_overlay_grid_enabled")]
    pub grid_enabled: bool,
    #[serde(default = "default_overlay_grid_density")]
    pub grid_density: u32,
    #[serde(default = "default_overlay_horizon_enabled")]
    pub horizon_enabled: bool,

    #[serde(default)]
    pub seam_overlay_enabled: bool,
    #[serde(default = "default_seam_overlay_mode")]
    pub seam_overlay_mode: String, // "lines"|"regions"
    #[serde(default)]
    pub mask_overlay_enabled: bool,

    #[serde(default)]
    pub exposure_overlay_enabled: bool,
    #[serde(default = "default_exposure_overlay_mode")]
    pub exposure_overlay_mode: String, // "ev"

    #[serde(default)]
    pub ghost_overlay_enabled: bool,

    #[serde(default)]
    pub cost_overlay_enabled: bool,

    /// Parallax guidance debug overlay.
    #[serde(default)]
    pub parallax_overlay_enabled: bool,
    #[serde(default = "default_parallax_overlay_mode")]
    pub parallax_overlay_mode: String, // "axis"|"confidence"|"stress"
}

fn default_seam_overlay_mode() -> String {
    "lines".to_string()
}

fn default_exposure_overlay_mode() -> String {
    "ev".to_string()
}

fn default_parallax_overlay_mode() -> String {
    "axis".to_string()
}

fn default_overlay_grid_enabled() -> bool {
    true
}

fn default_overlay_grid_density() -> u32 {
    3
}

fn default_overlay_horizon_enabled() -> bool {
    true
}

impl Default for EditorOverlayPrefsV1 {
    fn default() -> Self {
        Self {
            grid_enabled: default_overlay_grid_enabled(),
            grid_density: default_overlay_grid_density(),
            horizon_enabled: default_overlay_horizon_enabled(),
            seam_overlay_enabled: false,
            seam_overlay_mode: default_seam_overlay_mode(),
            mask_overlay_enabled: false,
            exposure_overlay_enabled: false,
            exposure_overlay_mode: default_exposure_overlay_mode(),
            ghost_overlay_enabled: false,
            cost_overlay_enabled: false,
            parallax_overlay_enabled: false,
            parallax_overlay_mode: default_parallax_overlay_mode(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EditorUiStateV1 {
    #[serde(default)]
    pub overlays: EditorOverlayPrefsV1,
    #[serde(default)]
    pub detail_viewer: DetailViewerStateV1,
    #[serde(default)]
    pub post_process: EditorPostProcessStateV1,
    /// Offline-first collaborative annotations. UI-only unless explicitly exported.
    #[serde(default)]
    pub annotations: crate::annotations::AnnotationDocumentV1,

    /// UI convenience: stash per-mode editor state so mode switches are reversible.
    ///
    /// These do not affect renders directly; the active editor state remains `project.editor`.
    #[serde(default)]
    pub editor_backup_panorama: Option<aurastitch_core::panorama::EditorState>,
    #[serde(default)]
    pub editor_backup_planar: Option<aurastitch_core::panorama::EditorState>,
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

// ---
// Control point assistant + exclusion regions

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExclusionRectV1 {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

fn default_cp_assistant_missing_pairs_cap() -> u32 {
    // The "overlapping pairs lacking control points" report lists up to 200
    // pairs.
    200
}

fn default_cp_assistant_mask_red_threshold() -> u8 {
    128
}

fn default_cp_assistant_sensitivity_preset() -> String {
    "default".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlPointAssistantSettingsV1 {
    /// If true, do not generate automatic control points on pixels where the Red channel of
    /// a mask is above `mask_red_threshold`.
    ///
    /// This is distinct from seam/blend semantics: it affects only *control point placement*.
    #[serde(default)]
    pub exclude_from_mask_red: bool,
    #[serde(default = "default_cp_assistant_mask_red_threshold")]
    pub mask_red_threshold: u8,

    /// Optional additional exclusion rectangles in image space.
    #[serde(default)]
    pub exclusion_rects: BTreeMap<u32, Vec<ExclusionRectV1>>,

    /// Control point assistant list cap (missing pairs).
    #[serde(default = "default_cp_assistant_missing_pairs_cap")]
    pub missing_pairs_cap: u32,

    /// Matching sensitivity preset: "default"|"dark_low_texture".
    #[serde(default = "default_cp_assistant_sensitivity_preset")]
    pub sensitivity_preset: String,

    /// Optional explicit control-point generator adapter plugin id (for example
    /// `cpgen:external-json-v1`). When unset, the built-in deterministic pipeline is used.
    #[serde(default)]
    pub generator_plugin: Option<String>,
}

impl Default for ControlPointAssistantSettingsV1 {
    fn default() -> Self {
        Self {
            exclude_from_mask_red: false,
            mask_red_threshold: default_cp_assistant_mask_red_threshold(),
            exclusion_rects: BTreeMap::new(),
            missing_pairs_cap: default_cp_assistant_missing_pairs_cap(),
            sensitivity_preset: default_cp_assistant_sensitivity_preset(),
            generator_plugin: None,
        }
    }
}

// ---
// Multi-camera rigs

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigSlotV1 {
    /// Stable slot identifier (e.g. "cam0", "front", "left").
    pub id: String,
    /// Human label for UI display.
    #[serde(default)]
    pub label: String,
    /// Fixed rotation that maps a bearing in the camera frame into the rig frame.
    ///
    /// Semantics: `b_rig = rotation_rig_from_cam * b_cam`.
    pub rotation_rig_from_cam: [[f64; 3]; 3],
    /// Optional fixed translation (position) of the camera origin expressed in the rig frame.
    ///
    /// Note: the renderer/optimizer interpret per-image translation in the world frame.
    /// Rig translations are rotated into world using the solved rig pose.
    #[serde(default)]
    pub translation_rig: Option<[f64; 3]>,
    /// If true (default), keep relative rotations fixed for this slot.
    #[serde(default = "default_true")]
    pub lock_rotation: bool,
    /// If true (default), keep relative translations fixed for this slot.
    #[serde(default = "default_true")]
    pub lock_translation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigInstanceV1 {
    /// Stable identifier for a capture instance (e.g. "shot0001").
    pub id: String,
    /// Slot assignment for this instance: slot_id -> image_id.
    #[serde(default)]
    pub slots: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectRigV1 {
    pub version: u32, // = 1
    pub name: String,
    pub slots: Vec<RigSlotV1>,
    #[serde(default)]
    pub instances: Vec<RigInstanceV1>,
}

impl ProjectRigV1 {
    pub fn validate_basic(&self, n_images: usize) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!("unsupported rig version {} (supports v1)", self.version);
        }
        if self.slots.is_empty() {
            anyhow::bail!("rig.slots must be non-empty");
        }
        let mut slot_ids = std::collections::BTreeSet::new();
        for s in &self.slots {
            if s.id.trim().is_empty() {
                anyhow::bail!("rig slot id must be non-empty");
            }
            if !slot_ids.insert(s.id.clone()) {
                anyhow::bail!("duplicate rig slot id '{}'", s.id);
            }
            for v in s.rotation_rig_from_cam.iter().flatten() {
                if !v.is_finite() {
                    anyhow::bail!("rig slot '{}' has non-finite rotation", s.id);
                }
            }
            if let Some(t) = s.translation_rig {
                for v in t {
                    if !v.is_finite() {
                        anyhow::bail!("rig slot '{}' has non-finite translation", s.id);
                    }
                }
            }
        }
        let mut instance_ids = std::collections::BTreeSet::new();
        let mut used_images = std::collections::BTreeMap::<u32, (String, String)>::new();
        for inst in &self.instances {
            if inst.id.trim().is_empty() {
                anyhow::bail!("rig instance id must be non-empty");
            }
            if !instance_ids.insert(inst.id.clone()) {
                anyhow::bail!("duplicate rig instance id '{}'", inst.id);
            }
            for (slot_id, &img_id) in &inst.slots {
                if !slot_ids.contains(slot_id) {
                    anyhow::bail!(
                        "rig instance '{}' references unknown slot_id '{}'",
                        inst.id,
                        slot_id
                    );
                }
                if (img_id as usize) >= n_images {
                    anyhow::bail!(
                        "rig instance '{}' slot '{}' references unknown image id {}; valid range is 0..{}",
                        inst.id,
                        slot_id,
                        img_id,
                        n_images.saturating_sub(1)
                    );
                }
                if let Some((prev_inst, prev_slot)) = used_images.get(&img_id).cloned() {
                    anyhow::bail!(
                        "rig assigns image id {} more than once ({}:{}, {}:{})",
                        img_id,
                        prev_inst,
                        prev_slot,
                        inst.id,
                        slot_id
                    );
                }
                used_images.insert(img_id, (inst.id.clone(), slot_id.clone()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigTemplateSlotV1 {
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub rotation_rig_from_cam: [[f64; 3]; 3],
    #[serde(default)]
    pub translation_rig: Option<[f64; 3]>,
    /// Optional glob (matched against filename only) used by batch scan / align.
    #[serde(default)]
    pub match_glob: Option<String>,
}

fn default_rig_manifest_filename() -> String {
    "rig_manifest.json".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RigTemplateV1 {
    pub version: u32, // = 1
    pub name: String,
    pub slots: Vec<RigTemplateSlotV1>,
    /// Optional manifest filename to look for in an input folder.
    #[serde(default = "default_rig_manifest_filename")]
    pub manifest_filename: String,
    /// If true, allow instances with missing slots (default false).
    #[serde(default)]
    pub allow_partial: bool,
}

// ---
// Stereo panorama workflow

fn default_stereo_baseline_m() -> f32 {
    // Typical human IPD is ~64mm.
    0.064
}

fn default_stereo_left_slot_id() -> String {
    "left".to_string()
}

fn default_stereo_right_slot_id() -> String {
    "right".to_string()
}

fn default_stereo_convergence_mode() -> String {
    "parallel".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StereoConvergenceV1 {
    /// Convergence strategy: "parallel" (default) | "toe_in".
    #[serde(default = "default_stereo_convergence_mode")]
    pub mode: String,
    /// When mode is "toe_in", either distance_m or yaw_offset_deg must be provided.
    /// If both are provided, yaw_offset_deg takes precedence.
    #[serde(default)]
    pub distance_m: Option<f32>,
    /// Optional explicit per-eye yaw offset (degrees). Left eye gets +yaw, right gets -yaw.
    #[serde(default)]
    pub yaw_offset_deg: Option<f32>,
}

impl Default for StereoConvergenceV1 {
    fn default() -> Self {
        Self {
            mode: default_stereo_convergence_mode(),
            distance_m: None,
            yaw_offset_deg: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StereoSettingsV1 {
    /// If true, this project is treated as a stereoscopic panorama capture.
    #[serde(default)]
    pub enabled: bool,

    /// Stereo baseline (meters). Typical human IPD is ~0.064.
    #[serde(default = "default_stereo_baseline_m")]
    pub baseline_m: f32,

    /// Rig slot id for the left eye.
    #[serde(default = "default_stereo_left_slot_id")]
    pub left_slot_id: String,

    /// Rig slot id for the right eye.
    #[serde(default = "default_stereo_right_slot_id")]
    pub right_slot_id: String,

    /// Convergence settings (safe default is parallel).
    #[serde(default)]
    pub convergence: StereoConvergenceV1,

    /// If true, seam boundaries are kept consistent across eyes (by remapping labels).
    /// Default false to preserve legacy behavior when stereo is toggled on in older projects.
    #[serde(default)]
    pub lock_seams_across_eyes: bool,
}

impl Default for StereoSettingsV1 {
    fn default() -> Self {
        Self {
            enabled: false,
            baseline_m: default_stereo_baseline_m(),
            left_slot_id: default_stereo_left_slot_id(),
            right_slot_id: default_stereo_right_slot_id(),
            convergence: StereoConvergenceV1::default(),
            lock_seams_across_eyes: false,
        }
    }
}

impl StereoSettingsV1 {
    pub fn validate_basic(&self, project: &AuraProjectV1) -> anyhow::Result<()> {
        if !self.enabled {
            return Ok(());
        }
        if project.stitch_mode != aurastitch_core::types::StitchMode::Panorama {
            anyhow::bail!("stereo.enabled requires stitch_mode='panorama'");
        }
        if !(self.baseline_m.is_finite() && self.baseline_m > 0.0) {
            anyhow::bail!("stereo.baseline_m must be finite and > 0");
        }
        if self.left_slot_id.trim().is_empty() {
            anyhow::bail!("stereo.left_slot_id must be non-empty");
        }
        if self.right_slot_id.trim().is_empty() {
            anyhow::bail!("stereo.right_slot_id must be non-empty");
        }
        if self.left_slot_id == self.right_slot_id {
            anyhow::bail!("stereo.left_slot_id and stereo.right_slot_id must be different");
        }

        match self.convergence.mode.as_str() {
            "parallel" => {}
            "toe_in" => {
                if let Some(y) = self.convergence.yaw_offset_deg {
                    if !(y.is_finite() && y >= 0.0) {
                        anyhow::bail!("stereo.convergence.yaw_offset_deg must be finite and >= 0");
                    }
                } else if let Some(d) = self.convergence.distance_m {
                    if !(d.is_finite() && d > 0.0) {
                        anyhow::bail!("stereo.convergence.distance_m must be finite and > 0");
                    }
                } else {
                    anyhow::bail!("stereo.convergence requires distance_m or yaw_offset_deg when mode='toe_in'");
                }
            }
            other => anyhow::bail!(
                "unsupported stereo.convergence.mode='{other}' (supported: parallel|toe_in)"
            ),
        }

        let Some(rig) = project.rig.as_ref() else {
            anyhow::bail!("stereo.enabled requires a rig definition (project.rig)");
        };
        rig.validate_basic(project.images.len())?;

        let mut has_left = false;
        let mut has_right = false;
        for s in &rig.slots {
            if s.id == self.left_slot_id {
                has_left = true;
            }
            if s.id == self.right_slot_id {
                has_right = true;
            }
        }
        if !has_left {
            anyhow::bail!(
                "stereo.left_slot_id '{}' not found in rig.slots",
                self.left_slot_id
            );
        }
        if !has_right {
            anyhow::bail!(
                "stereo.right_slot_id '{}' not found in rig.slots",
                self.right_slot_id
            );
        }

        // Ensure each rig instance assigns both slots.
        for inst in &rig.instances {
            let l = inst.slots.get(&self.left_slot_id).copied();
            let r = inst.slots.get(&self.right_slot_id).copied();
            if l.is_none() || r.is_none() {
                anyhow::bail!(
                    "rig instance '{}' must assign both stereo slots ('{}' and '{}')",
                    inst.id,
                    self.left_slot_id,
                    self.right_slot_id
                );
            }
        }

        Ok(())
    }
}

// ---
// Sequence workflows (time-lapse) via template lock + parameter reuse

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SequenceLockPolicyV1 {
    /// If true, do not optimize camera rotations/translations; reuse the template seed exactly.
    #[serde(default)]
    pub lock_poses: bool,
    /// If true, do not optimize focal length (lens intrinsics) and related lens parameters.
    #[serde(default)]
    pub lock_lens: bool,
    /// If true, do not optimize distortion parameters.
    #[serde(default)]
    pub lock_distortion: bool,
    /// If true, do not optimize principal point parameters.
    #[serde(default)]
    pub lock_principal_point: bool,
    /// If true, do not optimize lens shift parameters.
    #[serde(default)]
    pub lock_shift: bool,
    /// If true, do not optimize viewpoint correction translations.
    #[serde(default)]
    pub lock_viewpoint: bool,
    /// If true, do not optimize rolling shutter parameters.
    #[serde(default)]
    pub lock_rolling_shutter: bool,
}

impl SequenceLockPolicyV1 {
    /// Apply lock overrides to a project optimize config.
    ///
    /// This is intentionally conservative: only disables optimization when a lock is enabled.
    pub fn apply_to_optimize(&self, opt: &mut ProjectOptimizeV1) {
        if self.lock_poses {
            opt.optimize_poses = false;
            opt.fixed_images.clear();
        }
        if self.lock_lens {
            opt.optimize_lens = false;
        }
        if self.lock_distortion {
            opt.optimize_distortion = false;
        }
        if self.lock_principal_point {
            opt.optimize_principal_point = false;
        }
        if self.lock_shift {
            opt.optimize_shift = false;
        }
        if self.lock_viewpoint {
            opt.optimize_viewpoint = false;
        }
        if self.lock_rolling_shutter {
            opt.optimize_rolling_shutter = false;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SequenceCameraSeedV1 {
    pub rotation: [[f64; 3]; 3],
    #[serde(default)]
    pub translation: Option<[f64; 3]>,

    /// Optional intrinsics seed.
    #[serde(default)]
    pub focal_length_px: Option<f64>,
    #[serde(default)]
    pub lens: Option<aurastitch_core::lens::LensParams>,
    #[serde(default)]
    pub ca: Option<aurastitch_core::color::ChromaticAberrationParams>,
}

fn default_sequence_alignment_lock_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SequenceAlignmentLockV1 {
    #[serde(default = "default_sequence_alignment_lock_version")]
    pub version: u32,
    #[serde(default)]
    pub created_at: Option<String>,
    /// Per-image camera seed (index-based).
    #[serde(default)]
    pub cameras: Vec<SequenceCameraSeedV1>,
    /// Reference connected image pairs (optional; used for drift diagnostics).
    #[serde(default)]
    pub connected_pairs: Vec<(u32, u32)>,
    /// Reference mean reprojection error in pixels (optional; used for drift diagnostics).
    #[serde(default)]
    pub reference_mean_reprojection_error_px: Option<f64>,
}

impl Default for SequenceAlignmentLockV1 {
    fn default() -> Self {
        Self {
            version: 1,
            created_at: None,
            cameras: Vec::new(),
            connected_pairs: Vec::new(),
            reference_mean_reprojection_error_px: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SequenceSettingsV1 {
    /// If enabled, the pipeline will seed alignment from `alignment_lock` and apply `lock`.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub lock: SequenceLockPolicyV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment_lock: Option<SequenceAlignmentLockV1>,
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
    /// [`camera_solution_inputs_hash`] (constraint edits keep stored camera
    /// solutions valid) and invalidating the seam stage through the seam
    /// cache key's constraint hash. Omitted when absent so constraint-free
    /// projects keep their golden JSON byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seam_constraints: Option<SeamConstraintsV1>,
}

/// Fingerprint of everything a persisted camera solution was solved from:
/// canonical control points JSON, image ids/order, per-image content
/// identity (hash algorithm + digest), per-image lens-group
/// assignment, lens-group parameters,
/// viewpoint-correction flags, the `optimize` solve configuration
/// (self-calibration, fixed images, optimize toggles, grouping, viewpoint
/// axis), sequence pose locks/seeds, stereo settings, and metadata-placement
/// priors (all of these feed the bundle-adjustment solve, so editing any of
/// them must invalidate the stored poses). Consumers recompute this and
/// compare against `camera_solution.inputs_hash` to detect staleness.
///
/// The per-image identity is the `(hash_algorithm, content_hash)` pair: the
/// v1 prefix digest and the v2 full-content digest are different identities,
/// so the migration (re-hashing `sha256-first-1mb` images to
/// `sha256-full-v2` on load) invalidates stored solves exactly once, by
/// design. Images without a recorded content hash keep hashing their path
/// (and no algorithm term) so such projects keep their historical
/// fingerprint bytes.
///
/// Projects without lens groups derive them from the image metadata at solve
/// time, so there the metadata that shapes the groups is covered as well.
///
/// Not covered, deliberately: `seam_constraints` (seam-stage only, per its
/// own contract) and render/photometric settings that never feed the solve.
pub fn camera_solution_inputs_hash(project: &AuraProjectV1) -> String {
    camera_solution_inputs_hash_impl(project, InputsHashRevision::Current)
}

/// What the fingerprint covered when a stored solution was written. The
/// older forms exist to recognize solutions that were fresh under them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputsHashRevision {
    /// The whole `optimize` block, vignetting settings included.
    WholeOptimize,
    /// Without the metadata that inferred lens groups come from.
    NoLensMetadata,
    Current,
}

fn camera_solution_inputs_hash_impl(
    project: &AuraProjectV1,
    revision: InputsHashRevision,
) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    match project.control_points.as_ref() {
        Some(cps) => {
            hasher.update(b"cps:");
            // ControlPoints serialization is canonical (struct field order,
            // Vec order) so the same set always hashes identically.
            hasher.update(serde_json::to_vec(cps).unwrap_or_else(|_| Vec::new()));
        }
        None => {
            hasher.update(b"cps:none");
        }
    }
    hasher.update(b";images:");
    for img in &project.images {
        hasher.update(img.id.to_le_bytes());
        hasher.update(b"=");
        match img.image.content_hash.as_deref() {
            Some(h) => {
                hasher.update(img.image.hash_algorithm.as_bytes());
                hasher.update(b"@");
                hasher.update(h.as_bytes());
            }
            None => hasher.update(img.image.path.to_string_lossy().as_bytes()),
        }
        hasher.update(b"=");
        // Per-image solve-affecting flags and lens-group assignment
        // (reassigning an image to another lens group changes the bearing
        // model it is solved with). The group id is delimiter-escaped: the
        // framing uses `=` and `;`, so an id containing either could
        // otherwise splice two distinct assignments into one identical
        // byte stream (ids without delimiters hash byte-identically to the
        // historical form, so existing fingerprints are untouched).
        hasher.update([u8::from(img.viewpoint_correction)]);
        match img.lens_group_id.as_deref() {
            Some(g) => hasher.update(escape_hash_field(g).as_bytes()),
            None => hasher.update(b"-"),
        }
        hasher.update(b";");
    }
    // Lens parameters shape the bearings the rotations were solved from.
    hasher.update(b";lens_groups:");
    hasher.update(serde_json::to_vec(&project.lens_groups).unwrap_or_else(|_| Vec::new()));
    if revision == InputsHashRevision::Current {
        if let Some(metadata) = inferred_lens_metadata_bytes(project) {
            hasher.update(b";lens_metadata:");
            hasher.update(metadata);
        }
    }
    // The optimize configuration selects the solve itself (self-calibration
    // modes re-solve lens+pose jointly, optimize_viewpoint switches to the
    // translation-capable V2 path, fixed images pin poses): a stored
    // rotation-only solution must never survive an edit here.
    hasher.update(b";optimize:");
    let optimize = if revision == InputsHashRevision::WholeOptimize {
        serde_json::to_vec(&project.optimize).unwrap_or_default()
    } else {
        geometry_optimize_bytes(project.optimize.as_ref())
    };
    hasher.update(optimize);
    // Level-in-second-pass bakes a world
    // rotation derived from the straighten constraints into the stored poses,
    // so the constraints must invalidate the stored solution while that mode
    // is enabled. Gated on the flag so default-off projects keep their
    // historical hash bytes (and their stored solutions) unchanged.
    if project
        .optimize
        .as_ref()
        .is_some_and(|o| o.level_second_pass)
    {
        hasher.update(b";straighten:");
        hasher.update(
            serde_json::to_vec(&project.straighten_constraints).unwrap_or_else(|_| Vec::new()),
        );
    } else if project.metadata_placement.level_from_lines {
        // Explicit constraints take precedence over automatic image lines.
        let has_constraints = project
            .straighten_constraints
            .as_ref()
            .is_some_and(|lines| !lines.is_empty());
        hasher.update(b";line_level_explicit_constraints:");
        hasher.update([u8::from(has_constraints)]);
    }
    // Sequence pose locks / alignment-camera seeds shape the same solve.
    hasher.update(b";sequence:");
    hasher.update(serde_json::to_vec(&project.sequence).unwrap_or_else(|_| Vec::new()));
    // Stereo and metadata placement feed initial poses / viewpoint images.
    hasher.update(b";stereo:");
    hasher.update(serde_json::to_vec(&project.stereo).unwrap_or_else(|_| Vec::new()));
    hasher.update(b";metadata_placement:");
    hasher.update(serde_json::to_vec(&project.metadata_placement).unwrap_or_else(|_| Vec::new()));
    hex::encode(hasher.finalize())
}

/// Escape the framing delimiters (`\`, `=`, `;`) in a free-form id hashed
/// into the camera-solution inputs fingerprint. Ids without delimiters
/// pass through unchanged (so historical hash bytes are preserved); the
/// backslash itself is escaped first so the encoding is injective.
fn escape_hash_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '=' => out.push_str("\\e"),
            ';' => out.push_str("\\s"),
            _ => out.push(c),
        }
    }
    out
}

/// The metadata [`aurastitch_core::lens::grouping::infer_lens_groups`] reads:
/// lens and focal length pick the group, the field of view its starting
/// focal. `None` when the project has lens groups of its own or no such
/// metadata, which keeps the fingerprint of those projects as it was.
fn inferred_lens_metadata_bytes(project: &AuraProjectV1) -> Option<Vec<u8>> {
    if !project.lens_groups.is_empty() {
        return None;
    }
    let by_metadata = !project
        .optimize
        .as_ref()
        .is_some_and(|o| matches!(o.lens_grouping.as_str(), "single" | "dimensions"));
    let metadata: Vec<_> = project
        .images
        .iter()
        .map(|image| {
            // Loading a project fills an absent `exif` from the source
            // metadata; reading it the same way survives a save.
            let exif = image.exif.as_ref().or(image.source_metadata.as_ref())?;
            let lens = by_metadata
                .then(|| exif.lens_model.as_ref().map(|m| m.to_ascii_lowercase()))
                .flatten();
            let focal = by_metadata.then_some(exif.focal_length_mm).flatten();
            let fov = exif.fov_horiz_deg_35mm;
            (lens.is_some() || focal.is_some() || fov.is_some()).then_some((lens, focal, fov))
        })
        .collect();
    metadata
        .iter()
        .any(Option::is_some)
        .then(|| serde_json::to_vec(&metadata).unwrap_or_default())
}

fn geometry_optimize_bytes(optimize: Option<&ProjectOptimizeV1>) -> Vec<u8> {
    let Some(optimize) = optimize else {
        return b"null".to_vec();
    };
    let default = ProjectOptimizeV1::default();
    let mut geometry = optimize.clone();
    geometry.vignetting = default.vignetting.clone();
    geometry.vignetting_terms = default.vignetting_terms;
    geometry.vignetting_lambda = default.vignetting_lambda;
    geometry.vignetting_anchor_weight = default.vignetting_anchor_weight;
    geometry.vignetting_smoothness_weight = default.vignetting_smoothness_weight;
    geometry.vignetting_monotone_weight = default.vignetting_monotone_weight;
    geometry.vignetting_endlimit = default.vignetting_endlimit;
    geometry.vignetting_endlimit_weight = default.vignetting_endlimit_weight;
    let bytes = serde_json::to_vec(&geometry).unwrap_or_default();
    // Creating an optimizer section for vignetting alone is common. Its
    // geometry defaults match the absent section.
    if bytes == serde_json::to_vec(&default).unwrap_or_default() {
        b"null".to_vec()
    } else {
        bytes
    }
}

/// Build a camera solution for `project` from solved poses (one per image, in
/// `project.images` order). Returns `None` when the pose count does not match
/// the image count — the caller should simply skip persisting then.
pub fn build_camera_solution(
    project: &AuraProjectV1,
    cameras: &[aurastitch_core::types::CameraPose],
    solver: &str,
    mean_reprojection_error_px: f64,
) -> Option<aurastitch_core::observations::schema::ProjectCameraSolutionV1> {
    build_camera_solution_with_placement(project, cameras, solver, mean_reprojection_error_px, None)
}

/// [`build_camera_solution`] plus a deterministic metadata-placement
/// provenance summary (seeded priors + auto-level outcome) recorded on the
/// solution. Pass `None` for solves without metadata placement.
pub fn build_camera_solution_with_placement(
    project: &AuraProjectV1,
    cameras: &[aurastitch_core::types::CameraPose],
    solver: &str,
    mean_reprojection_error_px: f64,
    placement: Option<aurastitch_core::alignment::metadata_placement::MetadataPlacementSummary>,
) -> Option<aurastitch_core::observations::schema::ProjectCameraSolutionV1> {
    if cameras.len() != project.images.len() || project.images.is_empty() {
        return None;
    }
    let poses = project
        .images
        .iter()
        .zip(cameras.iter())
        .map(|(img, cam)| (img.id, cam.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    Some(
        aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
            // v2 = solver world frame is y-up (ADR-0011). v1 solutions carry
            // the pre-fix y-down frame and are rejected on reuse.
            version: 2,
            poses,
            inputs_hash: camera_solution_inputs_hash(project),
            mean_reprojection_error_px,
            solver: solver.to_string(),
            placement,
        },
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectOptimizeV1 {
    #[serde(default = "default_lens_grouping")]
    pub lens_grouping: String, // exif|dimensions|single
    #[serde(default = "default_focal_bin_mm")]
    pub focal_bin_mm: f64,

    #[serde(default = "default_true")]
    pub optimize_poses: bool,
    #[serde(default)]
    pub fixed_images: Vec<u32>,

    #[serde(default)]
    pub optimize_lens: bool,
    #[serde(default)]
    pub optimize_distortion: bool,
    #[serde(default)]
    pub optimize_principal_point: bool,
    #[serde(default)]
    pub optimize_shift: bool,
    #[serde(default)]
    pub optimize_viewpoint: bool,
    #[serde(default = "default_viewpoint_plane_axis")]
    pub viewpoint_plane_axis: String,
    #[serde(default = "default_robust_loss")]
    pub robust_loss: String,
    #[serde(default)]
    pub lens_regularization: aurastitch_core::observations::schema::LensRegularizationV1,
    #[serde(default = "default_self_calib")]
    pub self_calib: String,
    #[serde(default = "default_self_calib_iters")]
    pub self_calib_iters: u32,

    /// Allow optimizing rolling shutter parameters on lens groups.
    #[serde(default)]
    pub optimize_rolling_shutter: bool,

    /// Optional project-level rolling shutter defaults applied to inferred lens groups.
    ///
    /// When set, this is applied to any lens group that does not already define rolling shutter
    /// parameters.
    #[serde(default)]
    pub rolling_shutter_default: Option<aurastitch_core::lens::RollingShutterParamsV1>,

    #[serde(default = "default_vignetting_mode")]
    pub vignetting: String, // auto|off|estimate|on
    #[serde(default = "default_vignetting_terms")]
    pub vignetting_terms: u8,
    #[serde(default = "default_vignetting_lambda")]
    pub vignetting_lambda: f64,
    /// Vignetting shape-regularizer weights (see
    /// `aurastitch_core::photometric::vignetting::VignettingRegularization`
    /// for the semantics and the default-weight rationale).
    #[serde(default = "default_vignetting_anchor_weight")]
    pub vignetting_anchor_weight: f64,
    #[serde(default = "default_vignetting_smoothness_weight")]
    pub vignetting_smoothness_weight: f64,
    #[serde(default = "default_vignetting_monotone_weight")]
    pub vignetting_monotone_weight: f64,
    /// Outer transmission floor `T(1) >= endlimit` (`<= 0` disables).
    #[serde(default = "default_vignetting_endlimit")]
    pub vignetting_endlimit: f64,
    #[serde(default = "default_vignetting_endlimit_weight")]
    pub vignetting_endlimit_weight: f64,

    #[serde(default = "default_ca_mode")]
    pub ca: String, // off|estimate|on
    #[serde(default = "default_ca_model")]
    pub ca_model: String, // scale

    /// Per-image optimize exclusions: image ids whose
    /// pose parameters are held fixed during the solve (the Optimizer
    /// panel's "Optimize per image" matrix / "Use control points of"
    /// checklist). `None` (older projects, migration default) = every image
    /// is optimized — historical behavior, no change. Their control points
    /// still constrain the other images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_images: Option<Vec<u32>>,

    /// Level in a second pass: after the main solve, a second pass solves a
    /// single shared world-level rotation (the horizon) from the
    /// horizontal/vertical line constraints (`straighten_constraints`) only and
    /// bakes it into the solved poses. Default false — projects that never set
    /// it solve exactly as before; skipped at serialization so legacy JSON
    /// round-trips byte-identically.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub level_second_pass: bool,

    /// Per-image viewpoint participation (Reset / Keep / Optimize): image id →
    /// mode. `None` (older projects, migration default) = every image
    /// `optimize` — the historical global behavior, byte-identical. Consumed by
    /// the V2 viewpoint solve: `keep` freezes that image's viewpoint
    /// translation at its current value, `reset` zeroes it and excludes it from
    /// the solve; V1 (rotation-only) ignores viewpoint entirely. Meaningful for
    /// images with `viewpoint_correction` enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewpoint_modes:
        Option<BTreeMap<u32, aurastitch_core::observations::schema::ImageViewpointMode>>,
}

fn default_true() -> bool {
    true
}

fn default_robust_loss() -> String {
    "huber".to_string()
}

fn default_self_calib() -> String {
    "off".to_string()
}

fn default_self_calib_iters() -> u32 {
    5
}

fn default_viewpoint_plane_axis() -> String {
    "z".to_string()
}

fn default_lens_grouping() -> String {
    "exif".to_string()
}

fn default_focal_bin_mm() -> f64 {
    0.5
}

fn default_vignetting_mode() -> String {
    "off".to_string()
}

fn default_vignetting_terms() -> u8 {
    3
}

fn default_vignetting_lambda() -> f64 {
    0.1
}

fn default_vignetting_anchor_weight() -> f64 {
    64.0
}

fn default_vignetting_smoothness_weight() -> f64 {
    0.01
}

fn default_vignetting_monotone_weight() -> f64 {
    64.0
}

fn default_vignetting_endlimit() -> f64 {
    0.25
}

fn default_vignetting_endlimit_weight() -> f64 {
    64.0
}

fn default_saturation_threshold() -> f64 {
    0.999
}

fn default_photometric_response() -> String {
    "srgb".to_string()
}

fn default_ca_mode() -> String {
    "off".to_string()
}

fn default_ca_model() -> String {
    "scale".to_string()
}

impl Default for ProjectOptimizeV1 {
    fn default() -> Self {
        Self {
            lens_grouping: default_lens_grouping(),
            focal_bin_mm: default_focal_bin_mm(),
            optimize_poses: true,
            fixed_images: vec![],
            optimize_lens: false,
            optimize_distortion: false,
            optimize_principal_point: false,
            optimize_shift: false,
            optimize_viewpoint: false,
            viewpoint_plane_axis: default_viewpoint_plane_axis(),
            robust_loss: default_robust_loss(),
            lens_regularization: Default::default(),
            self_calib: default_self_calib(),
            self_calib_iters: default_self_calib_iters(),
            optimize_rolling_shutter: false,
            rolling_shutter_default: None,
            vignetting: default_vignetting_mode(),
            vignetting_terms: default_vignetting_terms(),
            vignetting_lambda: default_vignetting_lambda(),
            vignetting_anchor_weight: default_vignetting_anchor_weight(),
            vignetting_smoothness_weight: default_vignetting_smoothness_weight(),
            vignetting_monotone_weight: default_vignetting_monotone_weight(),
            vignetting_endlimit: default_vignetting_endlimit(),
            vignetting_endlimit_weight: default_vignetting_endlimit_weight(),
            ca: default_ca_mode(),
            ca_model: default_ca_model(),
            excluded_images: None,
            level_second_pass: false,
            viewpoint_modes: None,
        }
    }
}

impl ProjectOptimizeV1 {
    pub fn to_observations_optimize(&self) -> aurastitch_core::observations::schema::OptimizeV1 {
        aurastitch_core::observations::schema::OptimizeV1 {
            optimize_poses: self.optimize_poses,
            fixed_images: self.fixed_images.clone(),
            optimize_lens: self.optimize_lens,
            optimize_distortion: self.optimize_distortion,
            optimize_principal_point: self.optimize_principal_point,
            optimize_shift: self.optimize_shift,
            optimize_viewpoint: self.optimize_viewpoint,
            viewpoint_plane_axis: self.viewpoint_plane_axis.clone(),
            robust_loss: self.robust_loss.clone(),
            lens_regularization: self.lens_regularization.clone(),
            self_calib: self.self_calib.clone(),
            self_calib_iters: self.self_calib_iters,
            optimize_rolling_shutter: self.optimize_rolling_shutter,
            viewpoint_modes: self.viewpoint_modes.clone().unwrap_or_default(),
        }
    }
}

impl PhotometricSettingsV1 {
    /// Defaults for a new capture. Keep the legacy serde defaults separate
    /// so opening an existing project preserves its authored color.
    /// Settings for a project created from new captures, shared by every
    /// entry point (desktop session, CLI `align`/`stitch`, SDK, engine): the
    /// source white balance, optimum seams (graphcut at half
    /// resolution with an 8 px min-cut refine) and automatic deghosting.
    /// Without seams a large overlap is a plain average whose frame edges
    /// show as exposure steps and whose moving content ghosts. Serde
    /// defaults (`Self::default()`) stay unchanged so older project files
    /// keep their meaning.
    pub fn for_new_capture() -> Self {
        Self {
            wb_kelvin:
                aurastitch_core::photometric::white_balance::WhiteBalanceParams::AS_SHOT_KELVIN,
            seam: "on".to_string(),
            seam_mode: "graphcut".to_string(),
            seam_precision: -1,
            seam_mincut_band: 8,
            deghost: "auto".to_string(),
            ..Self::default()
        }
    }
}

impl Default for PhotometricSettingsV1 {
    fn default() -> Self {
        Self {
            exposure_comp: default_exposure_comp(),
            exposure_mode: default_exposure_mode(),
            seam: default_seam(),
            seam_mode: default_seam_mode(),
            mask_behavior: default_mask_behavior(),
            seam_priority_weight: default_seam_priority_weight(),
            seam_smoothness_weight: default_seam_smoothness_weight(),
            seam_levels: default_seam_levels(),
            seam_mincut_band: 0,
            seam_precision: 0,
            seam_init: aurastitch_core::seam::SeamInit::Greedy,
            blend: default_blend(),
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_auto: default_exposure_fusion_auto(),
            exposure_fusion_single: false,
            exposure_fusion_sigma: default_exposure_fusion_sigma(),
            exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
            wb_kelvin: default_wb_kelvin(),
            wb_tint: default_wb_tint(),
            zero_overlap: false,
            exposure_reference_id: None,
            excluded_images: None,
            vignetting_strength: default_vignetting_strength(),
            saturation_threshold: default_saturation_threshold(),
            response: default_photometric_response(),
            localwarp: default_localwarp(),
            overlap_min: default_overlap_min(),
            flow_pairs_max: default_flow_pairs_max(),
            flow_res: default_flow_res(),
            flow_algo: default_flow_algo(),
            flow_max_mag_px: default_flow_max_mag_px(),
            flow_sample_step: default_flow_sample_step(),
            flow_patch_radius: default_flow_patch_radius(),
            flow_conf_min: default_flow_conf_min(),
            flow_texture_grad_min: default_flow_texture_grad_min(),
            mesh_nx: None,
            mesh_ny: None,
            mesh_fit_iterations: default_mesh_fit_iterations(),
            mesh_fit_step: default_mesh_fit_step(),
            mesh_lambda_smooth: default_mesh_lambda_smooth(),
            mesh_lambda_mag: default_mesh_lambda_mag(),
            mesh_max_disp_px: default_mesh_max_disp_px(),
            mesh_conf_min: default_mesh_conf_min(),
            deghost: default_deghost(),
            deghost_preset: default_deghost_preset(),
            ghost_res: default_ghost_res(),
            deghost_mode: default_deghost_mode(),
            deghost_bias_weight: default_deghost_bias_weight(),
            deghost_smooth_radius: default_deghost_smooth_radius(),
            deghost_min_views: default_deghost_min_views(),
            deghost_threshold: default_deghost_threshold(),
            deghost_dev_max: default_deghost_dev_max(),
            deghost_texture_grad_min: default_deghost_texture_grad_min(),
            hole_fill: default_hole_fill(),
            hole_fill_iterations: default_hole_fill_iterations(),
            hole_fill_max_area: default_hole_fill_max_area(),
            hdr_workflow: Default::default(),
            hdr_raw_motion_rejection: false,
            hdr_merge_using: None,
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
        }
    }
}

impl Default for OutputSettingsV1 {
    fn default() -> Self {
        Self {
            format: default_output_format(),
            ldr_profile: None,
            hdr_profile: None,
            colorspace: default_colorspace(),
            input_assume: default_input_assume(),
            stereo_layout: default_output_stereo_layout(),
            dither: Default::default(),
            blend_planes: false,
            hdr_blend_planes: false,
        }
    }
}

impl OutputSettingsV1 {
    pub fn requested_ldr_profile(&self) -> String {
        self.ldr_profile
            .as_deref()
            .map(|s| s.to_string())
            .unwrap_or_else(|| self.colorspace.clone())
    }

    pub fn requested_hdr_profile(&self) -> String {
        self.hdr_profile
            .as_deref()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "linear".to_string())
    }
}

impl AuraProjectV1 {
    /// The source camera EXIF an output carries (make, model, capture date,
    /// aperture and ISO): taken from the first image with EXIF, plus the
    /// project GPS under the same `use_source_gps` flag as the XMP. `None` when
    /// the project opts out (`metadata.copy_source_exif = false`) or there is
    /// nothing to write.
    pub fn output_exif(&self) -> Option<aurastitch_core::export::exif::OutputExif> {
        if self.metadata.copy_source_exif == Some(false) {
            return None;
        }
        let src = self
            .images
            .iter()
            .find_map(|img| img.exif.as_ref().filter(|e| e.has_exif));
        let (date_time_original, offset_time_original) = src
            .and_then(|e| e.capture_time.as_deref())
            .and_then(aurastitch_core::export::exif::exif_date_time)
            .map_or((None, None), |(d, o)| (Some(d), o));
        let gps = self
            .metadata
            .gps
            .as_ref()
            .filter(|_| self.metadata.use_source_gps.unwrap_or(true))
            .map(|g| aurastitch_core::export::metadata::GpsMetadata {
                lat_deg: g.lat_deg,
                lon_deg: g.lon_deg,
                alt_m: g.alt_m,
            });
        let exif = aurastitch_core::export::exif::OutputExif {
            make: src.and_then(|e| e.make_name.clone()),
            model: src.and_then(|e| e.model_name.clone()),
            software: format!("AuraStitch {}", env!("CARGO_PKG_VERSION")),
            date_time_original,
            offset_time_original,
            f_number: src.and_then(|e| e.f_number),
            iso: src.and_then(|e| e.iso),
            gps,
            resolution_ppi: self.metadata.resolution_ppi.map(f64::from),
        };
        (!exif.is_empty()).then_some(exif)
    }
}

impl AuraProjectV1 {
    pub fn response_curve_by_id(
        &self,
        id: &str,
    ) -> Option<&aurastitch_core::hdr::ResponseCurveAssetV1> {
        self.response_curves.iter().find(|curve| curve.id == id)
    }

    /// The effective fusion-single activation predicate:
    /// `photometric.exposure_fusion_single` AND every image renders as its
    /// own single exposure. Grouping parity with the pipeline's
    /// `group_images_by_bracket`: with the HDR workflow off, bracket labels
    /// are ignored (every image is its own blend input); otherwise no two
    /// images may share a `bracket_id`. On a bracketed project the flag is a
    /// documented no-op (the merged bracket planes already carry the
    /// exposure spread this flag creates for single exposures).
    pub fn fusion_single_effective(&self) -> bool {
        if !self.photometric.exposure_fusion_single {
            return false;
        }
        if self.photometric.hdr_workflow == aurastitch_core::hdr::HdrWorkflow::None {
            return true;
        }
        let mut seen: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        self.images.iter().all(|image| match &image.bracket_id {
            Some(bid) => seen.insert(bid.as_str()),
            None => true,
        })
    }

    pub fn normalized_camera_model_key_for_image(&self, image_id: u32) -> Option<String> {
        let image = self.images.get(image_id as usize)?;
        normalized_camera_model_key(
            image
                .camera_metadata_override
                .as_ref()
                .and_then(|value| value.camera_make.as_deref())
                .or_else(|| {
                    image
                        .exif
                        .as_ref()
                        .and_then(|exif| exif.make_name.as_deref())
                })
                .or_else(|| {
                    image
                        .source_metadata
                        .as_ref()
                        .and_then(|exif| exif.make_name.as_deref())
                }),
            image
                .camera_metadata_override
                .as_ref()
                .and_then(|value| value.camera_model.as_deref())
                .or_else(|| {
                    image
                        .exif
                        .as_ref()
                        .and_then(|exif| exif.model_name.as_deref())
                })
                .or_else(|| {
                    image
                        .source_metadata
                        .as_ref()
                        .and_then(|exif| exif.model_name.as_deref())
                }),
        )
    }

    pub fn effective_response_curve_selection_for_image(
        &self,
        image_id: u32,
    ) -> aurastitch_core::hdr::ResponseCurveSelectionV1 {
        if let Some(selection) = self.image_response_curves.get(&image_id) {
            return selection.clone();
        }
        let lens_group_id = self
            .images
            .get(image_id as usize)
            .and_then(|image| image.lens_group_id.as_ref());
        if let Some(lens_group_id) = lens_group_id {
            if let Some(selection) = self.lens_group_response_curves.get(lens_group_id) {
                return selection.clone();
            }
        }
        aurastitch_core::hdr::ResponseCurveSelectionV1::Auto
    }

    pub fn effective_response_curve_asset_for_image(
        &self,
        image_id: u32,
    ) -> Option<&aurastitch_core::hdr::ResponseCurveAssetV1> {
        match self.effective_response_curve_selection_for_image(image_id) {
            aurastitch_core::hdr::ResponseCurveSelectionV1::Linear => None,
            aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id } => {
                self.response_curve_by_id(&asset_id)
            }
            aurastitch_core::hdr::ResponseCurveSelectionV1::Auto => self
                .normalized_camera_model_key_for_image(image_id)
                .and_then(|camera_model_key| {
                    self.response_curves.iter().find(|curve| {
                        curve.camera_model_key.as_deref() == Some(camera_model_key.as_str())
                    })
                }),
        }
    }

    pub fn estimate_response_curve_for_bracket_id(
        &self,
        project_dir: &Path,
        bracket_id: &str,
        source_label: Option<&str>,
        tool_version: &str,
    ) -> anyhow::Result<aurastitch_core::hdr::ResponseCurveEstimateV1> {
        let image_ids: Vec<u32> = self
            .images
            .iter()
            .filter(|image| image.bracket_id.as_deref() == Some(bracket_id))
            .map(|image| image.id)
            .collect();
        if image_ids.len() < 2 {
            anyhow::bail!(
                "bracket '{}' needs at least 2 images to estimate a response curve",
                bracket_id
            );
        }

        let mut images = Vec::with_capacity(image_ids.len());
        let mut exposure_values = Vec::with_capacity(image_ids.len());
        for image_id in &image_ids {
            let image = &self.images[*image_id as usize];
            let path = project_dir.join(&image.image.path);
            images.push(
                image::open(&path)
                    .with_context(|| format!("open bracket image {}", path.display()))?,
            );
            exposure_values.push(image.exposure_value.unwrap_or(1.0));
        }

        let mut camera_model_key: Option<String> = None;
        for &image_id in &image_ids {
            if let Some(key) = self.normalized_camera_model_key_for_image(image_id) {
                match camera_model_key.as_deref() {
                    None => camera_model_key = Some(key),
                    Some(existing) if existing == key => {}
                    Some(existing) => {
                        anyhow::bail!(
                            "bracket '{}' mixes camera models ('{}' vs '{}'); response-curve estimation requires a single camera model",
                            bracket_id,
                            existing,
                            key
                        );
                    }
                }
            }
        }
        let camera_model_key = camera_model_key.or_else(|| Some("unknown".to_string()));

        aurastitch_core::hdr::estimate_response_curve_from_bracketed_set(
            &images,
            &exposure_values,
            camera_model_key.as_deref(),
            source_label,
            tool_version,
        )
        .map_err(|err| anyhow::anyhow!(err.to_string()))
    }

    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!(
                "unsupported project version {} (this build supports v1; downgrades are not supported)",
                self.version
            );
        }
        for (idx, img) in self.images.iter().enumerate() {
            let expected = idx as u32;
            if img.id != expected {
                anyhow::bail!(
                    "project images must be ordered with id == index; at index {idx} found id={} expected {expected}",
                    img.id
                );
            }
            if let Some(override_value) = img.camera_metadata_override.as_ref() {
                override_value
                    .validate_basic(&format!("images[{idx}].camera_metadata_override"))?;
            }
            // Blend Priority (`blendpriority`): the IPC/UI edit
            // surface accepts 0..=10000 (neutral 100; keeps the crossfade
            // share factor blend_priority/100 finite and bounded), so a
            // hand-edited project outside that range is rejected here for the
            // same contract. The field is schema-new, so no legacy project can
            // carry a value.
            if img.blend_priority > 10000 {
                anyhow::bail!(
                    "images[{idx}].blend_priority must be within 0..=10000 (neutral 100), got {}",
                    img.blend_priority
                );
            }
        }

        for (group_id, override_value) in &self.lens_group_camera_overrides {
            if group_id.trim().is_empty() {
                anyhow::bail!("lens_group_camera_overrides contains an empty lens group id key");
            }
            override_value.validate_basic(&format!("lens_group_camera_overrides[{group_id}]"))?;
        }

        if let Some(ref_id) = self.planar.reference_image_id {
            if (ref_id as usize) >= self.images.len() {
                anyhow::bail!(
                    "planar.reference_image_id references unknown image id {ref_id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
        }
        for id in self.masks.keys() {
            if (*id as usize) >= self.images.len() {
                if self.images.is_empty() {
                    anyhow::bail!("mask references unknown image id {id}; project has no images");
                }
                anyhow::bail!(
                    "mask references unknown image id {id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
        }

        // Sequence settings.
        if let Some(seq) = self.sequence.as_ref() {
            if seq.enabled {
                if let Some(lock) = seq.alignment_lock.as_ref() {
                    if lock.version != 1 {
                        anyhow::bail!(
                            "unsupported sequence alignment lock version {}",
                            lock.version
                        );
                    }
                    if !lock.cameras.is_empty() && lock.cameras.len() != self.images.len() {
                        anyhow::bail!(
                            "sequence alignment lock camera count mismatch: lock={} project={}",
                            lock.cameras.len(),
                            self.images.len()
                        );
                    }
                    for &(a, b) in &lock.connected_pairs {
                        if (a as usize) >= self.images.len() || (b as usize) >= self.images.len() {
                            anyhow::bail!(
                                "sequence alignment lock connected_pairs references out-of-range image indices ({a}, {b}); valid range is 0..{}",
                                self.images.len().saturating_sub(1)
                            );
                        }
                    }
                }
            }
        }

        // Control point assistant settings.
        for (&id, rects) in &self.control_point_assistant.exclusion_rects {
            if (id as usize) >= self.images.len() {
                anyhow::bail!(
                    "control_point_assistant.exclusion_rects references unknown image id {id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
            for (idx, r) in rects.iter().enumerate() {
                if r.w == 0 || r.h == 0 {
                    anyhow::bail!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] has zero w/h"
                    );
                }
                let _ = r.x.checked_add(r.w).ok_or_else(|| {
                    anyhow::anyhow!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] x+w overflows u32"
                    )
                })?;
                let _ = r.y.checked_add(r.h).ok_or_else(|| {
                    anyhow::anyhow!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] y+h overflows u32"
                    )
                })?;
            }
        }
        match self
            .control_point_assistant
            .sensitivity_preset
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "default" | "dark_low_texture" => {}
            other => anyhow::bail!(
                "unsupported control_point_assistant.sensitivity_preset='{other}' (expected default|dark_low_texture)"
            ),
        }
        if let Some(plugin_id) = self.control_point_assistant.generator_plugin.as_deref() {
            let plugin_id = plugin_id.trim();
            if plugin_id.is_empty() {
                anyhow::bail!(
                    "control_point_assistant.generator_plugin must not be empty when set"
                );
            }
            if !plugin_id.starts_with("cpgen:") {
                anyhow::bail!(
                    "unsupported control_point_assistant.generator_plugin='{plugin_id}' (expected cpgen:* plugin id)"
                );
            }
        }
        for (&id, placement) in &self.metadata_placement.images {
            if (id as usize) >= self.images.len() {
                anyhow::bail!(
                    "metadata_placement.images references unknown image id {id}; valid range is 0..{}",
                    self.images.len()
                );
            }
            if let Some(prior) = placement.prior.as_ref() {
                if prior.image_idx != id {
                    anyhow::bail!(
                        "metadata_placement.images[{id}].prior.image_idx={} must match the map key",
                        prior.image_idx
                    );
                }
            }
        }

        // Per-image viewpoint modes: keys are
        // image ids, same contract as masks/metadata_placement.images.
        if let Some(modes) = self
            .optimize
            .as_ref()
            .and_then(|o| o.viewpoint_modes.as_ref())
        {
            for &id in modes.keys() {
                if (id as usize) >= self.images.len() {
                    anyhow::bail!(
                        "optimize.viewpoint_modes references unknown image id {id}; valid range is 0..{}",
                        self.images.len()
                    );
                }
            }
        }

        for patch in &self.patches {
            match &patch.source {
                aurastitch_core::patch::PatchSource::Image { image_id, .. } => {
                    if (*image_id as usize) >= self.images.len() {
                        anyhow::bail!(
                            "patch '{}' references unknown image id {}; valid range is 0..{}",
                            patch.id,
                            image_id,
                            self.images.len().saturating_sub(1)
                        );
                    }
                }
                aurastitch_core::patch::PatchSource::Clone { .. } => {}
                aurastitch_core::patch::PatchSource::ExternalLayer {
                    rgb_path,
                    alpha_path,
                    encoding,
                    scale_num,
                    scale_den,
                    ..
                } => {
                    if rgb_path.as_os_str().is_empty() {
                        anyhow::bail!(
                            "patch '{}' external_layer.rgb_path must be non-empty",
                            patch.id
                        );
                    }
                    if let Some(ap) = alpha_path.as_ref() {
                        if ap.as_os_str().is_empty() {
                            anyhow::bail!(
                                "patch '{}' external_layer.alpha_path must be non-empty when present",
                                patch.id
                            );
                        }
                    }
                    if *scale_num == 0 || *scale_den == 0 {
                        anyhow::bail!(
                            "patch '{}' external_layer.scale_num/scale_den must be non-zero",
                            patch.id
                        );
                    }
                    match encoding.to_ascii_lowercase().as_str() {
                        "srgb" | "linear" => {}
                        other => anyhow::bail!(
                            "patch '{}' external_layer.encoding must be srgb|linear (got '{other}')",
                            patch.id
                        ),
                    }
                }
            }
        }

        if let Some(rig) = self.rig.as_ref() {
            rig.validate_basic(self.images.len())?;
        }

        if let Some(stereo) = self.stereo.as_ref() {
            stereo.validate_basic(self)?;
        }
        if self.editor.output_width == 0 {
            anyhow::bail!("editor output_width must be non-zero");
        }
        if self.editor.output_height == 0 {
            anyhow::bail!("editor output_height must be non-zero");
        }
        // Keep hand-edited / UI-written projects inside the range the CLI
        // advertises and the solvers support.
        if let Some(levels) = self.photometric.multiband_levels {
            if levels == 0 || levels > 8 {
                anyhow::bail!("photometric.multiband_levels must be within 1..=8, got {levels}");
            }
        }
        if self.photometric.seam_levels > 16 {
            anyhow::bail!(
                "photometric.seam_levels must be within 0..=16, got {}",
                self.photometric.seam_levels
            );
        }
        if self.photometric.seam_mincut_band > 256 {
            anyhow::bail!(
                "photometric.seam_mincut_band must be within 0..=256, got {}",
                self.photometric.seam_mincut_band
            );
        }
        // The value is a
        // NEGATIVE log2 downscale of the seam solve. Positive values are
        // meaningless here and rejected.
        if self.photometric.seam_precision > 0 {
            anyhow::bail!(
                "photometric.seam_precision must be <= 0 (negative log2 downscale of the seam solve, 0 = full resolution), got {}",
                self.photometric.seam_precision
            );
        }
        // Exposure-fusion sigma (slider 0..=1): zero would degenerate the
        // well-exposedness Gaussian (divide by zero), negatives are
        // meaningless, >1 leaves the slider range.
        if self.photometric.exposure_fusion_sigma <= 0.0
            || self.photometric.exposure_fusion_sigma > 1.0
        {
            anyhow::bail!(
                "photometric.exposure_fusion_sigma must be within 0 < sigma <= 1, got {}",
                self.photometric.exposure_fusion_sigma
            );
        }
        // Seam weights feed multiplicative cost factors: the min-cut edge
        // capacities (`base.lambda * smoothness_weight`, `(delta+0.01) *
        // smoothness_weight`) and the ICM cost mix are proportional to
        // them, so a negative value turns every capacity negative (the
        // graph cut silently degenerates in release and debug_assert!s in
        // debug) and rewards boundaries instead of penalizing them. Zero is
        // meaningful (disables the respective term); negatives are not.
        if self.photometric.seam_smoothness_weight < 0.0 {
            anyhow::bail!(
                "photometric.seam_smoothness_weight must be >= 0, got {}",
                self.photometric.seam_smoothness_weight
            );
        }
        if self.photometric.seam_priority_weight < 0.0 {
            anyhow::bail!(
                "photometric.seam_priority_weight must be >= 0, got {}",
                self.photometric.seam_priority_weight
            );
        }
        // Fusion-single is a fusion MODIFIER, not an independent blend mode:
        // without explicit exposure fusion it has nothing to modify. Explicit
        // `exposure_fusion = true` is required; auto-fusion
        // (`exposure_fusion_auto`, ADR-0012) alone does not activate it.
        if self.photometric.exposure_fusion_single && !self.photometric.exposure_fusion {
            anyhow::bail!(
                "photometric.exposure_fusion_single requires photometric.exposure_fusion = true \
                 (it modifies exposure fusion, it does not enable it)"
            );
        }
        if self.editor_ui.overlays.grid_density == 0 {
            anyhow::bail!("editor_ui.overlays.grid_density must be non-zero");
        }
        if !self.editor_ui.detail_viewer.zoom.is_finite()
            || self.editor_ui.detail_viewer.zoom <= 0.0
        {
            anyhow::bail!("editor_ui.detail_viewer.zoom must be finite and > 0");
        }

        self.editor_ui
            .annotations
            .validate_basic()
            .with_context(|| "invalid editor_ui.annotations".to_string())?;

        self.parallax
            .validate_basic()
            .map_err(|e| anyhow::anyhow!("invalid parallax settings: {e}"))?;

        match self.output.format.as_str() {
            "png" | "png16" | "jpg" | "jpeg" | "tiff16" | "tiff16f" | "tiff32f" | "exr" | "dng"
            | "jxl" | "jxl16" | "jp2" | "psd" | "psd16" | "psb" | "psb16" => {}
            other => anyhow::bail!("unsupported output.format={other}"),
        }

        // Blend planes are not available for DNG output. Rejected here so
        // project load/save, `validate`, batch, and the desktop flows all
        // surface the same clear error before any render starts.
        if self.output.blend_planes && self.output.format.eq_ignore_ascii_case("dng") {
            anyhow::bail!(
                "output.blend_planes is not available for DNG output; \
                 use a TIFF-family output format instead"
            );
        }

        // HDR planes + merge-using: the HDR flag selects the float format of
        // the SAME `<stem>_exposure_<n>.tif` files, so the two flags are mutually
        // exclusive; the DNG gate is shared with the LDR flag; and the
        // merge-using selector is only meaningful when the HDR planes it
        // consumes are enabled and no bracket pre-merge is configured (the two
        // HDR arms are opposites: merge-then-blend collapses brackets into one
        // image per level before planes could ever form).
        if self.output.hdr_blend_planes && self.output.format.eq_ignore_ascii_case("dng") {
            anyhow::bail!(
                "output.hdr_blend_planes is not available for DNG output; \
                 use a TIFF-family output format instead"
            );
        }
        if self.output.blend_planes && self.output.hdr_blend_planes {
            anyhow::bail!(
                "output.blend_planes and output.hdr_blend_planes are mutually exclusive: \
                 they name the same <stem>_exposure_<n>.tif files in two formats; pick one"
            );
        }
        if self.photometric.hdr_merge_using.is_some() {
            if !self.output.hdr_blend_planes {
                anyhow::bail!(
                    "photometric.hdr_merge_using requires output.hdr_blend_planes: \
                     there are no HDR blend planes to merge"
                );
            }
            if self.photometric.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None {
                anyhow::bail!(
                    "photometric.hdr_merge_using (blend-then-merge) conflicts with \
                     photometric.hdr_workflow={:?} (merge-then-blend): the brackets would be \
                     merged into single images before blend planes could form",
                    self.photometric.hdr_workflow
                );
            }
        }

        // Output color settings. These fields are optional for migration/backwards-compat.
        if let Some(p) = self.output.ldr_profile.as_deref() {
            let p = p.trim().to_ascii_lowercase().replace('-', "_");
            if !aurastitch_core::color::supported_output_profiles()
                .iter()
                .any(|&x| x == p)
            {
                anyhow::bail!("unsupported output.ldr_profile={}", p);
            }
        }
        if let Some(p) = self.output.hdr_profile.as_deref() {
            let p = p.trim().to_ascii_lowercase().replace('-', "_");
            if !aurastitch_core::color::supported_output_profiles()
                .iter()
                .any(|&x| x == p)
            {
                anyhow::bail!("unsupported output.hdr_profile={}", p);
            }
            if p != "auto"
                && p != "linear"
                && p != "linear_display_p3"
                && p != "linear_rec2020"
                && p != "aces_cg"
                && p != "aces2065_1"
            {
                anyhow::bail!(
                    "output.hdr_profile={} must be auto or a linear profile (linear|linear_display_p3|linear_rec2020|aces_cg|aces2065_1)",
                    p
                );
            }
        }

        match self.output.colorspace.as_str() {
            "srgb" | "linear" => {}
            other => anyhow::bail!("unsupported output.colorspace={other}"),
        }
        match self.output.input_assume.as_str() {
            "srgb" | "linear" => {}
            other => anyhow::bail!("unsupported output.input_assume={other}"),
        }

        if let Some(gps) = self.metadata.gps.as_ref() {
            if !gps.lat_deg.is_finite() || gps.lat_deg < -90.0 || gps.lat_deg > 90.0 {
                anyhow::bail!("metadata.gps.lat_deg must be finite and within [-90,90]");
            }
            if !gps.lon_deg.is_finite() || gps.lon_deg < -180.0 || gps.lon_deg > 180.0 {
                anyhow::bail!("metadata.gps.lon_deg must be finite and within [-180,180]");
            }
            if let Some(alt) = gps.alt_m {
                if !alt.is_finite() {
                    anyhow::bail!("metadata.gps.alt_m must be finite");
                }
            }
        }
        for (name, v) in [
            ("heading_deg", self.metadata.heading_deg),
            ("pitch_deg", self.metadata.pitch_deg),
            ("roll_deg", self.metadata.roll_deg),
        ] {
            if let Some(x) = v {
                if !x.is_finite() {
                    anyhow::bail!("metadata.{name} must be finite");
                }
            }
        }
        match self.photometric.seam_mode.as_str() {
            // Built-in/UX aliases.
            "simple" | "graphcut" => {}
            // Plugin IDs: allow explicit seam plugin identifiers.
            other if other.trim().starts_with("seam:") => {}
            other => anyhow::bail!("unsupported photometric.seam_mode={other}"),
        }
        match self.photometric.blend.as_str() {
            // "linear" is a legacy alias for feather blending.
            "feather" | "linear" | "multiband" => {}
            // Opt-in gradient-domain seam corrector (in-memory RGBA8 render
            // path only).
            "gradient" => {}
            // Plugin blend adapters.
            other if other.trim().starts_with("blend:") => {}
            other => anyhow::bail!("unsupported photometric.blend={other}"),
        }
        match self.photometric.mask_behavior.as_str() {
            "transparent" | "seam_only" => {}
            other => anyhow::bail!("unsupported photometric.mask_behavior={other}"),
        }
        match self.photometric.localwarp.as_str() {
            "off" | "mesh" => {}
            other => anyhow::bail!("unsupported photometric.localwarp={other}"),
        }
        match self.photometric.flow_algo.as_str() {
            "block" | "block-v1" => {}
            other => anyhow::bail!("unsupported photometric.flow_algo={other}"),
        }
        match self.photometric.deghost.as_str() {
            "off" | "on" | "auto" => {}
            other => anyhow::bail!("unsupported photometric.deghost={other}"),
        }
        match self.photometric.deghost_preset.as_str() {
            "custom" | "crowds" | "foliage" | "waves" => {}
            other => anyhow::bail!("unsupported photometric.deghost_preset={other}"),
        }
        match self.photometric.deghost_mode.as_str() {
            "soft" | "hard" => {}
            other => anyhow::bail!("unsupported photometric.deghost_mode={other}"),
        }
        match self.photometric.hole_fill.as_str() {
            "off" | "diffuse" => {}
            other => anyhow::bail!("unsupported photometric.hole_fill={other}"),
        }

        crate::lens_profiles::validate_profile_set(&self.lens_profiles)?;
        for (gid, b) in &self.lens_profile_bindings {
            if gid.trim().is_empty() {
                anyhow::bail!("lens_profile_bindings contains empty lens group id key");
            }
            if b.profile_id.trim().is_empty() {
                anyhow::bail!("lens_profile_bindings[{gid}] profile_id must be non-empty");
            }
        }
        for (gid, decision) in &self.lens_db_decisions {
            if gid.trim().is_empty() {
                anyhow::bail!("lens_db_decisions contains empty lens group id key");
            }
            decision.validate_basic(&format!("lens_db_decisions[{gid}]"))?;
        }

        let mut seen_curve_ids = std::collections::BTreeSet::new();
        let mut seen_camera_model_keys = std::collections::BTreeSet::new();
        for curve in &self.response_curves {
            curve.validate_basic()?;
            if !seen_curve_ids.insert(curve.id.clone()) {
                anyhow::bail!("duplicate response curve id '{}'", curve.id);
            }
            if let Some(camera_model_key) = curve.camera_model_key.as_ref() {
                if !seen_camera_model_keys.insert(camera_model_key.clone()) {
                    anyhow::bail!(
                        "duplicate response curve camera_model_key '{}' (v1 supports one curve per camera model)",
                        camera_model_key
                    );
                }
            }
        }
        for (lens_group_id, selection) in &self.lens_group_response_curves {
            if lens_group_id.trim().is_empty() {
                anyhow::bail!("lens_group_response_curves contains an empty lens group id key");
            }
            if let Some(asset_id) = selection.explicit_asset_id() {
                if self.response_curve_by_id(asset_id).is_none() {
                    anyhow::bail!(
                        "lens_group_response_curves[{lens_group_id}] references unknown response curve '{asset_id}'"
                    );
                }
            }
        }
        for (&image_id, selection) in &self.image_response_curves {
            if (image_id as usize) >= self.images.len() {
                anyhow::bail!(
                    "image_response_curves references unknown image id {image_id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
            if let Some(asset_id) = selection.explicit_asset_id() {
                if self.response_curve_by_id(asset_id).is_none() {
                    anyhow::bail!(
                        "image_response_curves[{image_id}] references unknown response curve '{asset_id}'"
                    );
                }
            }
        }

        // Lens group rolling shutter guardrails.
        for g in &self.lens_groups {
            if g.id.trim().is_empty() {
                anyhow::bail!("lens group id must be non-empty");
            }
            if let Some(rs) = g.rolling_shutter {
                if !(rs.yaw_rad.is_finite() && rs.pitch_rad.is_finite() && rs.roll_rad.is_finite())
                {
                    anyhow::bail!(
                        "lens_groups[{}].rolling_shutter parameters must be finite",
                        g.id
                    );
                }
                let max = 0.5f64;
                if rs.yaw_rad.abs() > max || rs.pitch_rad.abs() > max || rs.roll_rad.abs() > max {
                    anyhow::bail!(
                        "lens_groups[{}].rolling_shutter parameters must be within +/-{max} rad",
                        g.id
                    );
                }
            }
        }

        if let Some(opt) = self.optimize.as_ref() {
            if let Some(rs) = opt.rolling_shutter_default {
                if !(rs.yaw_rad.is_finite() && rs.pitch_rad.is_finite() && rs.roll_rad.is_finite())
                {
                    anyhow::bail!("optimize.rolling_shutter_default parameters must be finite");
                }
                let max = 0.5f64;
                if rs.yaw_rad.abs() > max || rs.pitch_rad.abs() > max || rs.roll_rad.abs() > max {
                    anyhow::bail!(
                        "optimize.rolling_shutter_default parameters must be within +/-{max} rad"
                    );
                }
            }
        }
        Ok(())
    }

    pub fn normalize_for_save(&mut self) {
        self.images.sort_by_key(|i| i.id);
        self.lens_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        self.response_curves.sort_by(|a, b| a.id.cmp(&b.id));
        if self.photometric.blend == "linear" {
            self.photometric.blend = "feather".to_string();
        }
        if let Some(cp) = &mut self.control_points {
            // Canonicalize JSON output by re-serializing (stable struct field order).
            if let Ok(bytes) = serde_json::to_vec(cp) {
                if let Ok(v) =
                    serde_json::from_slice::<aurastitch_core::control_points::ControlPoints>(&bytes)
                {
                    *cp = v;
                }
            }
        }
    }

    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
            .with_context(|| format!("read project {}", path.display()))?;
        Self::parse_bytes(&bytes).map_err(|e| {
            // Restore the file-specific recovery hint on top of the shared
            // parse error (the path-independent parse_bytes cannot know it).
            let hint = crate::project_fs::recovery_suggestion_message(path);
            if hint.is_empty() {
                anyhow::anyhow!("{}: {e:#}", path.display())
            } else {
                anyhow::anyhow!("{}: {e:#}\n{hint}", path.display())
            }
        })
    }

    /// Parse + normalize project bytes WITHOUT a file path: the shared entry
    /// point for every consumer (CLI load_json, engine, daemon, batch), so
    /// the exif/source_metadata mirroring, metadata-placement refresh,
    /// validate_basic, and lens-binding sync applied by `load_json` are NOT
    /// skippable by a side door. The engine/daemon keep hashing the raw
    /// bytes themselves; this only replaces their bare `serde_json::
    /// from_slice` (which accepted version != 1, skipped lens re-sync and
    /// legacy migration — the same project could render differently between
    /// CLI/desktop and batch/engine).
    pub fn parse_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        // Try current v1 schema first. Keep the v1 parse error: if the file
        // later also fails the legacy fallback, reporting the v1 error is far
        // more actionable than a generic "file may be corrupt" legacy message.
        let v1_err = match serde_json::from_slice::<AuraProjectV1>(bytes) {
            Ok(mut p) => {
                for image in &mut p.images {
                    if image.source_metadata.is_none() {
                        image.source_metadata = image.exif.clone();
                    }
                    if image.exif.is_none() {
                        image.exif = image.source_metadata.clone();
                    }
                }
                crate::metadata_placement::refresh_project_metadata_placement(&mut p, None, false);
                p.validate_basic()?;
                // Best-effort sync of unlocked lens group bindings. This is deterministic because
                // the profile payloads are embedded in the project JSON.
                p.sync_lens_profile_bindings();
                // Update only a solution that was fresh under an old hash.
                // Stale solutions must still be recomputed after loading.
                if p.camera_solution.as_ref().is_some_and(|solution| {
                    solution.version == 2
                        && [
                            InputsHashRevision::WholeOptimize,
                            InputsHashRevision::NoLensMetadata,
                        ]
                        .iter()
                        .any(|&old| {
                            solution.inputs_hash == camera_solution_inputs_hash_impl(&p, old)
                        })
                }) {
                    let inputs_hash = camera_solution_inputs_hash(&p);
                    if let Some(solution) = &mut p.camera_solution {
                        solution.inputs_hash = inputs_hash;
                    }
                }
                return Ok(p);
            }
            Err(e) => e,
        };

        // Fall back to the legacy `aurastitch-core::project::ProjectV1` schema and migrate.
        // Historical note: this legacy schema originated during Phase C.
        match serde_json::from_slice::<aurastitch_core::project::ProjectV1>(bytes) {
            Ok(legacy) => {
                let p = AuraProjectV1::from_legacy_project_v1(&legacy);
                p.validate_basic()?;
                Ok(p)
            }
            Err(_) => {
                let base = format!(
                    "parse project (file may be corrupt or incomplete)\n\
                     v1 schema error: {v1_err}\nlegacy schema error: file is not a legacy project either"
                );
                Err(anyhow::anyhow!(base))
            }
        }
    }

    /// Project -> template-settings conversion ("Save as Template"):
    /// everything carryable except the images themselves. Mirrors the CLI's
    /// `template new --from-project` (the desktop Save-as-Template shares
    /// this single implementation now).
    pub fn to_template_settings(&self) -> TemplateSettingsV1 {
        TemplateSettingsV1 {
            stitch_mode: self.stitch_mode,
            planar: self.planar.clone(),
            photometric: self.photometric.clone(),
            output: self.output.clone(),
            color_management: self.color_management.clone(),
            editor: self.editor.clone(),
            optimize: self.optimize.clone(),
            control_point_assistant: self.control_point_assistant.clone(),
            lens_groups: self.lens_groups.clone(),
            response_curves: self.response_curves.clone(),
            lens_group_response_curves: self.lens_group_response_curves.clone(),
            image_response_curves: self.image_response_curves.clone(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: self
                .images
                .iter()
                .filter_map(|image| {
                    image
                        .camera_metadata_override
                        .clone()
                        .map(|value| (image.id, value))
                })
                .collect(),
            lens_group_camera_overrides: self.lens_group_camera_overrides.clone(),
            rig: self.rig.as_ref().map(|r| RigTemplateV1 {
                version: 1,
                name: r.name.clone(),
                slots: r
                    .slots
                    .iter()
                    .map(|s| RigTemplateSlotV1 {
                        id: s.id.clone(),
                        label: s.label.clone(),
                        rotation_rig_from_cam: s.rotation_rig_from_cam,
                        translation_rig: s.translation_rig,
                        match_glob: None,
                    })
                    .collect(),
                manifest_filename: "rig_manifest.json".to_string(),
                allow_partial: false,
            }),
            stereo: self.stereo.clone(),
            sequence: self.sequence.clone(),
        }
    }

    /// Serialize the project as a template document (images excluded).
    pub fn to_template_json(
        &self,
        name: &str,
        description: Option<String>,
    ) -> anyhow::Result<Vec<u8>> {
        let template = TemplateV1 {
            version: 1,
            app_version_min: String::new(),
            name: name.to_string(),
            description,
            created_at: aurastitch_metrics::now_rfc3339_utc().unwrap_or_default(),
            settings: self.to_template_settings(),
        };
        Ok(serde_json::to_vec_pretty(&template)?)
    }

    /// Clear the solved alignment ("Reset alignment"): the stored
    /// camera solution is dropped (the project returns to its pre-align
    /// placement); control points are kept. Undo participates via the
    /// caller's edit-response flow.
    pub fn reset_alignment(&mut self) {
        self.camera_solution = None;
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        self.save_json_with_options(path, &project_fs::ProjectSaveOptions::default())
    }

    pub fn save_json_with_options(
        &self,
        path: &Path,
        opts: &project_fs::ProjectSaveOptions,
    ) -> anyhow::Result<()> {
        self.validate_basic()?;
        let mut cloned = self.clone();
        cloned.normalize_for_save();
        let bytes = serde_json::to_vec_pretty(&cloned)
            .with_context(|| format!("serialize project {}", path.display()))?;
        project_fs::save_project_bytes(path, &bytes, opts)
    }

    pub fn from_legacy_project_v1(legacy: &aurastitch_core::project::ProjectV1) -> Self {
        // Carry legacy HDR bracket structure onto the per-image fields instead
        // of dropping it silently: each bracket becomes a bracket_id group with
        // per-image exposure values, so HDR workflows survive the migration.
        let mut bracket_by_path: std::collections::BTreeMap<&std::path::Path, (String, f32)> =
            std::collections::BTreeMap::new();
        if let Some(brackets) = legacy.hdr_brackets.as_ref() {
            for (bi, bracket) in brackets.iter().enumerate() {
                let bracket_id = format!("bracket-{bi}");
                for (ii, img) in bracket.images.iter().enumerate() {
                    let ev = bracket.exposure_values.get(ii).copied().unwrap_or(1.0);
                    bracket_by_path.insert(img.as_path(), (bracket_id.clone(), ev));
                }
            }
        }
        let images = legacy
            .inputs
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (bracket_id, exposure_value) = bracket_by_path
                    .get(p.as_path())
                    .map(|(id, ev)| (Some(id.clone()), Some(*ev)))
                    .unwrap_or((None, None));
                let legacy_exposure_group = legacy
                    .stitch_params
                    .exposure_group_ids
                    .get(&(i as u32))
                    .cloned();
                let legacy_wb = legacy
                    .stitch_params
                    .per_image_white_balance
                    .get(&(i as u32));
                ProjectImageV1 {
                    id: i as u32,
                    image: ImageRef {
                        path: p.clone(),
                        content_hash: None,
                        hash_algorithm: default_hash_algorithm(),
                        hash_mtime: None,
                        hash_size: None,
                    },
                    exif: None,
                    source_metadata: None,
                    camera_metadata_override: None,
                    lens_group_id: None,
                    wb_group_id: None,
                    wb_kelvin_offset: legacy_wb.map(|w| w.kelvin_offset).unwrap_or(0),
                    wb_tint_offset: legacy_wb.map(|w| w.tint_offset).unwrap_or(0.0),
                    enabled: true,
                    viewpoint_correction: false,
                    priority: 0,
                    blend_priority: 100,
                    exposure_gain_rgb: None,
                    exposure_group_id: legacy_exposure_group,
                    bracket_id,
                    exposure_value,
                    embedded_lens_profile: None,
                }
            })
            .collect();

        AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images,
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: legacy.stitch_params.control_points.clone(),
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: photometric_from_legacy_stitch_params(&legacy.stitch_params),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                projection: legacy.stitch_params.projection,
                ..aurastitch_core::panorama::EditorState::default()
            },
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            stitch_params: Some(legacy.stitch_params.clone()),
            camera_solution: None,
            seam_constraints: None,
            straighten_constraints: None,
        }
    }

    /// Re-apply any *unlocked* lens profile bindings.
    ///
    /// This is intentionally best-effort: missing lens groups or missing profiles are left as-is.
    pub fn sync_lens_profile_bindings(&mut self) {
        let by_id = crate::lens_profiles::index_profiles_by_id(&self.lens_profiles);
        for (gid, binding) in self.lens_profile_bindings.clone() {
            if binding.locked {
                continue;
            }
            let Some(profile) = by_id.get(binding.profile_id.as_str()).copied() else {
                continue;
            };
            let Ok(h) = profile.payload_hash() else {
                continue;
            };
            if binding.applied_payload_hash.as_deref() == Some(h.as_str()) {
                continue;
            }
            let Some(g) = self.lens_groups.iter_mut().find(|g| g.id == gid) else {
                continue;
            };
            crate::lens_profiles::apply_profile_to_lens_group(
                g,
                profile,
                crate::lens_profiles::ApplyLensProfileOptions::default(),
            );
            if let Some(b) = self.lens_profile_bindings.get_mut(&gid) {
                b.applied_payload_hash = Some(h);
            }
        }
    }

    pub fn lens_profile_by_id(&self, id: &str) -> Option<&crate::lens_profiles::LensProfileV1> {
        self.lens_profiles.iter().find(|p| p.id == id)
    }

    pub fn add_lens_profile(
        &mut self,
        profile: crate::lens_profiles::LensProfileV1,
    ) -> anyhow::Result<()> {
        profile.validate_basic()?;
        if self.lens_profiles.iter().any(|p| p.id == profile.id) {
            anyhow::bail!("lens profile already exists: {}", profile.id);
        }
        self.lens_profiles.push(profile);
        self.normalize_for_save();
        Ok(())
    }

    pub fn update_lens_profile(
        &mut self,
        profile: crate::lens_profiles::LensProfileV1,
    ) -> anyhow::Result<()> {
        profile.validate_basic()?;
        let Some(slot) = self.lens_profiles.iter_mut().find(|p| p.id == profile.id) else {
            anyhow::bail!("lens profile not found: {}", profile.id);
        };
        *slot = profile;
        // Keep unlocked groups in sync.
        self.sync_lens_profile_bindings();
        self.normalize_for_save();
        Ok(())
    }

    pub fn remove_lens_profile(&mut self, profile_id: &str) -> bool {
        let before = self.lens_profiles.len();
        self.lens_profiles.retain(|p| p.id != profile_id);
        before != self.lens_profiles.len()
    }

    pub fn apply_lens_profile_to_group(
        &mut self,
        lens_group_id: &str,
        profile_id: &str,
        locked: bool,
        opts: crate::lens_profiles::ApplyLensProfileOptions,
    ) -> anyhow::Result<()> {
        let Some(p) = self.lens_profile_by_id(profile_id).cloned() else {
            anyhow::bail!("lens profile not found: {profile_id}");
        };
        let Some(g) = self.lens_groups.iter_mut().find(|g| g.id == lens_group_id) else {
            anyhow::bail!("lens group not found: {lens_group_id}");
        };
        crate::lens_profiles::apply_profile_to_lens_group(g, &p, opts);
        let hash = p.payload_hash()?;
        self.lens_profile_bindings.insert(
            lens_group_id.to_string(),
            crate::lens_profiles::LensGroupProfileBindingV1 {
                profile_id: profile_id.to_string(),
                locked,
                applied_payload_hash: Some(hash),
            },
        );
        Ok(())
    }

    pub fn reapply_lens_profile_bindings(
        &mut self,
        lens_group_ids: &[String],
    ) -> anyhow::Result<()> {
        for lens_group_id in lens_group_ids {
            let Some(binding) = self.lens_profile_bindings.get(lens_group_id).cloned() else {
                anyhow::bail!("lens profile binding not found: {lens_group_id}");
            };
            let Some(profile) = self.lens_profile_by_id(&binding.profile_id).cloned() else {
                anyhow::bail!("lens profile not found: {}", binding.profile_id);
            };
            let Some(group) = self
                .lens_groups
                .iter_mut()
                .find(|group| group.id == *lens_group_id)
            else {
                anyhow::bail!("lens group not found: {lens_group_id}");
            };
            crate::lens_profiles::apply_profile_to_lens_group(
                group,
                &profile,
                crate::lens_profiles::ApplyLensProfileOptions::default(),
            );
            let hash = profile.payload_hash()?;
            self.lens_profile_bindings.insert(
                lens_group_id.clone(),
                crate::lens_profiles::LensGroupProfileBindingV1 {
                    profile_id: binding.profile_id,
                    locked: binding.locked,
                    applied_payload_hash: Some(hash),
                },
            );
        }
        Ok(())
    }

    pub fn lens_db_query_for_group(
        &self,
        lens_group_id: &str,
    ) -> anyhow::Result<Option<crate::lens_db::LensDbMatchQueryV1>> {
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        Ok(queries.into_iter().next())
    }

    pub fn lens_db_queries_for_group(
        &self,
        lens_group_id: &str,
    ) -> anyhow::Result<Vec<crate::lens_db::LensDbMatchQueryV1>> {
        if !self
            .lens_groups
            .iter()
            .any(|group| group.id == lens_group_id)
        {
            anyhow::bail!("lens group not found: {lens_group_id}");
        }
        let mut query_entries = self
            .images
            .iter()
            .filter(|image| image.lens_group_id.as_deref() == Some(lens_group_id))
            .filter_map(|image| {
                image
                    .exif
                    .as_ref()
                    .or(image.source_metadata.as_ref())
                    .map(crate::lens_db::LensDbMatchQueryV1::from_exif)
            })
            .collect::<Vec<_>>();
        query_entries.sort_by(|a, b| {
            lens_db_query_specificity(a)
                .cmp(&lens_db_query_specificity(b))
                .reverse()
                .then_with(|| {
                    serde_json::to_string(a)
                        .unwrap_or_default()
                        .cmp(&serde_json::to_string(b).unwrap_or_default())
                })
        });
        query_entries.dedup();
        Ok(query_entries)
    }

    pub fn lens_db_group_has_mixed_queries(&self, lens_group_id: &str) -> anyhow::Result<bool> {
        Ok(self.lens_db_queries_for_group(lens_group_id)?.len() > 1)
    }

    pub fn lens_db_query_count_for_group(&self, lens_group_id: &str) -> anyhow::Result<usize> {
        Ok(self.lens_db_queries_for_group(lens_group_id)?.len())
    }

    pub fn auto_match_lens_group_from_db(
        &self,
        lens_group_id: &str,
        db: &crate::lens_db::LensDatabaseV1,
    ) -> anyhow::Result<crate::lens_db::LensDbAutoMatchOutcomeV1> {
        // Consult the merged user+factory view (see
        // [`crate::factory_db`]): bundled factory lens profiles fill the
        // gaps, while user entries override factory entries on identity-key
        // conflict so lookups for user DBs behave exactly as before. The
        // match candidates carry payload hashes of this merged view, and
        // [`Self::apply_lens_db_match_to_group`] re-validates against the
        // same view, so matches and applies stay consistent.
        let db = &crate::factory_db::merged_lens_db(db);
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        if queries.is_empty() {
            return db.auto_match(&crate::lens_db::LensDbMatchQueryV1::default());
        }

        #[derive(Clone)]
        struct AggregateCandidate {
            candidate: crate::lens_db::LensDbMatchCandidateV1,
            aggregate_score: i32,
            compatible_queries: usize,
        }

        let mut aggregate = BTreeMap::<(String, String), AggregateCandidate>::new();
        for query in &queries {
            for entry in &db.entries {
                for variant in &entry.variants {
                    let Some(candidate) = db.match_candidate_for_query(
                        entry.stable_id.as_str(),
                        variant.stable_id.as_str(),
                        query,
                    )?
                    else {
                        continue;
                    };
                    let key = (
                        candidate.entry_stable_id.clone(),
                        candidate.variant_stable_id.clone(),
                    );
                    aggregate
                        .entry(key)
                        .and_modify(|value| {
                            value.aggregate_score += candidate.score.total_score;
                            value.compatible_queries += 1;
                            if candidate.score.total_score > value.candidate.score.total_score {
                                value.candidate = candidate.clone();
                            }
                        })
                        .or_insert(AggregateCandidate {
                            aggregate_score: candidate.score.total_score,
                            candidate,
                            compatible_queries: 1,
                        });
                }
            }
        }

        let mut compatible = aggregate
            .into_values()
            .filter(|value| value.compatible_queries == queries.len())
            .collect::<Vec<_>>();
        compatible.sort_by(|a, b| {
            b.aggregate_score
                .cmp(&a.aggregate_score)
                .then_with(|| {
                    a.candidate
                        .entry_stable_id
                        .cmp(&b.candidate.entry_stable_id)
                })
                .then_with(|| {
                    a.candidate
                        .variant_stable_id
                        .cmp(&b.candidate.variant_stable_id)
                })
        });

        if compatible.is_empty() {
            if queries.len() == 1 {
                return db.auto_match(&queries[0]);
            }
            return Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(
                crate::lens_db::LensDbNoMatchV1 {
                    query: queries[0].clone(),
                    reason: crate::lens_db::LensDbNoMatchReasonV1::NoCompatibleEntries,
                    guidance: vec![
                        format!(
                            "Lens group '{lens_group_id}' contains mixed focal/orientation metadata across {} images.",
                            queries.len()
                        ),
                        "Split the lens group or choose a lens DB variant manually; AuraStitch will not auto-apply an incompatible shared profile.".to_string(),
                    ],
                },
            ));
        }

        if compatible.len() > 1 && compatible[0].aggregate_score == compatible[1].aggregate_score {
            return Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(
                crate::lens_db::LensDbAmbiguousMatchV1 {
                    query: queries[0].clone(),
                    candidates: compatible.into_iter().map(|value| value.candidate).collect(),
                    guidance: vec![
                        "Multiple lens DB variants matched the full lens-group metadata equally well.".to_string(),
                        "Choose one explicitly to keep the applied group profile deterministic.".to_string(),
                    ],
                },
            ));
        }

        let best = compatible.remove(0);
        Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(
            crate::lens_db::LensDbResolvedMatchV1 {
                candidate: best.candidate,
                alternatives: compatible
                    .into_iter()
                    .map(|value| value.candidate)
                    .collect(),
            },
        ))
    }

    pub fn lens_db_compatibility_corpus(
        &self,
        project_id: &str,
    ) -> Vec<crate::lens_db::LensDbCorpusItemV1> {
        let mut items = Vec::new();
        for image in &self.images {
            let Some(lens_group_id) = image.lens_group_id.as_ref() else {
                continue;
            };
            let Some(exif) = image.exif.as_ref().or(image.source_metadata.as_ref()) else {
                continue;
            };
            items.push(crate::lens_db::LensDbCorpusItemV1 {
                project_id: project_id.to_string(),
                lens_group_id: lens_group_id.clone(),
                image_ids: vec![image.id],
                query: crate::lens_db::LensDbMatchQueryV1::from_exif(exif),
            });
        }
        items
    }

    pub fn apply_lens_db_match_to_group(
        &mut self,
        lens_group_id: &str,
        db: &crate::lens_db::LensDatabaseV1,
        resolved: &crate::lens_db::LensDbResolvedMatchV1,
        target_image_size: Option<(u32, u32)>,
    ) -> anyhow::Result<()> {
        // Same merged view as `auto_match_lens_group_from_db` (see
        // [`crate::factory_db`]): factory matches resolve and re-validate
        // against the merged DB, user entries still override factory entries.
        let db = &crate::factory_db::merged_lens_db(db);
        // Check the resolved match against EVERY image in the group: for a
        // mixed-EXIF group the first query alone can be stale-compatible while
        // other group members match a different lens.
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        let matches_resolved = |outcome: &crate::lens_db::LensDbAutoMatchOutcomeV1| match outcome {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(o) => {
                o.candidate.entry_stable_id == resolved.candidate.entry_stable_id
                    && o.candidate.variant_stable_id == resolved.candidate.variant_stable_id
                    || o.alternatives.iter().any(|candidate| {
                        candidate.entry_stable_id == resolved.candidate.entry_stable_id
                            && candidate.variant_stable_id == resolved.candidate.variant_stable_id
                    })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(o) => {
                o.candidates.iter().any(|candidate| {
                    candidate.entry_stable_id == resolved.candidate.entry_stable_id
                        && candidate.variant_stable_id == resolved.candidate.variant_stable_id
                })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(_) => false,
        };
        // No EXIF at all (empty query list) leaves the payload-hash checks
        // below as the only staleness guard.
        for query in &queries {
            if !matches_resolved(&db.auto_match(query)?) {
                anyhow::bail!(
                    "lens DB match is no longer compatible with the current project metadata; rebuild the match preview before applying"
                );
            }
        }

        let (entry, variant) = db
            .find_variant(
                resolved.candidate.entry_stable_id.as_str(),
                resolved.candidate.variant_stable_id.as_str(),
            )
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "lens DB variant not found: {}/{}",
                    resolved.candidate.entry_stable_id,
                    resolved.candidate.variant_stable_id
                )
            })?;
        if entry.payload_hash()? != resolved.candidate.entry_payload_hash {
            anyhow::bail!(
                "lens DB entry payload changed; rebuild the match preview before applying"
            );
        }
        if variant.payload_hash()? != resolved.candidate.variant_payload_hash {
            anyhow::bail!(
                "lens DB variant payload changed; rebuild the match preview before applying"
            );
        }

        let Some(group) = self
            .lens_groups
            .iter_mut()
            .find(|group| group.id == lens_group_id)
        else {
            anyhow::bail!("lens group not found: {lens_group_id}");
        };
        crate::lens_db::apply_variant_to_lens_group(group, variant, target_image_size);
        self.lens_db_decisions.insert(
            lens_group_id.to_string(),
            crate::lens_db::LensDbProjectDecisionV1::Matched(resolved.clone()),
        );
        Ok(())
    }

    pub fn record_lens_db_no_match_for_group(
        &mut self,
        lens_group_id: &str,
        outcome: &crate::lens_db::LensDbAutoMatchOutcomeV1,
    ) -> anyhow::Result<()> {
        if !self
            .lens_groups
            .iter()
            .any(|group| group.id == lens_group_id)
        {
            anyhow::bail!("lens group not found: {lens_group_id}");
        }
        let decision = match outcome {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(_) => {
                anyhow::bail!(
                    "use apply_lens_db_match_to_group() to persist an accepted lens DB match"
                )
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(ambiguous) => {
                crate::lens_db::LensDbProjectDecisionV1::NoMatch(crate::lens_db::LensDbNoMatchV1 {
                    query: ambiguous.query.clone(),
                    reason: crate::lens_db::LensDbNoMatchReasonV1::Ambiguous,
                    guidance: ambiguous.guidance.clone(),
                })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(no_match) => {
                crate::lens_db::LensDbProjectDecisionV1::NoMatch(no_match.clone())
            }
        };
        self.lens_db_decisions
            .insert(lens_group_id.to_string(), decision);
        Ok(())
    }

    pub fn clear_lens_db_decision(&mut self, lens_group_id: &str) -> bool {
        self.lens_db_decisions.remove(lens_group_id).is_some()
    }
}

fn lens_db_query_specificity(query: &crate::lens_db::LensDbMatchQueryV1) -> (u8, u8, u8, u8, u8) {
    (
        query.lens_model.is_some() as u8,
        query.camera_model.is_some() as u8,
        query.camera_make.is_some() as u8,
        query.focal_length_mm.is_some() as u8,
        query.orientation.is_some() as u8,
    )
}

/// Hash algorithm id recorded on [`ImageRef::hash_algorithm`] for the LEGACY
/// identity digest: SHA-256 over the first 1 MiB prefix only. This is NOT
/// full-content identity — an edit below the first MiB keeps the same digest.
/// It remains the serde default for projects written before the
/// v2 policy existed, and the pipeline's hash refresh migrates v1 images to
/// [`HASH_ALGORITHM_FULL_V2`] on load.
pub const HASH_ALGORITHM_PREFIX_1MB_V1: &str = "sha256-first-1mb";

/// Hash algorithm id recorded on [`ImageRef::hash_algorithm`] for the
/// full-content identity digest produced by [`compute_image_hash_v2`]:
/// streaming SHA-256 over the complete file with the hashed byte count mixed
/// in. Truncation, extension, and edits anywhere in the file all
/// change the digest.
pub const HASH_ALGORITHM_FULL_V2: &str = "sha256-full-v2";

/// LEGACY v1 identity digest: SHA-256 over the first 1 MiB of
/// `path`. Kept so the legacy writer call sites (and the
/// `first_1mb_hash_bounds_and_prefix_match` pin) stay byte-identical, but it
/// must NOT be treated as full-content identity anymore: the hash refresh
/// migrates images carrying this algorithm to [`compute_image_hash_v2`] on
/// the next load. New code should record hashes through
/// [`compute_image_hash_v2`] + [`record_image_hash_v2`].
pub fn compute_image_hash_first_1mb(path: &Path) -> anyhow::Result<String> {
    let mut f = open_regular_file(path).with_context(|| format!("open {}", path.display()))?;
    use std::io::Read as _;
    let mut buf = vec![0u8; 1024 * 1024];
    // A single `read()` may return short (e.g. on pipes/slow fds), which would
    // silently hash a truncated prefix and cause spurious cache invalidation.
    // Loop until the 1 MiB prefix is filled or EOF is reached.
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = f
            .read(&mut buf[filled..])
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);

    let mut hasher = sha2::Sha256::new();
    hasher.update(&buf);
    Ok(hex::encode(hasher.finalize()))
}

/// v2 full-content identity digest: streaming SHA-256 over the
/// complete file, then the number of hashed bytes mixed into the same hasher
/// as a little-endian u64 before finalization. The length term makes
/// truncation and extension distinguishable even when the byte streams would
/// otherwise be ambiguous, and streaming keeps memory flat for multi-gigabyte
/// RAW/DNG inputs. Identity is content-only: paths, mtimes, and metadata are
/// never mixed in (path-provenance and deletion policy are orthogonal —
/// `aurastitch-paths` semantics are untouched).
pub fn compute_image_hash_v2(path: &Path) -> anyhow::Result<String> {
    let mut f = open_regular_file(path).with_context(|| format!("open {}", path.display()))?;
    use std::io::Read as _;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut hashed_len: u64 = 0;
    loop {
        let n = f
            .read(&mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        hashed_len += n as u64;
    }
    // Mix the ACTUAL hashed byte count (not the metadata size) so a file
    // changing between the metadata read and the hash cannot produce a
    // digest that disagrees with the bytes that were hashed.
    hasher.update(hashed_len.to_le_bytes());
    Ok(hex::encode(hasher.finalize()))
}

/// Record a v2 full-content identity digest on an [`ImageRef`], keeping the
/// digest, the [`ImageRef::hash_algorithm`] discriminator, and the freshness
/// metadata ([`ImageRef::hash_mtime`] + [`ImageRef::hash_size`]) consistent.
/// Call sites materializing hashes before a fingerprint (the CLI/align and
/// pipeline refresh ordering invariant) must go through this so a freshly
/// recorded hash is never mislabeled with the legacy v1 algorithm. `size`
/// should be the file length observed at hashing time (a stat is enough);
/// passing `None` marks the record as not size-verified, which makes the
/// refresh re-verify the bytes once before it can take the fast path.
pub fn record_image_hash_v2(
    img: &mut ImageRef,
    digest: String,
    hash_mtime: Option<u64>,
    hash_size: Option<u64>,
) {
    img.content_hash = Some(digest);
    img.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
    img.hash_mtime = hash_mtime;
    img.hash_size = hash_size;
}

/// Compact freshness key for a file mtime: nanoseconds since the Unix epoch
/// (whole-second mtimes collide when a source image is re-saved within the
/// same second as its last hash, so the nanoseconds must be mixed in for the
/// refresh fast path to only match truly untouched files).
pub fn image_mtime_key(d: &std::time::Duration) -> u64 {
    d.as_secs()
        .wrapping_mul(1_000_000_000)
        .wrapping_add(d.subsec_nanos() as u64)
}

/// Summary of one [`refresh_image_hash_identities`] pass, for caller logging
/// and tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImageHashRefreshSummaryV1 {
    /// Images whose recorded identity matched the file's current metadata
    /// (v2 algorithm + mtime + size) and skipped re-hashing — the warm
    /// metadata-hint path.
    pub verified_hint: usize,
    /// Images fully re-hashed whose digest CHANGED (or migrated v1 -> v2):
    /// the identity (and therefore cache keys and the camera-solution
    /// inputs fingerprint) changes exactly once per such event.
    pub rehashed_changed: usize,
    /// Images fully re-hashed whose digest came back identical
    /// (content-identical touch): no invalidation, caches stay warm.
    pub rehashed_same_digest: usize,
    /// Images whose identity could NOT be verified (file missing, stat
    /// failed, or re-hash read failed). The recorded digest is DROPPED so no
    /// consumer can silently reuse it as if it were current; downstream
    /// signatures fall back to decoded-pixel identity and a stored camera
    /// solution is invalidated (fresh re-solve) or the load errors out.
    pub invalidated: usize,
    /// Paths of the invalidated images, for caller diagnostics.
    pub invalidated_paths: Vec<std::path::PathBuf>,
}

/// Source-identity verification policy. Verifies every recorded image identity
/// against the file on disk and re-hashes or invalidates in place:
///
/// - Filesystem metadata (mtime + size) is a PERFORMANCE HINT, never proof of
///   content. The recorded digest is reused without reading bytes only when
///   ALL of the following match the file's current stat: the recorded
///   algorithm is [`HASH_ALGORITHM_FULL_V2`], the recorded mtime, and the
///   recorded size. A v2 digest recorded without size metadata (pre-P1
///   policy) can never take the hint — it is re-verified once and upgraded.
/// - Any mismatch (mtime OR size), any non-v2 file-content algorithm (the
///   legacy `sha256-first-1mb` prefix digest), or a read/stat failure
///   triggers a FULL re-hash of the fresh bytes. Re-hashing is at most once
///   per image per call (refresh-once): after a successful v2 + size record,
///   unchanged files take the hint on subsequent operations.
/// - A failed verification (missing file, unreadable, transient read error)
///   is a SAFE failure: the recorded digest is dropped
///   (`content_hash = None`), never silently kept as if current. Consumers
///   then either fail on decode (missing/unreadable file) or key caches on
///   decoded-pixel identity; a stored camera solution invalidates and the
///   workflow re-solves.
/// - Images without a recorded content hash, and images whose algorithm is
///   not a known file-content algorithm (e.g. the synthetic bracket-merge
///   digests), are left untouched — derived digests must never be re-hashed
///   from disk, and hashless images already carry no identity to defend.
///
/// The pipeline's `refresh_stale_image_hashes` is a thin wrapper around this;
/// the desktop save path calls it directly so a workflow that saves the
/// project persists refreshed identities (see the AGENTS.md image-identity
/// note for the full persistence semantics).
pub fn refresh_image_hash_identities(
    project_dir: &Path,
    project: &mut AuraProjectV1,
) -> ImageHashRefreshSummaryV1 {
    let mut summary = ImageHashRefreshSummaryV1::default();
    for info in &mut project.images {
        if info.image.content_hash.is_none() {
            // No recorded identity: nothing to defend; decoded-pixel
            // signatures cover these downstream.
            continue;
        }
        // Only file-content algorithms are refreshable; derived/synthetic
        // digests (bracket merges) would be corrupted by a re-hash.
        if !is_known_image_hash_algorithm(&info.image.hash_algorithm) {
            continue;
        }
        let abs = project_dir.join(&info.image.path);
        let stat = std::fs::metadata(&abs);
        let stat = match stat {
            Ok(m) => m,
            Err(_) => {
                // Source missing/unreadable: drop the recorded identity so
                // nothing downstream can treat the stale digest as current.
                summary.invalidated += 1;
                summary.invalidated_paths.push(abs.clone());
                info.image.content_hash = None;
                info.image.hash_mtime = None;
                info.image.hash_size = None;
                continue;
            }
        };
        let mtime = stat
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| image_mtime_key(&d));
        let Some(mtime) = mtime else {
            summary.invalidated += 1;
            summary.invalidated_paths.push(abs.clone());
            info.image.content_hash = None;
            info.image.hash_mtime = None;
            info.image.hash_size = None;
            continue;
        };
        let size = stat.len();
        // Policy-version gate: a v2 digest recorded by the CURRENT policy
        // carries both mtime and size; anything else (legacy v1 prefix
        // digest, pre-P1 v2 without size) must be re-verified from bytes.
        let policy_hint_hit = info.image.hash_algorithm == HASH_ALGORITHM_FULL_V2
            && info.image.hash_mtime == Some(mtime)
            && info.image.hash_size == Some(size);
        if policy_hint_hit {
            summary.verified_hint += 1;
            continue;
        }
        match compute_image_hash_v2(&abs) {
            Ok(h) => {
                let changed = info.image.content_hash.as_deref() != Some(h.as_str());
                if changed {
                    summary.rehashed_changed += 1;
                } else {
                    summary.rehashed_same_digest += 1;
                }
                record_image_hash_v2(&mut info.image, h, Some(mtime), Some(size));
            }
            Err(_) => {
                // Could not verify the current bytes (e.g. permissions,
                // EISDIR, transient I/O): safe failure — drop the digest
                // instead of silently reusing it as if current.
                summary.invalidated += 1;
                summary.invalidated_paths.push(abs.clone());
                info.image.content_hash = None;
                info.image.hash_mtime = None;
                info.image.hash_size = None;
            }
        }
    }
    summary
}

/// True when [`ImageRef`]'s recorded identity was produced by a hash
/// algorithm the pipeline's refresh knows how to re-verify (v1 legacy prefix
/// or v2 full content). Unknown algorithms (e.g. the synthetic bracket-merge
/// digests) carry derived, not file, identity and must never be re-hashed
/// from disk.
pub fn is_known_image_hash_algorithm(algorithm: &str) -> bool {
    algorithm == HASH_ALGORITHM_PREFIX_1MB_V1 || algorithm == HASH_ALGORITHM_FULL_V2
}

pub fn compute_image_hash_full(path: &Path) -> anyhow::Result<String> {
    let bytes = read_regular_file(path).with_context(|| format!("read {}", path.display()))?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

pub fn compute_mask_hash(mask: &aurastitch_core::render::MaskImage) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(mask.width.to_le_bytes());
    hasher.update(mask.height.to_le_bytes());
    hasher.update(&mask.values);
    hex::encode(hasher.finalize())
}

pub fn write_mask_asset_png(
    project_dir: &Path,
    image_id: u32,
    image_content_hash: &str,
    mask: &aurastitch_core::render::MaskImage,
) -> anyhow::Result<MaskRefV1> {
    let assets = project_dir.join("assets");
    std::fs::create_dir_all(&assets).with_context(|| format!("create {}", assets.display()))?;

    let mask_hash = compute_mask_hash(mask);
    let filename = format!("mask_{image_id}_{image_content_hash}_{mask_hash}.png");
    let rel = PathBuf::from("assets").join(filename);
    let abs = project_dir.join(&rel);

    let mut img = image::RgbImage::new(mask.width, mask.height);
    for y in 0..mask.height {
        for x in 0..mask.width {
            let i = ((y as usize) * (mask.width as usize) + (x as usize)) * 3;
            img.put_pixel(
                x,
                y,
                image::Rgb([mask.values[i], mask.values[i + 1], mask.values[i + 2]]),
            );
        }
    }
    img.save(&abs)
        .with_context(|| format!("write {}", abs.display()))?;

    Ok(MaskRefV1 {
        path: rel,
        content_hash: Some(mask_hash),
        width: Some(mask.width),
        height: Some(mask.height),
    })
}

// ---
// Seam constraints (ADR-0032)

/// In-memory authored seam-constraint raster (canvas space).
///
/// Row-major over `canvas_width x canvas_height`. Values are pin codes, not
/// labels: `0` = unconstrained, `v >= 1` pins the canvas pixel to image index
/// `v - 1` (the `+1` offset keeps image 0 from colliding with "free").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamConstraintRasterV1 {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub pins: Vec<u16>,
}

/// Sidecar asset reference for a seam-constraint raster. Same shape as
/// [`MaskRefV1`] (content-addressed PNG under `assets/`, project-relative).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeamConstraintLayerRefV1 {
    pub path: PathBuf,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

/// Paint-based hard seam constraints (ADR-0032).
///
/// Constraints are solve-affecting project state for the *seam stage only*,
/// mirroring the ADR-0006 discipline: they are never part of
/// [`camera_solution_inputs_hash`] (seam constraints never affect bundle
/// adjustment, so stored camera solutions stay valid across constraint
/// edits) and they invalidate the seam cache through the seam key's
/// constraint hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeamConstraintsV1 {
    /// Canvas the stroke raster was authored against:
    /// `EditorState::base_size()` at paint time.
    pub canvas_width: u32,
    pub canvas_height: u32,
    /// Sidecar asset under `assets/`, project-relative.
    pub layer: SeamConstraintLayerRefV1,
}

/// Canonical content hash of a seam-constraint raster (mirrors
/// [`compute_mask_hash`]): dims as LE u32 followed by the row-major pin
/// values as LE u16.
pub fn compute_seam_constraint_hash(canvas_width: u32, canvas_height: u32, pins: &[u16]) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(canvas_width.to_le_bytes());
    hasher.update(canvas_height.to_le_bytes());
    for v in pins {
        hasher.update(v.to_le_bytes());
    }
    hex::encode(hasher.finalize())
}

/// Write a seam-constraint raster as a content-addressed sidecar PNG next to
/// the mask assets (R = low byte, G = high byte of the pin value V; B
/// reserved as 0; V = 0 means unconstrained, V = label + 1 pins to image
/// index V - 1). Returns the project-facing [`SeamConstraintsV1`].
pub fn write_seam_constraint_asset_png(
    project_dir: &Path,
    raster: &SeamConstraintRasterV1,
) -> anyhow::Result<SeamConstraintsV1> {
    if raster.pins.len() != raster.canvas_width as usize * raster.canvas_height as usize {
        anyhow::bail!(
            "seam constraint raster size mismatch: {} pins for {}x{}",
            raster.pins.len(),
            raster.canvas_width,
            raster.canvas_height
        );
    }
    let assets = project_dir.join("assets");
    std::fs::create_dir_all(&assets).with_context(|| format!("create {}", assets.display()))?;

    let hash =
        compute_seam_constraint_hash(raster.canvas_width, raster.canvas_height, &raster.pins);
    let filename = format!(
        "seam_constraints_{}x{}_{}.png",
        raster.canvas_width, raster.canvas_height, hash
    );
    let rel = PathBuf::from("assets").join(filename);
    let abs = project_dir.join(&rel);

    let mut img = image::RgbImage::new(raster.canvas_width, raster.canvas_height);
    for y in 0..raster.canvas_height {
        for x in 0..raster.canvas_width {
            let i = (y as usize) * (raster.canvas_width as usize) + (x as usize);
            let v = raster.pins[i];
            img.put_pixel(x, y, image::Rgb([(v & 0xFF) as u8, (v >> 8) as u8, 0]));
        }
    }
    img.save(&abs)
        .with_context(|| format!("write {}", abs.display()))?;

    Ok(SeamConstraintsV1 {
        canvas_width: raster.canvas_width,
        canvas_height: raster.canvas_height,
        layer: SeamConstraintLayerRefV1 {
            path: rel,
            content_hash: Some(hash),
            width: Some(raster.canvas_width),
            height: Some(raster.canvas_height),
        },
    })
}

/// Decode a seam-constraint sidecar back into its authored canvas raster,
/// verifying declared dimensions and content hash. Deterministic: the decoded
/// values depend only on the file bytes and the reference metadata.
pub fn read_seam_constraint_asset_png(
    project_dir: &Path,
    constraints: &SeamConstraintsV1,
) -> anyhow::Result<SeamConstraintRasterV1> {
    let abs = {
        let rel = &constraints.layer.path;
        if rel.is_absolute() {
            rel.clone()
        } else {
            project_dir.join(rel)
        }
    };
    let img = image::open(&abs).with_context(|| format!("open {}", abs.display()))?;
    let img = img.to_rgb8();
    let (fw, fh) = (img.width(), img.height());
    if let (Some(w), Some(h)) = (constraints.layer.width, constraints.layer.height) {
        if fw != w || fh != h {
            anyhow::bail!(
                "seam constraint layer {} has wrong dimensions {fw}x{fh} expected {w}x{h}",
                constraints.layer.path.display()
            );
        }
    }
    if fw != constraints.canvas_width || fh != constraints.canvas_height {
        anyhow::bail!(
            "seam constraint layer {} has wrong dimensions {fw}x{fh} expected canvas {}x{}",
            constraints.layer.path.display(),
            constraints.canvas_width,
            constraints.canvas_height
        );
    }

    let mut pins = vec![0u16; fw as usize * fh as usize];
    for (i, p) in pins.iter_mut().enumerate() {
        let px = img.get_pixel((i as u32) % fw, (i as u32) / fw);
        *p = px[0] as u16 | ((px[1] as u16) << 8);
    }
    let hash = compute_seam_constraint_hash(fw, fh, &pins);
    // The content hash is the sidecar's identity contract (the app's writer
    // always records it); a layer without one cannot be verified, so it is
    // treated like any other corrupt sidecar — a hard error, never silently
    // loaded. Hand-edited/shared projects must re-save the layer through the
    // app to get a recorded hash.
    let Some(expected) = &constraints.layer.content_hash else {
        anyhow::bail!(
            "seam constraint layer {} has no recorded content hash; re-author or re-save the constraint layer to record one",
            constraints.layer.path.display()
        );
    };
    if &hash != expected {
        anyhow::bail!(
            "seam constraint layer {} content hash mismatch: file {hash} expected {expected}",
            constraints.layer.path.display()
        );
    }
    Ok(SeamConstraintRasterV1 {
        canvas_width: fw,
        canvas_height: fh,
        pins,
    })
}

/// Materialize a project's authored seam constraints into the solver-facing
/// full-resolution pin field ([`aurastitch_core::seam::SeamConstraintsField`]).
///
/// Mapping (all nearest-neighbor, deterministic): authored canvas raster
/// (`canvas_width x canvas_height`) is resampled onto the current base canvas
/// (`editor.base_size()`), the current crop window selects the visible base
/// region 1:1, and the result is exactly the seam solve's output resolution
/// (`out_width x out_height`, which must equal `editor.output_size()`).
///
/// Recovery semantics: a missing sidecar drops the constraints cleanly
/// (`Ok(None)`); a present but corrupt sidecar (dimension or content-hash
/// mismatch) is a hard error so silent constraint loss cannot hide.
pub fn load_seam_constraints_field(
    project_dir: &Path,
    project: &AuraProjectV1,
    out_width: u32,
    out_height: u32,
) -> anyhow::Result<Option<aurastitch_core::seam::SeamConstraintsField>> {
    use aurastitch_core::seam::SeamConstraintsField;

    let Some(sc) = project.seam_constraints.as_ref() else {
        return Ok(None);
    };
    if !project_dir.join(&sc.layer.path).exists() {
        // Clean recovery: the constraints drop, the project still renders.
        return Ok(None);
    }
    let raster = read_seam_constraint_asset_png(project_dir, sc)?;

    let (base_w, base_h) = project.editor.base_size();
    if base_w == 0 || base_h == 0 || out_width == 0 || out_height == 0 {
        return Ok(None);
    }
    let (crop_x, crop_y) = project.editor.crop_offset();

    let mut pins = vec![0u16; out_width as usize * out_height as usize];
    for y in 0..out_height {
        // The seam map is at the visible output resolution, 1:1 with base
        // canvas pixels inside the crop window. The crop offsets are project
        // state and can be absurd in hand-edited files, so the offset adds
        // run in u64 and clamp — a wrapping u32 add would silently map pins
        // to the wrong canvas region.
        let by = ((crop_y as u64 + y as u64).min((base_h - 1) as u64)) as u32;
        let ay = (((by as u64) * (raster.canvas_height as u64)) / (base_h as u64)) as u32;
        let ay = ay.min(raster.canvas_height - 1);
        for x in 0..out_width {
            let bx = ((crop_x as u64 + x as u64).min((base_w - 1) as u64)) as u32;
            let ax = (((bx as u64) * (raster.canvas_width as u64)) / (base_w as u64)) as u32;
            let ax = ax.min(raster.canvas_width - 1);
            pins[(y as usize) * (out_width as usize) + (x as usize)] =
                raster.pins[(ay as usize) * (raster.canvas_width as usize) + (ax as usize)];
        }
    }
    Ok(Some(SeamConstraintsField {
        width: out_width,
        height: out_height,
        pins,
    }))
}

/// Resample an authored constraint raster onto a new base-canvas size
/// (ADR-0032 stroke semantics: the raster is canvas-pinned, so a
/// canvas-size change rescales existing strokes proportionally instead of
/// dropping them). Deterministic nearest-neighbor with the same floor mapping
/// as [`load_seam_constraints_field`]; identity at equal dimensions.
pub fn resample_seam_constraint_raster(
    raster: &SeamConstraintRasterV1,
    new_width: u32,
    new_height: u32,
) -> SeamConstraintRasterV1 {
    let mut pins = vec![0u16; new_width as usize * new_height as usize];
    if raster.canvas_width == 0
        || raster.canvas_height == 0
        || new_width == 0
        || new_height == 0
        || raster.pins.len() != raster.canvas_width as usize * raster.canvas_height as usize
    {
        return SeamConstraintRasterV1 {
            canvas_width: new_width,
            canvas_height: new_height,
            pins,
        };
    }
    for y in 0..new_height {
        let sy = (((y as u64) * (raster.canvas_height as u64)) / (new_height as u64)) as u32;
        let sy = sy.min(raster.canvas_height - 1);
        for x in 0..new_width {
            let sx = (((x as u64) * (raster.canvas_width as u64)) / (new_width as u64)) as u32;
            let sx = sx.min(raster.canvas_width - 1);
            pins[(y as usize) * (new_width as usize) + (x as usize)] =
                raster.pins[(sy as usize) * (raster.canvas_width as usize) + (sx as usize)];
        }
    }
    SeamConstraintRasterV1 {
        canvas_width: new_width,
        canvas_height: new_height,
        pins,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateV1 {
    pub version: u32,
    pub app_version_min: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub created_at: String,
    pub settings: TemplateSettingsV1,
}

// Legacy template schema used by early batch experiments.
// Kept solely for migration testing and backwards compatibility.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateV0 {
    #[serde(default)]
    pub version: u32, // = 0 (or missing)
    pub name: String,
    pub created_at: String,
    #[serde(default)]
    pub settings: TemplateSettingsV0,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TemplateSettingsV0 {
    #[serde(default)]
    pub photometric: PhotometricSettingsV1,
    #[serde(default)]
    pub output: OutputSettingsV1,
    #[serde(default)]
    pub editor: aurastitch_core::panorama::EditorState,
}

impl TemplateV0 {
    pub fn migrate_to_v1(self) -> TemplateV1 {
        TemplateV1 {
            version: 1,
            // Old templates did not encode app compatibility; allow all.
            app_version_min: "0.0.0".to_string(),
            name: self.name,
            description: None,
            created_at: self.created_at,
            settings: TemplateSettingsV1 {
                photometric: self.settings.photometric,
                output: self.settings.output,
                color_management: Default::default(),
                editor: self.settings.editor,
                stitch_mode: Default::default(),
                planar: Default::default(),
                optimize: None,
                control_point_assistant: Default::default(),
                lens_groups: Vec::new(),
                response_curves: Vec::new(),
                lens_group_response_curves: std::collections::BTreeMap::new(),
                image_response_curves: std::collections::BTreeMap::new(),
                response_curve_behavior: Default::default(),
                image_camera_overrides: BTreeMap::new(),
                lens_group_camera_overrides: BTreeMap::new(),
                rig: None,
                stereo: None,
                sequence: None,
            },
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TemplateSettingsV1 {
    #[serde(default)]
    pub photometric: PhotometricSettingsV1,
    #[serde(default)]
    pub output: OutputSettingsV1,
    #[serde(default)]
    pub color_management: ColorManagementSettingsV1,
    #[serde(default)]
    pub editor: aurastitch_core::panorama::EditorState,

    /// Stitching geometry mode (panorama vs planar/mosaic).
    #[serde(default)]
    pub stitch_mode: aurastitch_core::types::StitchMode,

    /// Settings for planar/mosaic mode.
    #[serde(default)]
    pub planar: aurastitch_core::mosaic::PlanarMosaicSettingsV1,
    #[serde(default)]
    pub optimize: Option<ProjectOptimizeV1>,
    /// Control point assistant defaults.
    #[serde(default)]
    pub control_point_assistant: ControlPointAssistantSettingsV1,
    #[serde(default)]
    pub lens_groups: Vec<aurastitch_core::lens::LensGroup>,
    #[serde(default)]
    pub response_curves: Vec<aurastitch_core::hdr::ResponseCurveAssetV1>,
    #[serde(default)]
    pub lens_group_response_curves:
        BTreeMap<String, aurastitch_core::hdr::ResponseCurveSelectionV1>,
    #[serde(default)]
    pub image_response_curves: BTreeMap<u32, aurastitch_core::hdr::ResponseCurveSelectionV1>,
    #[serde(default)]
    pub response_curve_behavior: TemplateResponseCurveBehaviorV1,
    #[serde(default)]
    pub image_camera_overrides: BTreeMap<u32, crate::camera_db::CameraMetadataOverrideV1>,
    #[serde(default)]
    pub lens_group_camera_overrides: BTreeMap<String, crate::camera_db::CameraMetadataOverrideV1>,
    /// Optional rig template.
    #[serde(default)]
    pub rig: Option<RigTemplateV1>,

    /// Optional stereoscopic workflow settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stereo: Option<StereoSettingsV1>,

    /// Optional sequence settings for repeatable stitching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<SequenceSettingsV1>,
}

impl TemplateSettingsV1 {
    fn selection_is_available_on_project(
        selection: &aurastitch_core::hdr::ResponseCurveSelectionV1,
        project: &AuraProjectV1,
    ) -> bool {
        match selection {
            aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id } => {
                project.response_curve_by_id(asset_id).is_some()
            }
            _ => true,
        }
    }

    pub fn apply_to_project(&self, project: &mut AuraProjectV1) {
        project.stitch_mode = self.stitch_mode;
        project.planar = self.planar.clone();
        project.photometric = self.photometric.clone();
        project.output = self.output.clone();
        project.color_management = self.color_management.clone();
        project.editor = self.editor.clone();
        // Optional settings apply only when the template actually specifies
        // them: recipes like "Fast preview" leave optimize/sequence/stereo
        // unset, and applying those as `None` would silently disable enabled
        // workflows in the target project.
        if self.optimize.is_some() {
            project.optimize = self.optimize.clone();
        }
        if self.sequence.is_some() {
            project.sequence = self.sequence.clone();
        }
        project.control_point_assistant = self.control_point_assistant.clone();
        project.lens_groups = self.lens_groups.clone();

        if self.response_curve_behavior.copy_assets {
            for curve in &self.response_curves {
                if let Some(existing) = project
                    .response_curves
                    .iter_mut()
                    .find(|c| c.id == curve.id)
                {
                    *existing = curve.clone();
                } else {
                    project.response_curves.push(curve.clone());
                }
            }
        }

        if self.response_curve_behavior.apply_lens_group_assignments {
            for (lens_group_id, selection) in &self.lens_group_response_curves {
                if matches!(
                    project.lens_group_response_curves.get(lens_group_id),
                    Some(existing) if existing.is_explicit() && existing != selection
                ) {
                    continue;
                }
                if Self::selection_is_available_on_project(selection, project) {
                    project
                        .lens_group_response_curves
                        .insert(lens_group_id.clone(), selection.clone());
                }
            }
        }

        if self.response_curve_behavior.apply_image_assignments {
            for (&image_id, selection) in &self.image_response_curves {
                if matches!(
                    project.image_response_curves.get(&image_id),
                    Some(existing) if existing.is_explicit() && existing != selection
                ) {
                    continue;
                }
                if Self::selection_is_available_on_project(selection, project) {
                    project
                        .image_response_curves
                        .insert(image_id, selection.clone());
                }
            }
        }

        for (image_id, override_value) in &self.image_camera_overrides {
            if let Some(image) = project.images.get_mut(*image_id as usize) {
                image.camera_metadata_override = Some(override_value.clone());
            }
        }
        if !self.lens_group_camera_overrides.is_empty() {
            project.lens_group_camera_overrides = self.lens_group_camera_overrides.clone();
        }
        if self.stereo.is_some() {
            project.stereo = self.stereo.clone();
        }
        project.normalize_for_save();
    }
}

impl TemplateV1 {
    /// A minimal valid "new empty project" template (Batch Builder wizard
    /// "Empty template" option): project
    /// settings only — no images, no control points, no rig. Every settings
    /// field carries its schema default, so projects generated from it are
    /// default-settings projects and pass `validate_basic` (the same
    /// validation `build_project_from_template` runs on generated jobs).
    ///
    /// `created_at` is a fixed epoch constant, not the wall clock: templates
    /// are deterministic artifacts (same rule as the other template fixtures).
    pub fn empty_default() -> Self {
        Self {
            version: 1,
            app_version_min: "0.0.0".to_string(),
            name: "empty".to_string(),
            description: Some("Empty project settings (no images, no control points).".to_string()),
            created_at: "1970-01-01T00:00:00Z".to_string(),
            settings: TemplateSettingsV1::default(),
        }
    }

    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
            .with_context(|| format!("read template {}", path.display()))?;

        // Version handling: prefer the v1 parse and only fall back to the v0
        // migration when the file really is v0-shaped. Sniffing
        // `version.unwrap_or(0)` alone would silently downgrade a v1 template
        // with a missing/mistyped version key through the lossy v0 migration.
        let v: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse template {}", path.display()))?;
        let ver = v.get("version").and_then(|x| x.as_u64());
        match ver {
            Some(1) => serde_json::from_value(v)
                .with_context(|| format!("parse template v1 {}", path.display())),
            None | Some(0) => {
                // A v1-shaped file parses fine as v1 (defaults fill v1-only
                // fields); finish the implicit migration by bumping the
                // version. Otherwise it is a true v0 file: migrate lossily.
                if let Ok(mut t) = serde_json::from_value::<TemplateV1>(v.clone()) {
                    t.version = 1;
                    return Ok(t);
                }
                let t0: TemplateV0 = serde_json::from_value(v)
                    .with_context(|| format!("parse template v0 {}", path.display()))?;
                Ok(t0.migrate_to_v1())
            }
            Some(other) => anyhow::bail!("unsupported template version {other}"),
        }
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).context("serialize template")?;
        // Atomic write (temp file + rename) so a crash mid-save can never
        // leave a torn template: same durability the project save path uses.
        // Normalize a bare relative filename (empty parent) to the cwd like
        // the previous plain std::fs::write behavior.
        let path: std::borrow::Cow<'_, Path> = match path.parent() {
            Some(p) if p.as_os_str().is_empty() => {
                std::borrow::Cow::Owned(PathBuf::from(".").join(path))
            }
            _ => std::borrow::Cow::Borrowed(path),
        };
        project_fs::write_file_atomic(&path, &bytes, true)
            .with_context(|| format!("write template {}", path.display()))?;
        Ok(())
    }
}

/// Resolve `p` (absolute, or relative to the process CWD) into a path stored
/// in a project file at `project_dir`, so the pipeline's project-dir-relative
/// resolution finds the same file the caller meant (AGENTS: "align
/// relativizes image paths to the project dir"). Shared by the CLI and the
/// SDK (`create_project_from_images` previously stored CWD-relative input
/// paths verbatim, which broke whenever the CWD differed from the project
/// dir).
pub fn project_rel_path(project_dir: &std::path::Path, p: &std::path::Path) -> PathBuf {
    // Save As can target a directory that does not exist yet. Resolve its
    // existing prefix too: mixing /var and /private/var on macOS (or any
    // symlinked parent) produces a relative path with the wrong depth.
    fn canonicalize_prefix(path: PathBuf) -> PathBuf {
        for ancestor in path.ancestors() {
            if let Ok(base) = std::fs::canonicalize(ancestor) {
                if let Ok(suffix) = path.strip_prefix(ancestor) {
                    return base.join(suffix);
                }
            }
        }
        path
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let abs = canonicalize_prefix(abs);
    let project_dir_abs = if project_dir.is_absolute() {
        project_dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(project_dir))
            .unwrap_or_else(|_| project_dir.to_path_buf())
    };
    let project_dir_abs = canonicalize_prefix(project_dir_abs);
    diff_paths(&abs, &project_dir_abs).unwrap_or(abs)
}

/// Rebase every project-relative asset path from `from_dir` to `to_dir`
/// (both resolved against the CWD like `project_rel_path`). Covers masks,
/// seam-constraint sidecars, the OCIO config reference, and patch layer
/// assets. References keep pointing at the SAME files; this does not move or
/// copy assets. Missing assets retain their original target too. Used when a project is cloned to a new
/// directory (video per-frame jobs, headless runs) so sidecar assets resolve
/// against the NEW project directory instead of silently dropping.
pub fn rebase_project_asset_paths(
    project: &mut AuraProjectV1,
    from_dir: &std::path::Path,
    to_dir: &std::path::Path,
) {
    fn rebase(p: &PathBuf, from_dir: &std::path::Path, to_dir: &std::path::Path) -> PathBuf {
        if p.is_absolute() {
            return p.clone();
        }
        project_rel_path(to_dir, &from_dir.join(p))
    }

    for img in &mut project.images {
        // Image paths are content-addressed by the pipeline's refresh; they
        // are re-based too so a cloned project still finds its sources.
        img.image.path = rebase(&img.image.path, from_dir, to_dir);
    }
    for mr in project.masks.values_mut() {
        mr.path = rebase(&mr.path, from_dir, to_dir);
    }
    if let Some(sc) = project.seam_constraints.as_mut() {
        sc.layer.path = rebase(&sc.layer.path, from_dir, to_dir);
    }
    let ocio = project.color_management.ocio_config.take();
    if let Some(ocio) = ocio {
        project.color_management.ocio_config = Some(
            rebase(&PathBuf::from(&ocio), from_dir, to_dir)
                .to_string_lossy()
                .into_owned(),
        );
    }
    for patch in &mut project.patches {
        if let aurastitch_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            ..
        } = &mut patch.source
        {
            *rgb_path = rebase(rgb_path, from_dir, to_dir);
            if let Some(a) = alpha_path.as_mut() {
                *a = rebase(a, from_dir, to_dir);
            }
        }
    }
}

/// Lexical relative-path diff (the CLI's implementation, moved here so the
/// SDK shares one behavior).
fn diff_paths(path: &std::path::Path, base: &std::path::Path) -> Option<PathBuf> {
    use std::path::Component;

    if path.is_absolute() != base.is_absolute() {
        return None;
    }

    let path_c: Vec<Component<'_>> = path.components().collect();
    let base_c: Vec<Component<'_>> = base.components().collect();

    if path.is_absolute() {
        let head_a: Vec<Component<'_>> = path_c
            .iter()
            .copied()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .collect();
        let head_b: Vec<Component<'_>> = base_c
            .iter()
            .copied()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .collect();
        if head_a != head_b {
            return None;
        }
    }

    let mut common = 0usize;
    while common < path_c.len() && common < base_c.len() && path_c[common] == base_c[common] {
        common += 1;
    }

    let mut out = PathBuf::new();
    for _ in common..base_c.len() {
        out.push("..");
    }
    for c in &path_c[common..] {
        out.push(c.as_os_str());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `camera_solution.placement` is additive and omitted when absent, so
    /// solutions for metadata-free projects serialize exactly as before.
    #[test]
    fn camera_solution_placement_provenance_is_additive_and_roundtrips() {
        let project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        let cameras = vec![
            aurastitch_core::types::CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 800.0,
                lens: None,
                ca: None,
                translation: None,
            };
            2
        ];

        // No placement passed: the JSON must not carry the field at all
        // (byte-identity with pre-provenance solutions).
        let plain = build_camera_solution(&project, &cameras, "test", 1.0).unwrap();
        let plain_json = serde_json::to_string(&plain).unwrap();
        assert!(!plain_json.contains("placement"), "{plain_json}");
        assert_eq!(plain.placement, None);

        // With a placement summary the field round-trips.
        let summary = aurastitch_core::alignment::metadata_placement::MetadataPlacementSummary {
            enabled: true,
            images_with_priors: 2,
            images_used_for_initialization: 2,
            sources: [("drone".to_string(), 2u32)].into_iter().collect(),
            tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
            auto_level_applied: true,
            auto_level_mean_tilt_before_deg: 10.0,
            ..Default::default()
        };
        let provenanced =
            build_camera_solution_with_placement(&project, &cameras, "test", 1.0, Some(summary))
                .unwrap();
        assert!(provenanced.placement.is_some());
        assert!(provenanced.placement.as_ref().unwrap().auto_level_applied);
        let json = serde_json::to_string(&provenanced).unwrap();
        assert!(json.contains("auto_level_applied"), "{json}");
        let parsed: aurastitch_core::observations::schema::ProjectCameraSolutionV1 =
            serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, provenanced);

        // Old solutions without the field still parse (serde default None).
        let legacy: aurastitch_core::observations::schema::ProjectCameraSolutionV1 =
            serde_json::from_str(&plain_json).unwrap();
        assert_eq!(legacy, plain);
    }

    /// Fresh projects analyze/report up to 200 overlapping
    /// pairs lacking control points (the desktop fallback mirrors this).
    #[test]
    fn cp_assistant_missing_pairs_cap_defaults_to_200() {
        let settings = ControlPointAssistantSettingsV1::default();
        assert_eq!(settings.missing_pairs_cap, 200);
        // Deserializing a project without the field picks the same default.
        let parsed: ControlPointAssistantSettingsV1 =
            serde_json::from_str("{}").expect("assistant settings from empty object");
        assert_eq!(parsed.missing_pairs_cap, 200);
    }

    fn tiny_image(id: u32, path: &str) -> ProjectImageV1 {
        ProjectImageV1 {
            id,
            image: ImageRef {
                path: PathBuf::from(path),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: None,
            exposure_group_id: None,
            wb_group_id: None,
            wb_kelvin_offset: 0,
            wb_tint_offset: 0.0,
            enabled: true,
            viewpoint_correction: false,
            priority: 0,
            blend_priority: 100,
            exposure_gain_rgb: None,
            bracket_id: None,
            exposure_value: None,
            embedded_lens_profile: None,
        }
    }

    #[test]
    fn rebasing_project_references_preserves_original_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("original");
        let new = tmp.path().join("copies/nested");
        std::fs::create_dir_all(old.join("assets")).unwrap();
        // The new directory need not exist yet (Save As creates it later).
        std::fs::write(old.join("photo.png"), b"photo").unwrap();
        std::fs::write(old.join("assets/mask.png"), b"mask").unwrap();
        let mut project = fixture_project(vec![tiny_image(0, "photo.png")]);
        project.masks.insert(
            0,
            MaskRefV1 {
                path: "assets/mask.png".into(),
                content_hash: None,
                width: None,
                height: None,
            },
        );
        project.seam_constraints = Some(SeamConstraintsV1 {
            canvas_width: 2,
            canvas_height: 1,
            layer: SeamConstraintLayerRefV1 {
                path: "assets/offline-pins.png".into(),
                content_hash: None,
                width: None,
                height: None,
            },
        });
        project.color_management.ocio_config = Some("assets/color.ocio".into());
        project.patches.push(aurastitch_core::patch::Patch::new(
            "patch".into(),
            "patch".into(),
            aurastitch_core::panorama::CropRect {
                x: 0,
                y: 0,
                width: 2,
                height: 1,
            },
            serde_json::from_value(serde_json::json!({
                "type": "external_layer", "rgb_path": "assets/layer.png",
                "alpha_path": "assets/alpha.png"
            }))
            .unwrap(),
        ));
        rebase_project_asset_paths(&mut project, &old, &new);
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(
            std::fs::read(new.join(&project.images[0].image.path)).unwrap(),
            b"photo"
        );
        assert_eq!(
            std::fs::read(new.join(&project.masks[&0].path)).unwrap(),
            b"mask"
        );
        // Bringing offline assets back must recover the SAME references.
        std::fs::write(old.join("assets/offline-pins.png"), b"pins").unwrap();
        std::fs::write(old.join("assets/color.ocio"), b"color").unwrap();
        std::fs::write(old.join("assets/layer.png"), b"layer").unwrap();
        std::fs::write(old.join("assets/alpha.png"), b"alpha").unwrap();
        assert_eq!(
            std::fs::read(new.join(&project.seam_constraints.unwrap().layer.path)).unwrap(),
            b"pins"
        );
        assert_eq!(
            std::fs::read(new.join(project.color_management.ocio_config.unwrap())).unwrap(),
            b"color"
        );
        let aurastitch_core::patch::PatchSource::ExternalLayer {
            rgb_path,
            alpha_path,
            ..
        } = &project.patches[0].source
        else {
            panic!("external layer")
        };
        assert_eq!(std::fs::read(new.join(rgb_path)).unwrap(), b"layer");
        assert_eq!(
            std::fs::read(new.join(alpha_path.as_ref().unwrap())).unwrap(),
            b"alpha"
        );
    }

    /// `output.blend_planes` is skip-at-default, so legacy JSON
    /// (and default projects) never carry the field — byte-identical
    /// round-trip — while an explicitly enabled project round-trips the flag.
    fn blend_planes_project(blend_planes: bool, format: &str) -> AuraProjectV1 {
        let output = OutputSettingsV1 {
            format: format.to_string(),
            blend_planes,
            ..Default::default()
        };
        AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output,
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        }
    }

    #[test]
    fn blend_planes_default_is_off_and_absent_from_serialized_json() {
        let project = blend_planes_project(false, "tiff16");
        assert!(!project.output.blend_planes);
        let json = serde_json::to_string(&project).unwrap();
        assert!(
            !json.contains("blend_planes"),
            "skip-at-default violated: {json}"
        );
        // Legacy JSON (no field at all) parses with the default.
        let parsed: AuraProjectV1 =
            serde_json::from_str(&json).expect("legacy JSON without the field parses");
        assert!(!parsed.output.blend_planes);
    }

    #[test]
    fn blend_planes_enabled_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.json");
        let project = blend_planes_project(true, "tiff16");
        project.save_json(&path).unwrap();
        let loaded = AuraProjectV1::load_json(&path).unwrap();
        assert!(loaded.output.blend_planes);
        let json = serde_json::to_string(&project).unwrap();
        assert!(json.contains("\"blend_planes\":true"), "{json}");
    }

    // ---- per-image Blend Priority ----

    #[test]
    fn blend_priority_default_is_neutral_100_and_skipped_in_json() {
        let project = blend_planes_project(false, "png");
        assert_eq!(project.images[0].blend_priority, 100);
        let json = serde_json::to_string(&project).unwrap();
        assert!(
            !json.contains("blend_priority"),
            "skip-at-default violated: {json}"
        );
        // Older projects without the field deserialize to the neutral default.
        let parsed: AuraProjectV1 =
            serde_json::from_str(&json).expect("legacy JSON without the field parses");
        assert_eq!(parsed.images[0].blend_priority, 100);
        // And the neutral default still round-trips byte-identically.
        let reparsed = serde_json::to_string(&parsed).unwrap();
        assert_eq!(json, reparsed);
    }

    #[test]
    fn blend_priority_non_default_roundtrips() {
        let mut project = blend_planes_project(false, "png");
        project.images[0].blend_priority = 150;
        project.images[1].blend_priority = 0;
        let json = serde_json::to_string(&project).unwrap();
        assert!(json.contains("\"blend_priority\":150"), "{json}");
        assert!(json.contains("\"blend_priority\":0"), "{json}");
        // The neutral image stays skipped.
        assert_eq!(json.matches("blend_priority").count(), 2, "{json}");
        let parsed: AuraProjectV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.images[0].blend_priority, 150);
        assert_eq!(parsed.images[1].blend_priority, 0);
        // Legacy project files (pre-field) carry no key at all.
        let legacy = r#"{"version":1,"images":[]}"#;
        let empty: AuraProjectV1 = serde_json::from_str(legacy).unwrap();
        assert!(empty.images.is_empty());
    }

    #[test]
    fn validate_rejects_out_of_range_blend_priority() {
        // Same 0..=10000 contract the IPC edit surface enforces (neutral 100):
        // a hand-edited project outside the range fails validation instead of
        // producing an unbounded crossfade share factor.
        let mut project = blend_planes_project(false, "png");
        project.images[0].blend_priority = 10001;
        let err = project.validate_basic().unwrap_err();
        assert!(
            format!("{err:#}").contains("blend_priority must be within 0..=10000"),
            "{err:#}"
        );
        // The cap itself is accepted.
        project.images[0].blend_priority = 10000;
        project.validate_basic().expect("10000 is the accepted cap");
    }

    #[test]
    fn validate_rejects_blend_planes_with_dng_output() {
        let project = blend_planes_project(true, "dng");
        let err = project.validate_basic().unwrap_err().to_string();
        assert!(
            err.contains("not available for DNG output"),
            "unexpected error: {err}"
        );
        // TIFF-family (and every other whitelisted format) with the flag
        // stays valid.
        for format in [
            "tiff16", "tiff16f", "tiff32f", "png", "png16", "jpg", "jpeg", "exr", "jxl", "jxl16",
            "jp2",
        ] {
            assert!(
                blend_planes_project(true, format).validate_basic().is_ok(),
                "blend_planes with {format} must validate"
            );
        }
        // DNG *without* the flag stays valid (historical behavior).
        assert!(blend_planes_project(false, "dng").validate_basic().is_ok());
    }

    #[test]
    fn legacy_project_migrates_to_aura_project_v1() {
        let legacy = aurastitch_core::project::ProjectV1 {
            version: 1,
            inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
            stitch_params: aurastitch_core::types::StitchParams {
                feature_detector: aurastitch_core::types::FeatureDetector::Akaze,
                confidence_threshold: 0.8,
                projection: aurastitch_core::types::Projection::Spherical,
                blend_strength: 5.0,
                force: true,
                allow_fisheye: false,
                fisheye_output_fov_deg: None,
                preview_max_dimension: None,
                control_points: None,
                exposure_comp: Default::default(),
                white_balance: Default::default(),
                per_image_white_balance: Default::default(),
                vignetting: Default::default(),
                exposure_group_ids: Default::default(),
                white_balance_group_ids: Default::default(),
                vignette_group_ids: Default::default(),
                hdr_workflow: Default::default(),
                tonemap: Default::default(),
                raw_preprocess: Default::default(),
                viewpoint_plane_axis: "z".to_string(),
            },
            hdr_brackets: None,
        };
        let p = AuraProjectV1::from_legacy_project_v1(&legacy);
        assert_eq!(p.version, 1);
        assert_eq!(p.images.len(), 2);
        assert_eq!(
            p.editor.projection,
            aurastitch_core::types::Projection::Spherical
        );
    }

    #[test]
    fn project_save_is_deterministic() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.json");
        let p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![
                ProjectImageV1 {
                    id: 0,
                    image: ImageRef {
                        path: PathBuf::from("b.png"),
                        content_hash: Some("h2".into()),
                        hash_algorithm: default_hash_algorithm(),
                        hash_mtime: Some(1),
                        hash_size: None,
                    },
                    exif: None,
                    source_metadata: None,
                    camera_metadata_override: None,
                    lens_group_id: None,
                    exposure_group_id: None,
                    wb_group_id: None,
                    wb_kelvin_offset: 0,
                    wb_tint_offset: 0.0,
                    enabled: true,
                    viewpoint_correction: false,
                    priority: 0,
                    blend_priority: 100,
                    exposure_gain_rgb: None,
                    bracket_id: None,
                    exposure_value: None,
                    embedded_lens_profile: None,
                },
                ProjectImageV1 {
                    id: 1,
                    image: ImageRef {
                        path: PathBuf::from("a.png"),
                        content_hash: Some("h1".into()),
                        hash_algorithm: default_hash_algorithm(),
                        hash_mtime: Some(2),
                        hash_size: None,
                    },
                    exif: None,
                    source_metadata: None,
                    camera_metadata_override: None,
                    lens_group_id: None,
                    exposure_group_id: None,
                    wb_group_id: None,
                    wb_kelvin_offset: 0,
                    wb_tint_offset: 0.0,
                    enabled: true,
                    viewpoint_correction: false,
                    priority: 0,
                    blend_priority: 100,
                    exposure_gain_rgb: None,
                    bracket_id: None,
                    exposure_value: None,
                    embedded_lens_profile: None,
                },
            ],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                output_width: 10,
                output_height: 5,
                ..aurastitch_core::panorama::EditorState::default()
            },
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
            straighten_constraints: None,
        };
        p.save_json(&path).unwrap();
        let a = std::fs::read_to_string(&path).unwrap();
        p.save_json(&path).unwrap();
        let b = std::fs::read_to_string(&path).unwrap();
        assert_eq!(a, b);
        assert!(a.contains("\"id\": 0"));
        assert!(a.contains("\"id\": 1"));
    }

    #[test]
    fn project_color_management_roundtrips() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.json");
        let mut p = AuraProjectV1::from_legacy_project_v1(&aurastitch_core::project::ProjectV1 {
            version: 1,
            inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
            stitch_params: aurastitch_core::types::StitchParams {
                feature_detector: aurastitch_core::types::FeatureDetector::Akaze,
                confidence_threshold: 0.8,
                projection: aurastitch_core::types::Projection::Spherical,
                blend_strength: 5.0,
                force: true,
                allow_fisheye: false,
                fisheye_output_fov_deg: None,
                preview_max_dimension: None,
                control_points: None,
                exposure_comp: Default::default(),
                white_balance: Default::default(),
                per_image_white_balance: Default::default(),
                vignetting: Default::default(),
                exposure_group_ids: Default::default(),
                white_balance_group_ids: Default::default(),
                vignette_group_ids: Default::default(),
                hdr_workflow: Default::default(),
                tonemap: Default::default(),
                raw_preprocess: Default::default(),
                viewpoint_plane_axis: "z".to_string(),
            },
            hdr_brackets: None,
        });
        p.color_management = ColorManagementSettingsV1 {
            enabled: true,
            ocio_config: Some("config.ocio".to_string()),
            display: "sRGB".to_string(),
            view: "ACES 1.0 SDR-video".to_string(),
        };
        p.save_json(&path).unwrap();
        let loaded = AuraProjectV1::load_json(&path).unwrap();
        assert!(loaded.color_management.enabled);
        assert_eq!(loaded.color_management.display, "sRGB");
        assert_eq!(loaded.color_management.view, "ACES 1.0 SDR-video");
        assert_eq!(
            loaded.color_management.ocio_config.as_deref(),
            Some("config.ocio")
        );
    }

    #[test]
    fn project_annotations_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.json");

        let mut p = AuraProjectV1::from_legacy_project_v1(&aurastitch_core::project::ProjectV1 {
            version: 1,
            inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
            stitch_params: aurastitch_core::types::StitchParams {
                feature_detector: aurastitch_core::types::FeatureDetector::Akaze,
                confidence_threshold: 0.8,
                projection: aurastitch_core::types::Projection::Spherical,
                blend_strength: 5.0,
                force: true,
                allow_fisheye: false,
                fisheye_output_fov_deg: None,
                preview_max_dimension: None,
                control_points: None,
                exposure_comp: Default::default(),
                white_balance: Default::default(),
                per_image_white_balance: Default::default(),
                vignetting: Default::default(),
                exposure_group_ids: Default::default(),
                white_balance_group_ids: Default::default(),
                vignette_group_ids: Default::default(),
                hdr_workflow: Default::default(),
                tonemap: Default::default(),
                raw_preprocess: Default::default(),
                viewpoint_plane_axis: "z".to_string(),
            },
            hdr_brackets: None,
        });

        p.editor_ui.annotations = crate::annotations::AnnotationDocumentV1 {
            version: 1,
            layers: vec![crate::annotations::AnnotationLayerV1 {
                id: "layer0".to_string(),
                name: "Review".to_string(),
                visible: true,
                locked: false,
                annotations: vec![crate::annotations::AnnotationV1 {
                    id: "ann0".to_string(),
                    label: "".to_string(),
                    geometry: crate::annotations::AnnotationGeometryV1::Marker {
                        space: crate::annotations::AnnotationSpaceV1::OutputUv,
                        anchor: [0.1, 0.2],
                    },
                    style: Default::default(),
                }],
            }],
            deleted_annotation_ids: vec![],
            deleted_layer_ids: vec![],
        };

        p.save_json(&path).unwrap();
        let loaded = AuraProjectV1::load_json(&path).unwrap();
        assert_eq!(loaded.editor_ui.annotations.version, 1);
        assert_eq!(loaded.editor_ui.annotations.layers.len(), 1);
        assert_eq!(loaded.editor_ui.annotations.layers[0].annotations.len(), 1);
        assert_eq!(
            loaded.editor_ui.annotations.layers[0].annotations[0].id,
            "ann0"
        );
    }

    #[test]
    fn template_hdr_workflow_and_tonemap_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("t.json");

        let t = TemplateV1 {
            version: 1,
            app_version_min: "0.0.0".to_string(),
            name: "HDR Template".to_string(),
            description: Some("test".to_string()),
            created_at: "2026-02-26T00:00:00Z".to_string(),
            settings: TemplateSettingsV1 {
                photometric: PhotometricSettingsV1 {
                    hdr_workflow: aurastitch_core::hdr::HdrWorkflow::MergeToHdr,
                    tonemap: aurastitch_core::hdr::ToneMapParams {
                        exposure: 1.0,
                        contrast: 1.5,
                        saturation: 0.8,
                        gamma: 2.2,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                output: OutputSettingsV1 {
                    format: "exr".to_string(),
                    ldr_profile: None,
                    hdr_profile: None,
                    colorspace: "linear".to_string(),
                    input_assume: "srgb".to_string(),
                    stereo_layout: "separate".to_string(),
                    dither: Default::default(),

                    blend_planes: false,
                    hdr_blend_planes: false,
                },
                color_management: ColorManagementSettingsV1::default(),
                editor: aurastitch_core::panorama::EditorState::default(),
                stitch_mode: Default::default(),
                planar: Default::default(),
                optimize: None,
                control_point_assistant: Default::default(),
                lens_groups: Vec::new(),
                response_curves: Vec::new(),
                lens_group_response_curves: std::collections::BTreeMap::new(),
                image_response_curves: std::collections::BTreeMap::new(),
                response_curve_behavior: Default::default(),
                image_camera_overrides: BTreeMap::new(),
                lens_group_camera_overrides: BTreeMap::new(),
                rig: None,
                stereo: None,
                sequence: None,
            },
        };

        t.save_json(&path).unwrap();
        let loaded = TemplateV1::load_json(&path).unwrap();
        assert_eq!(
            loaded.settings.photometric.hdr_workflow,
            aurastitch_core::hdr::HdrWorkflow::MergeToHdr
        );
        assert_eq!(loaded.settings.photometric.tonemap.exposure, 1.0);
        assert_eq!(loaded.settings.photometric.tonemap.contrast, 1.5);
        assert_eq!(loaded.settings.output.format, "exr");
        assert_eq!(loaded.settings.output.colorspace, "linear");
    }

    /// Batch Builder wizard "Empty template" option: `TemplateV1::empty_default`
    /// is a valid, deterministic settings-only template that round-trips through
    /// save/load unchanged and applies as a pure default-settings project.
    #[test]
    fn empty_default_template_is_valid_and_deterministic() {
        let t = TemplateV1::empty_default();
        assert_eq!(t.version, 1);
        assert!(t.settings.rig.is_none());
        assert!(t.settings.optimize.is_none());
        assert!(t.settings.lens_groups.is_empty());
        assert!(t.settings.response_curves.is_empty());
        assert_eq!(t.settings.output.format, "png");
        assert_eq!(t.settings.stitch_mode, Default::default());

        // Deterministic: the constructor is not wall-clock dependent.
        let again = TemplateV1::empty_default();
        let json_a = serde_json::to_vec_pretty(&t).unwrap();
        let json_b = serde_json::to_vec_pretty(&again).unwrap();
        assert_eq!(json_a, json_b);

        // Round-trips through the same load path a template file uses.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("empty.json");
        t.save_json(&path).unwrap();
        let loaded = TemplateV1::load_json(&path).unwrap();
        // TemplateV1 does not derive PartialEq (it embeds core editor state);
        // canonical JSON equality is the same contract save/load uses.
        assert_eq!(
            serde_json::to_value(&loaded).unwrap(),
            serde_json::to_value(&t).unwrap()
        );

        // Applying the settings to a project is a pure defaults application:
        // the project still validates (the same validation generated batch
        // projects undergo in build_project_from_template).
        let mut project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        project.photometric.response = "srgb".to_string();
        t.settings.apply_to_project(&mut project);
        project
            .validate_basic()
            .expect("empty-template project validates");
    }

    /// Template saves must go through the atomic write path
    /// (project_fs::write_file_atomic): byte-identical output to a direct
    /// serialization, replace-on-save must keep the same bytes, and no
    /// temp-file litter may survive a successful save.
    #[test]
    fn template_save_json_is_atomic_and_byte_identical() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nested").join("t.json");
        let t = TemplateV1 {
            version: 1,
            app_version_min: "0.0.0".to_string(),
            name: "Atomic Template".to_string(),
            description: None,
            created_at: "2026-10-14T00:00:00Z".to_string(),
            settings: TemplateSettingsV1 {
                photometric: PhotometricSettingsV1::default(),
                output: OutputSettingsV1 {
                    format: "png".to_string(),
                    ldr_profile: None,
                    hdr_profile: None,
                    colorspace: "srgb".to_string(),
                    input_assume: "srgb".to_string(),
                    stereo_layout: "separate".to_string(),
                    dither: Default::default(),

                    blend_planes: false,
                    hdr_blend_planes: false,
                },
                color_management: ColorManagementSettingsV1::default(),
                editor: aurastitch_core::panorama::EditorState::default(),
                stitch_mode: Default::default(),
                planar: Default::default(),
                optimize: None,
                control_point_assistant: Default::default(),
                lens_groups: Vec::new(),
                response_curves: Vec::new(),
                lens_group_response_curves: std::collections::BTreeMap::new(),
                image_response_curves: std::collections::BTreeMap::new(),
                response_curve_behavior: Default::default(),
                image_camera_overrides: BTreeMap::new(),
                lens_group_camera_overrides: BTreeMap::new(),
                rig: None,
                stereo: None,
                sequence: None,
            },
        };
        t.save_json(&path).unwrap();

        // Byte-identity: the atomic path writes exactly the same bytes a
        // direct serialization produces.
        let expected = serde_json::to_vec_pretty(&t).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), expected);

        // Re-saving over an existing file (atomic replace) keeps the bytes.
        t.save_json(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), expected);

        // No temp-file litter survives a successful save.
        let litter: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "tmp").unwrap_or(false))
            .collect();
        assert!(litter.is_empty(), "temp files left behind: {litter:?}");
    }

    #[test]
    fn template_roundtrips_stereo_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("stereo_template.json");

        let t = TemplateV1 {
            version: 1,
            app_version_min: "0.0.0".to_string(),
            name: "Stereo Template".to_string(),
            description: None,
            created_at: "2026-03-08T00:00:00Z".to_string(),
            settings: TemplateSettingsV1 {
                photometric: PhotometricSettingsV1::default(),
                output: OutputSettingsV1 {
                    format: "png".to_string(),
                    ldr_profile: None,
                    hdr_profile: None,
                    colorspace: "srgb".to_string(),
                    input_assume: "srgb".to_string(),
                    stereo_layout: "ou".to_string(),
                    dither: Default::default(),

                    blend_planes: false,
                    hdr_blend_planes: false,
                },
                color_management: ColorManagementSettingsV1::default(),
                editor: aurastitch_core::panorama::EditorState::default(),
                stitch_mode: Default::default(),
                planar: Default::default(),
                optimize: None,
                control_point_assistant: Default::default(),
                lens_groups: Vec::new(),
                response_curves: Vec::new(),
                lens_group_response_curves: std::collections::BTreeMap::new(),
                image_response_curves: std::collections::BTreeMap::new(),
                response_curve_behavior: Default::default(),
                image_camera_overrides: BTreeMap::new(),
                lens_group_camera_overrides: BTreeMap::new(),
                rig: None,
                stereo: Some(StereoSettingsV1 {
                    enabled: true,
                    baseline_m: 0.064,
                    left_slot_id: "left".to_string(),
                    right_slot_id: "right".to_string(),
                    convergence: StereoConvergenceV1 {
                        mode: "toe_in".to_string(),
                        distance_m: Some(4.0),
                        yaw_offset_deg: None,
                    },
                    lock_seams_across_eyes: true,
                }),
                sequence: None,
            },
        };

        t.save_json(&path).unwrap();
        let loaded = TemplateV1::load_json(&path).unwrap();
        let stereo = loaded.settings.stereo.as_ref().expect("stereo settings");
        assert!(stereo.enabled);
        assert_eq!(stereo.baseline_m, 0.064);
        assert_eq!(stereo.convergence.mode, "toe_in");
        assert_eq!(stereo.convergence.distance_m, Some(4.0));
        assert!(stereo.lock_seams_across_eyes);
        assert_eq!(loaded.settings.output.stereo_layout, "ou");
    }

    #[test]
    fn template_roundtrips_image_camera_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("camera_override_template.json");

        let t = TemplateV1 {
            version: 1,
            app_version_min: "0.0.0".to_string(),
            name: "Camera Override Template".to_string(),
            description: None,
            created_at: "2026-03-10T00:00:00Z".to_string(),
            settings: TemplateSettingsV1 {
                photometric: PhotometricSettingsV1::default(),
                output: OutputSettingsV1::default(),
                color_management: ColorManagementSettingsV1::default(),
                editor: aurastitch_core::panorama::EditorState::default(),
                stitch_mode: Default::default(),
                planar: Default::default(),
                optimize: None,
                control_point_assistant: Default::default(),
                lens_groups: Vec::new(),
                response_curves: Vec::new(),
                lens_group_response_curves: std::collections::BTreeMap::new(),
                image_response_curves: std::collections::BTreeMap::new(),
                response_curve_behavior: Default::default(),
                image_camera_overrides: BTreeMap::from([(
                    1,
                    crate::camera_db::CameraMetadataOverrideV1 {
                        camera_make: Some("Custom".to_string()),
                        camera_model: Some("ProtoCam".to_string()),
                        lens_name: None,
                        sensor_width_mm: Some(44.0),
                        sensor_height_mm: Some(33.0),
                    },
                )]),
                lens_group_camera_overrides: BTreeMap::new(),
                rig: None,
                stereo: None,
                sequence: None,
            },
        };

        t.save_json(&path).unwrap();
        let loaded = TemplateV1::load_json(&path).unwrap();
        assert_eq!(loaded.settings.image_camera_overrides.len(), 1);
        assert_eq!(
            loaded
                .settings
                .image_camera_overrides
                .get(&1)
                .and_then(|value| value.camera_model.as_deref()),
            Some("ProtoCam")
        );
    }

    #[test]
    fn project_roundtrips_all_projections_and_projection_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = aurastitch_core::project::ProjectV1 {
            version: 1,
            inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
            stitch_params: aurastitch_core::types::StitchParams {
                feature_detector: aurastitch_core::types::FeatureDetector::Akaze,
                confidence_threshold: 0.8,
                projection: aurastitch_core::types::Projection::Spherical,
                blend_strength: 5.0,
                force: true,
                allow_fisheye: false,
                fisheye_output_fov_deg: None,
                preview_max_dimension: None,
                control_points: None,
                exposure_comp: Default::default(),
                white_balance: Default::default(),
                per_image_white_balance: Default::default(),
                vignetting: Default::default(),
                exposure_group_ids: Default::default(),
                white_balance_group_ids: Default::default(),
                vignette_group_ids: Default::default(),
                hdr_workflow: Default::default(),
                tonemap: Default::default(),
                raw_preprocess: Default::default(),
                viewpoint_plane_axis: "z".to_string(),
            },
            hdr_brackets: None,
        };

        let projections = [
            aurastitch_core::types::Projection::Spherical,
            aurastitch_core::types::Projection::Cylindrical,
            aurastitch_core::types::Projection::Mercator,
            aurastitch_core::types::Projection::TransverseEquirectangular,
            aurastitch_core::types::Projection::TransverseCylindrical,
            aurastitch_core::types::Projection::TransverseMercator,
            aurastitch_core::types::Projection::Rectilinear,
            aurastitch_core::types::Projection::CircularFisheye,
            aurastitch_core::types::Projection::FullframeFisheye,
            aurastitch_core::types::Projection::Vedutismo,
            aurastitch_core::types::Projection::TransverseVedutismo,
            aurastitch_core::types::Projection::Stereographic,
            aurastitch_core::types::Projection::StereographicDown,
        ];

        for (i, proj) in projections.iter().copied().enumerate() {
            let mut p = AuraProjectV1::from_legacy_project_v1(&legacy);
            p.editor.projection = proj;
            p.editor.projection_settings.equirectangular_compression = 0.25;
            p.editor.projection_settings.cylindrical_compression = 0.5;
            p.editor.projection_settings.mercator_compression = 0.75;
            p.editor.projection_settings.vedutismo_compression = 1.0;

            let path = tmp.path().join(format!("p_{i}.json"));
            p.save_json(&path).unwrap();
            let loaded = AuraProjectV1::load_json(&path).unwrap();
            assert_eq!(loaded.editor.projection, proj);
            assert!(
                (loaded
                    .editor
                    .projection_settings
                    .equirectangular_compression
                    - 0.25)
                    .abs()
                    < 1e-12
            );
            assert!(
                (loaded.editor.projection_settings.cylindrical_compression - 0.5).abs() < 1e-12
            );
            assert!((loaded.editor.projection_settings.mercator_compression - 0.75).abs() < 1e-12);
            assert!((loaded.editor.projection_settings.vedutismo_compression - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn template_roundtrips_projection_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("t.json");
        let mut editor = aurastitch_core::panorama::EditorState {
            projection: aurastitch_core::types::Projection::Mercator,
            ..Default::default()
        };
        editor.projection_settings.mercator_compression = 0.5;

        let t = TemplateV1 {
            version: 1,
            app_version_min: "0.0.0".to_string(),
            name: "Proj Template".to_string(),
            description: None,
            created_at: "2026-03-04T00:00:00Z".to_string(),
            settings: TemplateSettingsV1 {
                photometric: Default::default(),
                output: Default::default(),
                color_management: Default::default(),
                editor,
                stitch_mode: Default::default(),
                planar: Default::default(),
                optimize: None,
                sequence: None,
                control_point_assistant: Default::default(),
                lens_groups: Vec::new(),
                response_curves: Vec::new(),
                lens_group_response_curves: std::collections::BTreeMap::new(),
                image_response_curves: std::collections::BTreeMap::new(),
                response_curve_behavior: Default::default(),
                image_camera_overrides: BTreeMap::new(),
                lens_group_camera_overrides: BTreeMap::new(),
                rig: None,
                stereo: None,
            },
        };

        t.save_json(&path).unwrap();
        let loaded = TemplateV1::load_json(&path).unwrap();
        assert_eq!(
            loaded.settings.editor.projection,
            aurastitch_core::types::Projection::Mercator
        );
        assert!(
            (loaded
                .settings
                .editor
                .projection_settings
                .mercator_compression
                - 0.5)
                .abs()
                < 1e-12
        );
    }

    #[test]
    fn sequence_lock_policy_disables_selected_optimize_flags() {
        let mut opt = ProjectOptimizeV1 {
            optimize_poses: true,
            fixed_images: vec![0, 2, 3],
            optimize_lens: true,
            optimize_distortion: true,
            optimize_principal_point: true,
            optimize_shift: true,
            optimize_viewpoint: true,
            optimize_rolling_shutter: true,
            ..Default::default()
        };
        let policy = SequenceLockPolicyV1 {
            lock_poses: true,
            lock_lens: true,
            lock_distortion: false,
            lock_principal_point: true,
            lock_shift: false,
            lock_viewpoint: true,
            lock_rolling_shutter: true,
        };
        policy.apply_to_optimize(&mut opt);

        assert!(!opt.optimize_poses);
        assert!(opt.fixed_images.is_empty());
        assert!(!opt.optimize_lens);
        assert!(opt.optimize_distortion);
        assert!(!opt.optimize_principal_point);
        assert!(opt.optimize_shift);
        assert!(!opt.optimize_viewpoint);
        assert!(!opt.optimize_rolling_shutter);
    }

    #[test]
    fn validate_rejects_noncontiguous_ids_and_unknown_masks() {
        let bad = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![
                ProjectImageV1 {
                    id: 5,
                    image: ImageRef {
                        path: PathBuf::from("a.png"),
                        content_hash: None,
                        hash_algorithm: default_hash_algorithm(),
                        hash_mtime: None,
                        hash_size: None,
                    },
                    exif: None,
                    source_metadata: None,
                    camera_metadata_override: None,
                    lens_group_id: None,
                    exposure_group_id: None,
                    wb_group_id: None,
                    wb_kelvin_offset: 0,
                    wb_tint_offset: 0.0,
                    enabled: true,
                    viewpoint_correction: false,
                    priority: 0,
                    blend_priority: 100,
                    exposure_gain_rgb: None,
                    bracket_id: None,
                    exposure_value: None,
                    embedded_lens_profile: None,
                },
                ProjectImageV1 {
                    id: 6,
                    image: ImageRef {
                        path: PathBuf::from("b.png"),
                        content_hash: None,
                        hash_algorithm: default_hash_algorithm(),
                        hash_mtime: None,
                        hash_size: None,
                    },
                    exif: None,
                    source_metadata: None,
                    camera_metadata_override: None,
                    lens_group_id: None,
                    exposure_group_id: None,
                    wb_group_id: None,
                    wb_kelvin_offset: 0,
                    wb_tint_offset: 0.0,
                    enabled: true,
                    viewpoint_correction: false,
                    priority: 0,
                    blend_priority: 100,
                    exposure_gain_rgb: None,
                    bracket_id: None,
                    exposure_value: None,
                    embedded_lens_profile: None,
                },
            ],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::from_iter([(
                99u32,
                MaskRefV1 {
                    path: PathBuf::from("m.png"),
                    content_hash: None,
                    width: None,
                    height: None,
                },
            )]),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                output_width: 10,
                output_height: 5,
                ..aurastitch_core::panorama::EditorState::default()
            },
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
            straighten_constraints: None,
        };
        let err = bad.validate_basic().unwrap_err();
        let s = format!("{err:#}");
        assert!(
            s.contains("id == index") || s.contains("mask references unknown image id"),
            "{s}"
        );
    }

    #[test]
    fn editor_ui_defaults_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("p.json");
        let p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        p.save_json(&path).unwrap();
        let loaded = AuraProjectV1::load_json(&path).unwrap();
        assert_eq!(loaded.editor_ui.overlays.grid_density, 3);
        assert_eq!(
            loaded.editor_ui.detail_viewer.mode,
            DetailViewerModeV1::Zoom
        );
        assert_eq!(
            loaded.editor_ui.post_process.preview_mode,
            EditorPreviewModeV1::DisplayReferred
        );
    }

    #[test]
    fn editor_ui_post_process_preview_mode_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("post-process.project.json");
        let mut p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        p.editor_ui.post_process.preview_mode = EditorPreviewModeV1::TrueHdr;
        p.save_json(&path).unwrap();
        let loaded = AuraProjectV1::load_json(&path).unwrap();
        assert_eq!(
            loaded.editor_ui.post_process.preview_mode,
            EditorPreviewModeV1::TrueHdr
        );
    }

    #[test]
    fn validate_rejects_invalid_editor_ui_values() {
        let mut p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        p.editor_ui.overlays.grid_density = 0;
        let err = p.validate_basic().unwrap_err();
        assert!(format!("{err:#}").contains("grid_density"));
    }

    #[test]
    fn lens_profile_sync_applies_when_unlocked_and_out_of_date() {
        let mut p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: vec![aurastitch_core::lens::LensGroup {
                id: "g1".to_string(),
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams {
                    fx: 100.0,
                    fy: 100.0,
                    cx: 0.0,
                    cy: 0.0,
                    k1: 0.0,
                    k2: 0.0,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
                },
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: vec![crate::lens_profiles::LensProfileV1 {
                version: 1,
                id: "p1".to_string(),
                name: "Profile".to_string(),
                created_at: None,
                updated_at: None,
                tags: Vec::new(),
                source: crate::lens_profiles::LensProfileSourceV1::Manual,
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams {
                    fx: 200.0,
                    fy: 201.0,
                    cx: 10.0,
                    cy: 11.0,
                    k1: 0.1,
                    k2: 0.0,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
                },
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            lens_profile_bindings: BTreeMap::from_iter([(
                "g1".to_string(),
                crate::lens_profiles::LensGroupProfileBindingV1 {
                    profile_id: "p1".to_string(),
                    locked: false,
                    applied_payload_hash: None,
                },
            )]),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };

        p.sync_lens_profile_bindings();
        let g = p.lens_groups.iter().find(|g| g.id == "g1").unwrap();
        assert_eq!(g.params.fx, 200.0);
        let h = p
            .lens_profiles
            .iter()
            .find(|x| x.id == "p1")
            .unwrap()
            .payload_hash()
            .unwrap();
        assert_eq!(
            p.lens_profile_bindings
                .get("g1")
                .unwrap()
                .applied_payload_hash
                .as_deref(),
            Some(h.as_str())
        );
    }

    #[test]
    fn lens_profile_sync_does_not_apply_when_locked() {
        let mut p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: vec![aurastitch_core::lens::LensGroup {
                id: "g1".to_string(),
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams {
                    fx: 100.0,
                    fy: 100.0,
                    cx: 0.0,
                    cy: 0.0,
                    k1: 0.0,
                    k2: 0.0,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
                },
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: vec![crate::lens_profiles::LensProfileV1 {
                version: 1,
                id: "p1".to_string(),
                name: "Profile".to_string(),
                created_at: None,
                updated_at: None,
                tags: Vec::new(),
                source: crate::lens_profiles::LensProfileSourceV1::Manual,
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams {
                    fx: 200.0,
                    fy: 200.0,
                    cx: 0.0,
                    cy: 0.0,
                    k1: 0.0,
                    k2: 0.0,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
                },
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            lens_profile_bindings: BTreeMap::from_iter([(
                "g1".to_string(),
                crate::lens_profiles::LensGroupProfileBindingV1 {
                    profile_id: "p1".to_string(),
                    locked: true,
                    applied_payload_hash: None,
                },
            )]),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };

        p.sync_lens_profile_bindings();
        let g = p.lens_groups.iter().find(|g| g.id == "g1").unwrap();
        assert_eq!(g.params.fx, 100.0);
        assert!(p
            .lens_profile_bindings
            .get("g1")
            .unwrap()
            .applied_payload_hash
            .is_none());
    }

    #[test]
    fn stereo_enabled_requires_rig() {
        let p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: Some(StereoSettingsV1 {
                enabled: true,
                ..Default::default()
            }),
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        let err = p.validate_basic().unwrap_err();
        let s = err.to_string();
        assert!(
            s.contains("requires a rig") || s.contains("project.rig"),
            "{s}"
        );
    }

    #[test]
    fn stereo_enabled_validates_left_right_slots_and_instances() {
        let rig = ProjectRigV1 {
            version: 1,
            name: "stereo".to_string(),
            slots: vec![
                RigSlotV1 {
                    id: "left".to_string(),
                    label: "Left".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
                RigSlotV1 {
                    id: "right".to_string(),
                    label: "Right".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
            ],
            instances: vec![RigInstanceV1 {
                id: "cap0".to_string(),
                slots: BTreeMap::from_iter([
                    ("left".to_string(), 0u32),
                    ("right".to_string(), 1u32),
                ]),
            }],
        };

        let p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: Some(rig),
            stereo: Some(StereoSettingsV1 {
                enabled: true,
                baseline_m: 0.064,
                left_slot_id: "left".to_string(),
                right_slot_id: "right".to_string(),
                convergence: StereoConvergenceV1::default(),
                lock_seams_across_eyes: true,
            }),
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };

        p.validate_basic().unwrap();
    }

    #[test]
    fn rig_validation_rejects_duplicate_slot_ids() {
        let rig = ProjectRigV1 {
            version: 1,
            name: "r".to_string(),
            slots: vec![
                RigSlotV1 {
                    id: "s0".to_string(),
                    label: "".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
                RigSlotV1 {
                    id: "s0".to_string(),
                    label: "".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
            ],
            instances: vec![RigInstanceV1 {
                id: "i0".to_string(),
                slots: BTreeMap::new(),
            }],
        };
        let err = rig.validate_basic(2).unwrap_err();
        assert!(err.to_string().contains("duplicate rig slot id"));
    }

    #[test]
    fn rig_validation_rejects_duplicate_image_assignment() {
        let rig = ProjectRigV1 {
            version: 1,
            name: "r".to_string(),
            slots: vec![
                RigSlotV1 {
                    id: "s0".to_string(),
                    label: "".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
                RigSlotV1 {
                    id: "s1".to_string(),
                    label: "".to_string(),
                    rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    translation_rig: None,
                    lock_rotation: true,
                    lock_translation: true,
                },
            ],
            instances: vec![RigInstanceV1 {
                id: "i0".to_string(),
                slots: BTreeMap::from_iter([("s0".to_string(), 0u32), ("s1".to_string(), 0u32)]),
            }],
        };
        let err = rig.validate_basic(2).unwrap_err();
        assert!(err.to_string().contains("more than once"));
    }

    #[test]
    fn project_roundtrips_response_curves_and_assignments() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("curve_project.json");
        let mut curve = aurastitch_core::hdr::ResponseCurveAssetV1::identity("curve-a", "Curve A");
        curve.camera_model_key = Some("canon::eos-r5".to_string());
        curve.provenance.tool_version = "0.1.0".to_string();
        curve.refresh_content_hash();

        let project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: vec![curve.clone()],
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: BTreeMap::from([(
                0u32,
                aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                    asset_id: "curve-a".to_string(),
                },
            )]),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };

        project.save_json(&path).unwrap();
        let loaded = AuraProjectV1::load_json(&path).unwrap();
        assert_eq!(loaded.response_curves, vec![curve]);
        assert_eq!(
            loaded.image_response_curves.get(&0),
            Some(&aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: "curve-a".to_string()
            })
        );
    }

    #[test]
    fn effective_response_curve_resolution_prefers_image_then_lens_group_then_auto() {
        let mut auto_curve =
            aurastitch_core::hdr::ResponseCurveAssetV1::identity("auto-curve", "Auto Curve");
        auto_curve.camera_model_key = Some("nikon::z8".to_string());
        auto_curve.refresh_content_hash();
        let explicit_curve = aurastitch_core::hdr::ResponseCurveAssetV1::identity(
            "explicit-curve",
            "Explicit Curve",
        );
        let mut project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: vec![auto_curve.clone(), explicit_curve.clone()],
            lens_group_response_curves: BTreeMap::from([(
                "lg0".to_string(),
                aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                    asset_id: explicit_curve.id.clone(),
                },
            )]),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        project.images[0].lens_group_id = Some("lg0".to_string());
        project.images[0].exif = Some(aurastitch_core::exif::ExifSummary {
            has_exif: true,
            make_name: Some("Nikon".to_string()),
            model_name: Some("Z8".to_string()),
            ..Default::default()
        });

        assert_eq!(
            project
                .effective_response_curve_asset_for_image(0)
                .map(|curve| curve.id.as_str()),
            Some("explicit-curve")
        );

        project
            .image_response_curves
            .insert(0, aurastitch_core::hdr::ResponseCurveSelectionV1::Linear);
        assert!(project
            .effective_response_curve_asset_for_image(0)
            .is_none());

        project
            .image_response_curves
            .insert(0, aurastitch_core::hdr::ResponseCurveSelectionV1::Auto);
        project.lens_group_response_curves.clear();
        assert_eq!(
            project
                .effective_response_curve_asset_for_image(0)
                .map(|curve| curve.id.as_str()),
            Some("auto-curve")
        );
    }

    #[test]
    fn template_apply_preserves_explicit_image_curve_and_skips_missing_assets_when_copy_disabled() {
        let existing_curve =
            aurastitch_core::hdr::ResponseCurveAssetV1::identity("curve-a", "Curve A");
        let template_curve =
            aurastitch_core::hdr::ResponseCurveAssetV1::identity("curve-b", "Curve B");
        let mut project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: vec![existing_curve.clone()],
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::from([(
                0u32,
                aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                    asset_id: existing_curve.id.clone(),
                },
            )]),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        let settings = TemplateSettingsV1 {
            stitch_mode: Default::default(),
            planar: Default::default(),
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            optimize: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: vec![template_curve.clone()],
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::from([(
                0u32,
                aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                    asset_id: template_curve.id.clone(),
                },
            )]),
            response_curve_behavior: TemplateResponseCurveBehaviorV1 {
                copy_assets: false,
                apply_lens_group_assignments: true,
                apply_image_assignments: true,
            },
            image_camera_overrides: BTreeMap::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            rig: None,
            stereo: None,
            sequence: None,
        };

        settings.apply_to_project(&mut project);

        assert_eq!(project.response_curves, vec![existing_curve]);
        assert_eq!(
            project.image_response_curves.get(&0),
            Some(&aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: "curve-a".to_string()
            })
        );
    }

    #[test]
    fn estimate_response_curve_for_bracket_id_is_preview_only() {
        let tmp = tempfile::tempdir().unwrap();
        let img_a = tmp.path().join("a.png");
        let img_b = tmp.path().join("b.png");
        image::RgbImage::from_fn(8, 1, |x, _| {
            let value = (((x + 1) as f32 / 9.0).sqrt() * 255.0) as u8;
            image::Rgb([value, value, value])
        })
        .save(&img_a)
        .unwrap();
        image::RgbImage::from_fn(8, 1, |x, _| {
            let value = ((((x + 1) as f32 / 9.0) * 2.0).clamp(0.0, 1.0).sqrt() * 255.0) as u8;
            image::Rgb([value, value, value])
        })
        .save(&img_b)
        .unwrap();

        let mut project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        for (idx, image) in project.images.iter_mut().enumerate() {
            image.bracket_id = Some("br-1".to_string());
            image.exposure_value = Some(if idx == 0 { 1.0 } else { 2.0 });
            image.exif = Some(aurastitch_core::exif::ExifSummary {
                has_exif: true,
                make_name: Some("Sony".to_string()),
                model_name: Some("A7C".to_string()),
                ..Default::default()
            });
        }
        let before = project.clone();

        let estimate = project
            .estimate_response_curve_for_bracket_id(
                tmp.path(),
                "br-1",
                Some("dataset://preview"),
                "0.1.0",
            )
            .unwrap();

        assert_eq!(project.response_curves, before.response_curves);
        assert_eq!(project.image_response_curves, before.image_response_curves);
        assert!(estimate.asset.id.starts_with("response-curve::sony::a7c::"));
    }

    #[test]
    fn estimate_response_curve_for_bracket_id_rejects_mixed_camera_models() {
        let tmp = tempfile::tempdir().unwrap();
        let img_a = tmp.path().join("a.png");
        let img_b = tmp.path().join("b.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([64, 64, 64, 255]))
            .save(&img_a)
            .unwrap();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([128, 128, 128, 255]))
            .save(&img_b)
            .unwrap();

        let mut project = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        for (idx, image) in project.images.iter_mut().enumerate() {
            image.bracket_id = Some("br-1".to_string());
            image.exposure_value = Some(if idx == 0 { 1.0 } else { 2.0 });
        }
        project.images[0].exif = Some(aurastitch_core::exif::ExifSummary {
            has_exif: true,
            make_name: Some("Sony".to_string()),
            model_name: Some("A7C".to_string()),
            ..Default::default()
        });
        project.images[1].exif = Some(aurastitch_core::exif::ExifSummary {
            has_exif: true,
            make_name: Some("Canon".to_string()),
            model_name: Some("R5".to_string()),
            ..Default::default()
        });

        let err = project
            .estimate_response_curve_for_bracket_id(tmp.path(), "br-1", None, "0.1.0")
            .unwrap_err();
        assert!(err.to_string().contains("mixes camera models"));
    }

    #[test]
    fn first_1mb_hash_bounds_and_prefix_match() {
        use sha2::Digest as _;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.bin");

        // 1 MiB + 4096 bytes: the hash must cover exactly the first 1 MiB.
        let mut bytes = vec![0u8; 1024 * 1024 + 4096];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        std::fs::write(&path, &bytes).unwrap();
        let got = compute_image_hash_first_1mb(&path).unwrap();

        let mut hasher = sha2::Sha256::new();
        hasher.update(&bytes[..1024 * 1024]);
        let want_prefix = hex::encode(hasher.finalize());
        assert_eq!(got, want_prefix, "must hash exactly the first 1 MiB");

        // A file smaller than 1 MiB hashes its full contents.
        let small = tmp.path().join("small.bin");
        std::fs::write(&small, &bytes[..12345]).unwrap();
        let got_small = compute_image_hash_first_1mb(&small).unwrap();
        let mut hasher = sha2::Sha256::new();
        hasher.update(&bytes[..12345]);
        assert_eq!(got_small, hex::encode(hasher.finalize()));
    }

    #[test]
    fn v2_full_content_hash_is_full_file_plus_length() {
        use sha2::Digest as _;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v2.bin");

        let mut bytes = vec![0u8; 1024 * 1024 + 4096];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        std::fs::write(&path, &bytes).unwrap();
        let got = compute_image_hash_v2(&path).unwrap();

        // Reference definition: sha256 over the complete content,
        // then the hashed byte count mixed in as a little-endian u64.
        let mut hasher = sha2::Sha256::new();
        hasher.update(&bytes);
        hasher.update((bytes.len() as u64).to_le_bytes());
        assert_eq!(got, hex::encode(hasher.finalize()));

        // The length term participates: a content-only digest differs.
        let mut content_only = sha2::Sha256::new();
        content_only.update(&bytes);
        assert_ne!(got, hex::encode(content_only.finalize()));

        // Deterministic across calls and stable for a re-created identical
        // file at a different path (content-only identity).
        assert_eq!(got, compute_image_hash_v2(&path).unwrap());
        let copy = tmp.path().join("v2-copy.bin");
        std::fs::write(&copy, &bytes).unwrap();
        assert_eq!(got, compute_image_hash_v2(&copy).unwrap());
    }

    /// The regression pin: two files sharing their first 1 MiB but
    /// differing in the tail collide under the legacy v1 prefix digest —
    /// asserted EQUAL on purpose — and must differ under v2 full-content
    /// identity, including for a pure truncation.
    #[test]
    fn v2_distinguishes_tail_edits_that_v1_collides_on() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bytes_a = vec![0u8; 1024 * 1024];
        bytes_a.extend_from_slice(&[7u8; 512]);
        let mut bytes_b = bytes_a.clone();
        let last = bytes_b.len() - 1;
        bytes_b[last] = bytes_b[last].wrapping_add(1);
        let a = tmp.path().join("a.bin");
        let b = tmp.path().join("b.bin");
        std::fs::write(&a, &bytes_a).unwrap();
        std::fs::write(&b, &bytes_b).unwrap();

        assert_eq!(
            compute_image_hash_first_1mb(&a).unwrap(),
            compute_image_hash_first_1mb(&b).unwrap(),
            "v1 prefix digest must collide for an identical first MiB (regression pin)"
        );
        assert_ne!(
            compute_image_hash_v2(&a).unwrap(),
            compute_image_hash_v2(&b).unwrap(),
            "v2 full-content digest must distinguish tail edits"
        );

        // Truncation: same visible prefix, one byte shorter -> v2 differs
        // even though the hashed prefix bytes are a strict subset.
        let mut bytes_trunc = bytes_a.clone();
        bytes_trunc.pop();
        let c = tmp.path().join("c.bin");
        std::fs::write(&c, &bytes_trunc).unwrap();
        assert_ne!(
            compute_image_hash_v2(&a).unwrap(),
            compute_image_hash_v2(&c).unwrap()
        );
    }

    /// v2 is content-agnostic bytes-wise: a RAW/DNG-shaped binary blob
    /// (II* TIFF header, thumbnail strip, trailing metadata) hashes fine.
    #[test]
    fn v2_hashes_binary_raw_blob() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("raw.dng");
        let mut bytes = vec![0x49u8, 0x49, 0x2a, 0x00, 0x08, 0x00, 0x00, 0x00];
        bytes.extend(vec![0xa5u8; 700 * 1024]);
        std::fs::write(&path, &bytes).unwrap();
        let h = compute_image_hash_v2(&path).unwrap();
        assert_eq!(h.len(), 64);
        // Any content change (including the tail) changes the digest.
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        std::fs::write(&path, &bytes).unwrap();
        assert_ne!(h, compute_image_hash_v2(&path).unwrap());
    }

    /// The camera-solution fingerprint treats identity as the
    /// (hash_algorithm, content_hash) pair: the same digest
    /// under a different algorithm is a different identity, so the v1 -> v2
    /// migration invalidates stored solutions. Images without a content hash
    /// keep their historical fingerprint bytes (path-based term, no
    /// algorithm).
    #[test]
    fn camera_solution_inputs_hash_is_sensitive_to_hash_algorithm() {
        let mut project = fixture_project(vec![tiny_image(0, "a.jpg"), tiny_image(1, "b.jpg")]);
        project.images[0].image.content_hash = Some("cafe1234".to_string());
        project.images[1].image.content_hash = Some("beef5678".to_string());
        project.images[0].image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
        project.images[1].image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();

        let base = camera_solution_inputs_hash(&project);

        // Same digest strings, v2 algorithm: different identity -> different
        // fingerprint (this is exactly what the migration refresh produces).
        project.images[0].image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
        assert_ne!(
            base,
            camera_solution_inputs_hash(&project),
            "algorithm change must invalidate the fingerprint"
        );

        // Reverting restores the base fingerprint byte-for-byte.
        project.images[0].image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
        assert_eq!(base, camera_solution_inputs_hash(&project));

        // Content-hash-less images: the algorithm field is not part of the
        // fingerprint (path term only), keeping historical bytes stable.
        let mut path_only = project.clone();
        for img in &mut path_only.images {
            img.image.content_hash = None;
            img.image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
        }
        let base_path_only = camera_solution_inputs_hash(&path_only);
        for img in &mut path_only.images {
            img.image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
        }
        assert_eq!(base_path_only, camera_solution_inputs_hash(&path_only));
    }

    #[test]
    fn vignetting_edits_preserve_loaded_camera_solution() {
        let mut project = fixture_project(vec![tiny_image(0, "a.jpg")]);
        let poses = [aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 20.0,
            lens: None,
            ca: None,
            translation: None,
        }];
        let plain = camera_solution_inputs_hash(&project);
        project.optimize = Some(ProjectOptimizeV1 {
            vignetting: "estimate".into(),
            ..Default::default()
        });
        assert_eq!(plain, camera_solution_inputs_hash(&project));
        let mut solution = build_camera_solution(&project, &poses, "fixture", 0.0).unwrap();
        let old_hash =
            camera_solution_inputs_hash_impl(&project, InputsHashRevision::WholeOptimize);
        assert_ne!(plain, old_hash);
        solution.inputs_hash = old_hash;
        project.camera_solution = Some(solution);
        let mut loaded =
            AuraProjectV1::parse_bytes(&serde_json::to_vec(&project).unwrap()).unwrap();
        assert_eq!(loaded.camera_solution.as_ref().unwrap().inputs_hash, plain);
        let optimize = loaded.optimize.as_mut().unwrap();
        optimize.vignetting_terms = 2;
        optimize.vignetting_endlimit = 0.4;
        assert_eq!(camera_solution_inputs_hash(&loaded), plain);
        loaded.optimize.as_mut().unwrap().optimize_distortion = true;
        assert_ne!(camera_solution_inputs_hash(&loaded), plain);
    }

    /// Without lens groups the solve groups the images and starts the focal
    /// search from their metadata; editing it must retire a stored solution,
    /// while solutions saved before that was covered stay usable.
    #[test]
    fn inferred_lens_metadata_is_part_of_the_camera_solution_inputs() {
        type Exif = aurastitch_core::exif::ExifSummary;
        let plain = fixture_project(vec![tiny_image(0, "a.jpg"), tiny_image(1, "b.jpg")]);
        let hash = camera_solution_inputs_hash;
        let old = |p: &AuraProjectV1| {
            camera_solution_inputs_hash_impl(p, InputsHashRevision::NoLensMetadata)
        };
        assert_eq!(hash(&plain), old(&plain), "no metadata, same fingerprint");

        let mut project = plain.clone();
        for image in &mut project.images {
            image.exif = Some(Exif {
                has_exif: true,
                lens_model: Some("Lens A".into()),
                focal_length_mm: Some(24.0),
                fov_horiz_deg_35mm: Some(73.7),
                ..Default::default()
            });
        }
        let edit = |change: fn(&mut Exif)| {
            let mut edited = project.clone();
            change(edited.images[1].exif.as_mut().unwrap());
            edited
        };
        let lens = edit(|e| e.lens_model = Some("Lens B".into()));
        let focal = edit(|e| e.focal_length_mm = Some(50.0));
        let fov = edit(|e| e.fov_horiz_deg_35mm = Some(39.6));
        for edited in [&lens, &focal, &fov] {
            assert_ne!(hash(&project), hash(edited));
        }
        let unrelated = edit(|e| {
            e.lens_model = Some("LENS a".into());
            e.iso = Some(800);
        });
        assert_eq!(hash(&project), hash(&unrelated));

        // One group for all: only the starting focal is read.
        let single = |p: &AuraProjectV1| {
            let mut p = p.clone();
            p.optimize = Some(ProjectOptimizeV1 {
                lens_grouping: "single".into(),
                ..Default::default()
            });
            hash(&p)
        };
        assert_eq!(single(&project), single(&lens));
        assert_eq!(single(&project), single(&focal));
        assert_ne!(single(&project), single(&fov));

        // The project's own groups replace the inferred ones.
        let grouped = |p: &AuraProjectV1| {
            let mut p = p.clone();
            p.lens_groups = aurastitch_core::lens::grouping::infer_lens_groups(
                &[(40, 30); 2],
                &[None, None],
                &Default::default(),
            )
            .0;
            (hash(&p), old(&p))
        };
        assert_eq!(grouped(&project), grouped(&fov));
        assert_eq!(grouped(&project).0, grouped(&project).1);

        // Saving and loading keeps the fingerprint, and a solution that was
        // fresh under the old one is carried over instead of solved again.
        let poses = vec![
            aurastitch_core::types::CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 20.0,
                lens: None,
                ca: None,
                translation: None,
            };
            2
        ];
        let reload = |p: &AuraProjectV1, inputs_hash: String| {
            let mut p = p.clone();
            let mut solution = build_camera_solution(&p, &poses, "fixture", 0.0).unwrap();
            solution.inputs_hash = inputs_hash;
            p.camera_solution = Some(solution);
            let p = AuraProjectV1::parse_bytes(&serde_json::to_vec(&p).unwrap()).unwrap();
            hash(&p) == p.camera_solution.unwrap().inputs_hash
        };
        assert!(reload(&project, hash(&project)));
        assert!(reload(&project, old(&project)));
        assert!(!reload(&fov, hash(&project)), "stale stays stale");
        let mut source_only = project.clone();
        for image in &mut source_only.images {
            image.source_metadata = image.exif.take();
        }
        assert!(reload(&source_only, hash(&source_only)));
    }

    #[test]
    fn record_image_hash_v2_sets_algorithm_discriminator() {
        let mut img = tiny_image(0, "x.jpg");
        img.image.content_hash = Some("legacy".to_string());
        img.image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
        img.image.hash_mtime = Some(123);
        record_image_hash_v2(
            &mut img.image,
            "newdigest".to_string(),
            Some(456),
            Some(4096),
        );
        assert_eq!(img.image.content_hash.as_deref(), Some("newdigest"));
        assert_eq!(img.image.hash_algorithm, HASH_ALGORITHM_FULL_V2);
        assert_eq!(img.image.hash_mtime, Some(456));
        assert_eq!(img.image.hash_size, Some(4096));
        assert!(is_known_image_hash_algorithm(&img.image.hash_algorithm));
        assert!(is_known_image_hash_algorithm(HASH_ALGORITHM_PREFIX_1MB_V1));
        // Derived/synthetic algorithms are not refreshable file identities.
        assert!(!is_known_image_hash_algorithm("synthetic-bracket"));
    }

    /// Policy unit test: a v2 + mtime + size
    /// record matching the file's current stat takes the metadata hint —
    /// no re-hash, identity untouched.
    #[test]
    fn refresh_hint_hit_skips_rehash_when_metadata_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.raw");
        std::fs::write(&path, b"pretend image bytes").unwrap();
        let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
        let h = compute_image_hash_v2(&path).unwrap();
        let mtime = std::fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        record_image_hash_v2(
            &mut project.images[0].image,
            h,
            Some(image_mtime_key(&mtime)),
            Some(std::fs::metadata(&path).unwrap().len()),
        );

        let summary = refresh_image_hash_identities(tmp.path(), &mut project);
        assert_eq!(summary.verified_hint, 1);
        assert_eq!(summary.rehashed_changed, 0);
        assert_eq!(summary.rehashed_same_digest, 0);
        assert_eq!(summary.invalidated, 0);
    }

    /// A recorded size that no longer matches the file forces a full
    /// re-verification even when the mtime still matches (the mtime+size
    /// pair is the policy marker; either mismatch means "verify bytes").
    /// The file here is unchanged, so the re-hash finds the same digest
    /// (rehashed_same_digest, no invalidation).
    #[test]
    fn refresh_size_mismatch_forces_full_reverify() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.raw");
        std::fs::write(&path, b"pretend image bytes").unwrap();
        let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
        let h = compute_image_hash_v2(&path).unwrap();
        let mtime = std::fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        record_image_hash_v2(
            &mut project.images[0].image,
            h.clone(),
            Some(image_mtime_key(&mtime)),
            // Simulate a replacement with a restored mtime and a different
            // size: the recorded size no longer matches the file's stat, so
            // the metadata hint must NOT be taken (the real attack is
            // covered end-to-end in the pipeline tests).
            Some(std::fs::metadata(&path).unwrap().len() + 1),
        );

        let summary = refresh_image_hash_identities(tmp.path(), &mut project);
        assert_eq!(summary.verified_hint, 0);
        assert_eq!(summary.rehashed_same_digest, 1);
        assert_eq!(summary.invalidated, 0);
        assert_eq!(
            project.images[0].image.content_hash.as_deref(),
            Some(h.as_str())
        );
        assert_eq!(
            project.images[0].image.hash_size,
            Some(std::fs::metadata(&path).unwrap().len()),
            "the verified size must be re-recorded"
        );
    }

    /// A v2 digest recorded by the pre-P1 policy (no size metadata) can
    /// never take the hint: it is re-verified once, the size is recorded,
    /// and the NEXT pass is a hint hit (refresh-once).
    #[test]
    fn refresh_reverifies_pre_policy_v2_without_size_once() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.raw");
        std::fs::write(&path, b"pretend image bytes").unwrap();
        let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
        let h = compute_image_hash_v2(&path).unwrap();
        let mtime = std::fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        project.images[0].image.content_hash = Some(h);
        project.images[0].image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
        project.images[0].image.hash_mtime = Some(image_mtime_key(&mtime));
        project.images[0].image.hash_size = None;

        let summary = refresh_image_hash_identities(tmp.path(), &mut project);
        assert_eq!(summary.rehashed_same_digest, 1);
        assert_eq!(
            project.images[0].image.hash_size,
            Some(std::fs::metadata(&path).unwrap().len())
        );
        let summary2 = refresh_image_hash_identities(tmp.path(), &mut project);
        assert_eq!(summary2.verified_hint, 1, "second pass takes the hint");
    }

    /// Safe failure: an unreadable source (directory in place of the file)
    /// must drop the recorded digest, never keep it as if current.
    #[test]
    fn refresh_invalidates_when_verification_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.raw");
        std::fs::write(&path, b"pretend image bytes").unwrap();
        let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
        let h = compute_image_hash_v2(&path).unwrap();
        project.images[0].image.content_hash = Some(h);
        project.images[0].image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();

        // Replace the file with a directory: stat succeeds but the hash
        // read fails (EISDIR).
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();

        let summary = refresh_image_hash_identities(tmp.path(), &mut project);
        assert_eq!(summary.invalidated, 1);
        assert_eq!(project.images[0].image.content_hash, None);
        assert_eq!(project.images[0].image.hash_mtime, None);
        assert_eq!(project.images[0].image.hash_size, None);
    }

    /// Hashless images and derived (synthetic bracket) identities are left
    /// untouched by the refresh.
    #[test]
    fn refresh_skips_hashless_and_derived_identities() {
        let tmp = tempfile::tempdir().unwrap();
        let mut project = fixture_project(vec![tiny_image(0, "a.raw"), tiny_image(1, "b.raw")]);
        project.images[0].image.content_hash = None;
        project.images[1].image.content_hash = Some("bracket:xyz".to_string());
        project.images[1].image.hash_algorithm = "synthetic-bracket".to_string();

        let summary = refresh_image_hash_identities(tmp.path(), &mut project);
        assert_eq!(summary.verified_hint, 0);
        assert_eq!(summary.rehashed_changed, 0);
        assert_eq!(summary.invalidated, 0);
        assert_eq!(project.images[0].image.content_hash, None);
        assert_eq!(
            project.images[1].image.content_hash.as_deref(),
            Some("bracket:xyz")
        );
    }

    #[test]
    fn raw_hdr_motion_rejection_is_opt_in_and_roundtrips() {
        let defaults = PhotometricSettingsV1::default();
        let json = serde_json::to_value(&defaults).unwrap();
        assert!(json.get("hdr_raw_motion_rejection").is_none());
        let decoded: PhotometricSettingsV1 = serde_json::from_value(json).unwrap();
        assert!(!decoded.hdr_raw_motion_rejection);
        let enabled = PhotometricSettingsV1 {
            hdr_raw_motion_rejection: true,
            ..defaults
        };
        let decoded: PhotometricSettingsV1 =
            serde_json::from_str(&serde_json::to_string(&enabled).unwrap()).unwrap();
        assert!(decoded.hdr_raw_motion_rejection);
    }

    #[test]
    fn photometric_feather_radius_roundtrip_preserves_value() {
        let photometric = PhotometricSettingsV1 {
            feather_radius: 8,
            ..Default::default()
        };
        let json = serde_json::to_string(&photometric).unwrap();
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.feather_radius, 8);
    }

    #[test]
    fn photometric_feather_radius_missing_field_deserializes_to_zero() {
        let photometric: PhotometricSettingsV1 =
            serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
        assert_eq!(photometric.feather_radius, 0);
        let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(photometric.feather_radius, 0);
    }

    #[test]
    fn photometric_seam_mincut_band_roundtrip_preserves_value() {
        let photometric = PhotometricSettingsV1 {
            seam_mincut_band: 8,
            ..Default::default()
        };
        let json = serde_json::to_string(&photometric).unwrap();
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.seam_mincut_band, 8);
    }

    #[test]
    fn photometric_seam_mincut_band_missing_field_deserializes_to_zero() {
        let photometric: PhotometricSettingsV1 =
            serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
        assert_eq!(photometric.seam_mincut_band, 0);
        let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(photometric.seam_mincut_band, 0);
    }

    #[test]
    fn photometric_seam_precision_roundtrip_preserves_value() {
        let photometric = PhotometricSettingsV1 {
            seam_precision: -3,
            ..Default::default()
        };
        let json = serde_json::to_string(&photometric).unwrap();
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.seam_precision, -3);
    }

    #[test]
    fn photometric_seam_precision_missing_field_deserializes_to_zero() {
        let photometric: PhotometricSettingsV1 =
            serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
        assert_eq!(photometric.seam_precision, 0);
        let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(photometric.seam_precision, 0);
    }

    #[test]
    fn photometric_seam_init_roundtrip_preserves_value() {
        let photometric = PhotometricSettingsV1 {
            seam_init: aurastitch_core::seam::SeamInit::Watershed,
            ..Default::default()
        };
        let json = serde_json::to_string(&photometric).unwrap();
        assert!(
            json.contains("\"seam_init\":\"watershed\""),
            "unexpected serialization: {json}"
        );
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.seam_init, aurastitch_core::seam::SeamInit::Watershed);
    }

    #[test]
    fn photometric_seam_init_missing_field_deserializes_to_greedy() {
        let photometric: PhotometricSettingsV1 =
            serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
        assert_eq!(
            photometric.seam_init,
            aurastitch_core::seam::SeamInit::Greedy
        );
        let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(
            photometric.seam_init,
            aurastitch_core::seam::SeamInit::Greedy
        );
    }

    #[test]
    fn validate_rejects_positive_seam_precision() {
        // Positive values are
        // meaningless for a negative log2 downscale and are rejected with a
        // clear error.
        let mut p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        p.photometric.seam_precision = 1;
        let err = p.validate_basic().unwrap_err();
        assert!(format!("{err:#}").contains("seam_precision must be <= 0"));
    }

    #[test]
    fn photometric_exposure_fusion_roundtrip_preserves_value() {
        let photometric = PhotometricSettingsV1 {
            exposure_fusion: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&photometric).unwrap();
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert!(back.exposure_fusion);
    }

    #[test]
    fn photometric_exposure_fusion_missing_field_deserializes_to_false() {
        let photometric: PhotometricSettingsV1 =
            serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
        assert!(!photometric.exposure_fusion);
        let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
        assert!(!photometric.exposure_fusion);
    }

    // ---- Epic fusion sigma + algorithm parity ----

    /// (a) Old project JSON without the new fields must round-trip
    /// byte-identically: the fields skip serialization at their defaults,
    /// so previous projects keep their exact serialized shape.
    #[test]
    fn photometric_exposure_fusion_sigma_algorithm_default_roundtrip_is_byte_identical() {
        let legacy_json = r#"{"blend":"multiband","exposure_fusion":true,"feather_radius":0}"#;
        let photometric: PhotometricSettingsV1 = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(
            photometric.exposure_fusion_sigma,
            aurastitch_core::blend::score::WELL_EXPOSED_SIGMA
        );
        assert_eq!(
            photometric.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::Default
        );
        let out = serde_json::to_string(&photometric).unwrap();
        // Byte-identity property: re-serializing a legacy project emits
        // neither new key (skip-at-default), so its serialized shape is
        // exactly what the previous build would have written.
        assert!(!out.contains("exposure_fusion_sigma"));
        assert!(!out.contains("exposure_fusion_algorithm"));
        let back: PhotometricSettingsV1 = serde_json::from_str(&out).unwrap();
        assert_eq!(
            back.exposure_fusion_sigma,
            photometric.exposure_fusion_sigma
        );
        assert_eq!(
            back.exposure_fusion_algorithm,
            photometric.exposure_fusion_algorithm
        );
    }

    /// A custom sigma round-trips (emitted only when != default) and the
    /// algorithm field stays absent at its single default variant.
    #[test]
    fn photometric_exposure_fusion_sigma_custom_roundtrips() {
        let photometric = PhotometricSettingsV1 {
            exposure_fusion_sigma: 0.35,
            ..Default::default()
        };
        let json = serde_json::to_string(&photometric).unwrap();
        assert!(json.contains("exposure_fusion_sigma\":0.35"));
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.exposure_fusion_sigma, 0.35);
    }

    /// Fusion-single (`exposurefusesinglebrackets`): skip-at-default
    /// round trip, validation (requires explicit fusion), and the effective
    /// predicate (inert on bracketed projects).
    #[test]
    fn photometric_exposure_fusion_single_default_is_absent_and_false() {
        let photometric = PhotometricSettingsV1::default();
        assert!(!photometric.exposure_fusion_single);
        let json = serde_json::to_string(&photometric).unwrap();
        assert!(
            !json.contains("exposure_fusion_single"),
            "default must be skipped for byte-identical legacy JSON: {json}"
        );
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert!(!back.exposure_fusion_single);
        // Legacy project JSON without the field loads as false.
        let legacy: PhotometricSettingsV1 =
            serde_json::from_str(r#"{"blend":"multiband","exposure_fusion":true}"#).unwrap();
        assert!(!legacy.exposure_fusion_single);
    }

    #[test]
    fn photometric_exposure_fusion_single_true_roundtrips() {
        let photometric = PhotometricSettingsV1 {
            exposure_fusion: true,
            exposure_fusion_single: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&photometric).unwrap();
        assert!(json.contains("exposure_fusion_single\":true"));
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert!(back.exposure_fusion_single);
    }

    #[test]
    fn exposure_fusion_single_requires_exposure_fusion() {
        let mut project = constraint_test_project();
        project.photometric.exposure_fusion_single = true;
        let err = project.validate_basic().unwrap_err().to_string();
        assert!(
            err.contains("exposure_fusion_single requires photometric.exposure_fusion = true"),
            "unexpected error: {err}"
        );
        // Explicit fusion satisfies the requirement...
        project.photometric.exposure_fusion = true;
        project.validate_basic().unwrap();
        // ...auto-fusion alone does not.
        let mut auto_only = constraint_test_project();
        auto_only.photometric.exposure_fusion_single = true;
        auto_only.photometric.exposure_fusion = false;
        auto_only.photometric.exposure_fusion_auto = true;
        assert!(auto_only.validate_basic().is_err());
    }

    #[test]
    fn fusion_single_effective_is_inert_on_bracketed_projects() {
        let mut project = constraint_test_project();
        project.photometric.exposure_fusion = true;
        project.photometric.exposure_fusion_single = true;
        assert!(project.fusion_single_effective());

        // HDR workflow off: bracket labels are ignored (every image renders
        // as its own single exposure), matching the pipeline grouping.
        let mut brackets = constraint_test_project();
        brackets.photometric.exposure_fusion = true;
        brackets.photometric.exposure_fusion_single = true;
        brackets.photometric.hdr_workflow = aurastitch_core::hdr::HdrWorkflow::None;
        for (i, image) in brackets.images.iter_mut().enumerate() {
            image.bracket_id = Some(format!("set{}", i / 2));
        }
        assert!(brackets.fusion_single_effective());

        // HDR workflow on + two images sharing a bracket set: inert.
        brackets.photometric.hdr_workflow = aurastitch_core::hdr::HdrWorkflow::ExposureFusion;
        assert!(!brackets.fusion_single_effective());

        // Distinct bracket ids per image keep every image its own input.
        for (i, image) in brackets.images.iter_mut().enumerate() {
            image.bracket_id = Some(format!("solo{}", i));
        }
        assert!(brackets.fusion_single_effective());

        // And the flag off is always off.
        brackets.photometric.exposure_fusion_single = false;
        assert!(!brackets.fusion_single_effective());
    }

    /// Algorithm strings validate strictly at deserialize time (serde enum
    /// validation, like `seam_init`): both values parse, unknown strings are
    /// rejected, and `ptgui12` round-trips (emitted only when != default).
    #[test]
    fn photometric_exposure_fusion_algorithm_rejects_unknown_values() {
        let err = serde_json::from_str::<PhotometricSettingsV1>(
            "{\"exposure_fusion_algorithm\":\"ptgui11\"}",
        )
        .unwrap_err();
        assert!(format!("{err}").contains("unknown variant"));
        let ok: PhotometricSettingsV1 =
            serde_json::from_str("{\"exposure_fusion_algorithm\":\"default\"}").unwrap();
        assert_eq!(
            ok.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::Default
        );
        // The compat arm parses and round-trips (skip-at-default keeps
        // default projects' serialized shape unchanged).
        let compat: PhotometricSettingsV1 =
            serde_json::from_str("{\"exposure_fusion_algorithm\":\"ptgui12\"}").unwrap();
        assert_eq!(
            compat.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::ExposureWeighted
        );
        let json = serde_json::to_string(&compat).unwrap();
        assert!(json.contains("exposure_fusion_algorithm\":\"ptgui12"));
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.exposure_fusion_algorithm,
            aurastitch_core::blend::score::FusionAlgorithm::ExposureWeighted
        );
    }

    /// Project-level validation gates sigma to the slider range (0, 1];
    /// zero/overshoot error, the default 0.2 passes.
    #[test]
    fn validate_rejects_out_of_range_exposure_fusion_sigma() {
        let mut p = AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: Vec::new(),
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        p.photometric.exposure_fusion_sigma = 0.0;
        let err = p.validate_basic().unwrap_err();
        assert!(format!("{err:#}").contains("exposure_fusion_sigma must be within"));
        p.photometric.exposure_fusion_sigma = 1.2;
        let err = p.validate_basic().unwrap_err();
        assert!(format!("{err:#}").contains("exposure_fusion_sigma must be within"));
        p.photometric.exposure_fusion_sigma = 0.2;
        assert!(p.validate_basic().is_ok());
    }

    #[test]
    fn default_photometric_settings_keep_seam_solver_opt_in() {
        let settings = PhotometricSettingsV1::default();
        assert_eq!(settings.seam, "off");
        assert_eq!(settings.blend, "multiband");
    }

    #[test]
    fn new_capture_uses_source_white_balance_and_old_json_keeps_its_default() {
        let legacy: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.wb_kelvin, 5500);
        let fresh = PhotometricSettingsV1::for_new_capture();
        assert_eq!(fresh.wb_kelvin, 0);
        let round_trip: PhotometricSettingsV1 =
            serde_json::from_value(serde_json::to_value(&fresh).unwrap()).unwrap();
        assert_eq!(round_trip.wb_kelvin, 0);
        assert_eq!(round_trip.wb_tint, 0.0);
        assert_eq!(
            (
                fresh.seam.as_str(),
                fresh.seam_mode.as_str(),
                fresh.deghost.as_str()
            ),
            ("on", "graphcut", "auto")
        );
        assert_eq!((fresh.seam_precision, fresh.seam_mincut_band), (-1, 8));
        assert_eq!(
            (legacy.seam.as_str(), legacy.deghost.as_str()),
            ("off", "off")
        );
    }

    // ---- metadata output flags ----

    /// Golden migration: an older project file (no `use_source_gps` /
    /// `use_source_orientation` / `resolution_ppi` keys) loads with the new
    /// fields defaulting to `None` — i.e. byte-identical historical behavior.
    #[test]
    fn metadata_output_flags_missing_in_old_project_json_default_to_none() {
        let old_shape: &str = r#"{
            "version": 1,
            "images": [
                {
                    "id": 0,
                    "image": { "path": "boat1.jpg", "hash_algorithm": "sha256-first-1mb" }
                }
            ],
            "metadata": {
                "gps": { "lat_deg": 41.3874, "lon_deg": 2.1686, "alt_m": 18.0 },
                "heading_deg": 128.0,
                "pitch_deg": -1.2,
                "roll_deg": 0.8
            }
        }"#;
        let project: AuraProjectV1 = serde_json::from_str(old_shape).unwrap();
        let meta = &project.metadata;
        assert_eq!(meta.gps.as_ref().unwrap().lat_deg, 41.3874);
        assert_eq!(meta.heading_deg, Some(128.0));
        assert_eq!(meta.pitch_deg, Some(-1.2));
        assert_eq!(meta.roll_deg, Some(0.8));
        assert_eq!(meta.use_source_gps, None);
        assert_eq!(meta.use_source_orientation, None);
        assert_eq!(meta.resolution_ppi, None);
    }

    /// The new flags round-trip through serialization and an explicit `{}`
    /// metadata block keeps everything `None`/default.
    #[test]
    fn metadata_output_flags_roundtrip_and_default() {
        let meta: ProjectMetadataV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(meta, ProjectMetadataV1::default());

        let meta = ProjectMetadataV1 {
            use_source_gps: Some(false),
            use_source_orientation: Some(true),
            resolution_ppi: Some(300.0),
            ..Default::default()
        };
        let json = serde_json::to_string(&meta).unwrap();
        let back: ProjectMetadataV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.use_source_gps, Some(false));
        assert_eq!(back.use_source_orientation, Some(true));
        assert_eq!(back.resolution_ppi, Some(300.0));
    }

    // ---- optimizer per-image exclusions ----

    /// Golden migration: an optimize block written before `excluded_images`
    /// existed loads with `excluded_images: None` — i.e. every image is
    /// optimized, exactly the historical behavior.
    #[test]
    fn optimize_excluded_images_missing_in_old_project_json_default_to_none() {
        let old_shape: &str = r#"{
            "version": 1,
            "images": [],
            "optimize": {
                "optimize_lens": true,
                "fixed_images": [0]
            }
        }"#;
        let project: AuraProjectV1 = serde_json::from_str(old_shape).unwrap();
        let optimize = project.optimize.as_ref().unwrap();
        assert!(optimize.optimize_lens);
        assert_eq!(optimize.fixed_images, vec![0]);
        assert_eq!(optimize.excluded_images, None);
    }

    /// `excluded_images` round-trips, an explicit `None` stays `None`, and —
    /// critically for on-disk byte stability — `None` is skipped when
    /// serializing so untouched projects keep their previous bytes.
    #[test]
    fn optimize_excluded_images_roundtrip_and_none_is_skipped() {
        let optimize: ProjectOptimizeV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(optimize.excluded_images, None);

        let mut optimize = ProjectOptimizeV1::default();
        let without = serde_json::to_string(&optimize).unwrap();
        assert!(!without.contains("excluded_images"));

        optimize.excluded_images = Some(vec![1, 4]);
        let json = serde_json::to_string(&optimize).unwrap();
        assert!(json.contains("excluded_images"));
        let back: ProjectOptimizeV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.excluded_images, Some(vec![1, 4]));
    }

    /// Photometric exclusions (08b) round-trip the same way: `None` is the
    /// migration default, stays `None`, and is skipped when serializing so
    /// untouched projects keep their previous bytes.
    #[test]
    fn photometric_excluded_images_roundtrip_and_none_is_skipped() {
        let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(photometric.excluded_images, None);

        let mut photometric = PhotometricSettingsV1::default();
        let without = serde_json::to_string(&photometric).unwrap();
        assert!(!without.contains("excluded_images"));

        photometric.excluded_images = Some(vec![2, 5]);
        let json = serde_json::to_string(&photometric).unwrap();
        assert!(json.contains("excluded_images"));
        let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(back.excluded_images, Some(vec![2, 5]));
    }

    // ---- optimizer parity ----

    /// `level_second_pass` defaults to false and is skipped when serializing
    /// so legacy optimize blocks round-trip byte-identically.
    #[test]
    fn optimize_level_second_pass_default_false_and_skipped() {
        let mut optimize: ProjectOptimizeV1 = serde_json::from_str("{}").unwrap();
        assert!(!optimize.level_second_pass);

        let without = serde_json::to_string(&optimize).unwrap();
        assert!(!without.contains("level_second_pass"));

        optimize.level_second_pass = true;
        let json = serde_json::to_string(&optimize).unwrap();
        assert!(json.contains("level_second_pass"));
        let back: ProjectOptimizeV1 = serde_json::from_str(&json).unwrap();
        assert!(back.level_second_pass);
    }

    /// `viewpoint_modes` defaults to `None` (every image Optimize), is
    /// skipped when serializing, and round-trips with its enum values.
    #[test]
    fn optimize_viewpoint_modes_roundtrip_and_none_is_skipped() {
        use aurastitch_core::observations::schema::ImageViewpointMode;
        let mut optimize: ProjectOptimizeV1 = serde_json::from_str("{}").unwrap();
        assert_eq!(optimize.viewpoint_modes, None);

        let without = serde_json::to_string(&optimize).unwrap();
        assert!(!without.contains("viewpoint_modes"));

        optimize.viewpoint_modes = Some(BTreeMap::from([
            (1, ImageViewpointMode::Reset),
            (2, ImageViewpointMode::Keep),
        ]));
        let json = serde_json::to_string(&optimize).unwrap();
        assert!(json.contains("viewpoint_modes"));
        assert!(json.contains("\"reset\""));
        assert!(json.contains("\"keep\""));
        let back: ProjectOptimizeV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.viewpoint_modes,
            Some(BTreeMap::from([
                (1, ImageViewpointMode::Reset),
                (2, ImageViewpointMode::Keep),
            ]))
        );
    }

    /// The per-image viewpoint modes validate their image-id keys.
    #[test]
    fn validate_rejects_unknown_viewpoint_mode_image() {
        let mut project = constraint_test_project();
        let mut optimize = project.optimize.take().unwrap_or_default();
        optimize.viewpoint_modes = Some(BTreeMap::from([(
            99,
            aurastitch_core::observations::schema::ImageViewpointMode::Reset,
        )]));
        project.optimize = Some(optimize);
        let err = project.validate_basic().unwrap_err();
        assert!(err
            .to_string()
            .contains("viewpoint_modes references unknown image id 99"));

        let mut optimize = project.optimize.take().unwrap_or_default();
        optimize.viewpoint_modes = Some(BTreeMap::from([(
            0,
            aurastitch_core::observations::schema::ImageViewpointMode::Keep,
        )]));
        project.optimize = Some(optimize);
        project.validate_basic().expect("in-range key is valid");
    }

    /// The persisted-solution inputs hash covers `level_second_pass` (the
    /// flag itself changes the serialized optimize block); while the flag is
    /// on, the straighten constraints it levels from are hashed too — and
    /// while it is off they keep the historical hash bytes.
    #[test]
    fn camera_solution_inputs_hash_covers_level_second_pass_inputs() {
        let base = constraint_test_project();
        let mut plain = base.clone();
        plain.optimize = Some(ProjectOptimizeV1::default());
        let mut leveled = plain.clone();
        leveled.optimize.as_mut().unwrap().level_second_pass = true;
        assert_ne!(
            camera_solution_inputs_hash(&plain),
            camera_solution_inputs_hash(&leveled),
            "enabling the flag must invalidate stored solutions"
        );

        // Flag on: constraints participate in the hash.
        let mut with_constraints = leveled.clone();
        with_constraints.straighten_constraints = Some(vec![
            aurastitch_core::types::StraightenConstraint::VerticalLine {
                image_idx: 0,
                point_a: [1.0, 2.0],
                point_b: [3.0, 4.0],
            },
        ]);
        assert_ne!(
            camera_solution_inputs_hash(&leveled),
            camera_solution_inputs_hash(&with_constraints),
            "constraint edits must invalidate stored solutions while the flag is on"
        );

        // Flag off: constraints keep the historical hash (render-time
        // straightening only).
        let mut plain_with_constraints = plain.clone();
        plain_with_constraints.straighten_constraints =
            with_constraints.straighten_constraints.clone();
        assert_eq!(
            camera_solution_inputs_hash(&plain),
            camera_solution_inputs_hash(&plain_with_constraints),
            "flag-off projects must keep their historical hash bytes"
        );
    }

    #[test]
    fn image_line_leveling_is_opt_in_and_invalidates_only_relevant_solutions() {
        let base = constraint_test_project();
        let old_json = serde_json::to_string(&base.metadata_placement).unwrap();
        assert!(!old_json.contains("level_from_lines"));
        let old_settings: MetadataPlacementSettingsV1 = serde_json::from_str(&old_json).unwrap();
        assert!(!old_settings.level_from_lines);

        let mut opted_in = base.clone();
        opted_in.metadata_placement.level_from_lines = true;
        let opted_in_hash = camera_solution_inputs_hash(&opted_in);
        assert_ne!(camera_solution_inputs_hash(&base), opted_in_hash);
        opted_in.straighten_constraints = Some(vec![
            aurastitch_core::types::StraightenConstraint::VerticalLine {
                image_idx: 0,
                point_a: [1.0, 2.0],
                point_b: [1.0, 4.0],
            },
        ]);
        assert_ne!(camera_solution_inputs_hash(&opted_in), opted_in_hash);
        opted_in.metadata_placement.level_from_lines = false;
        assert_eq!(
            camera_solution_inputs_hash(&base),
            camera_solution_inputs_hash(&opted_in)
        );
    }
    // ---
    // Seam constraints (ADR-0032)

    fn constraint_test_project() -> AuraProjectV1 {
        AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: BTreeMap::new(),
            image_response_curves: BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: None,
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        }
    }

    /// Schema roundtrip + golden-JSON byte identity: constraint-free projects
    /// must not carry the field at all, and a constrained project survives
    /// save/load unchanged.
    #[test]
    fn seam_constraints_roundtrip_and_absent_field_is_omitted() {
        let project = constraint_test_project();
        let json = serde_json::to_string_pretty(&project).unwrap();
        assert!(
            !json.contains("seam_constraints"),
            "constraint-free projects must omit the field: {json}"
        );
        // And the deserialized project is byte-identical on re-serialization.
        let back: AuraProjectV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(
            serde_json::to_string_pretty(&back).unwrap(),
            json,
            "roundtrip must be byte-stable"
        );

        // Constrained project: serializes, reloads, keeps the layer ref.
        let dir = tempfile::tempdir().unwrap();
        let raster = SeamConstraintRasterV1 {
            canvas_width: 8,
            canvas_height: 4,
            pins: {
                let mut p = vec![0u16; 32];
                p[8 + 3] = 2; // canvas (3,1) pinned to image 1
                p
            },
        };
        let sc = write_seam_constraint_asset_png(dir.path(), &raster).unwrap();
        let mut constrained = constraint_test_project();
        constrained.seam_constraints = Some(sc);
        let cjson = serde_json::to_string_pretty(&constrained).unwrap();
        assert!(cjson.contains("seam_constraints"));
        let cback: AuraProjectV1 = serde_json::from_str(&cjson).unwrap();
        assert_eq!(cback.seam_constraints, constrained.seam_constraints);
        assert!(cjson.contains("canvas_width"));
    }

    #[test]
    fn seam_constraint_sidecar_roundtrip_and_hash_gate() {
        let dir = tempfile::tempdir().unwrap();
        let raster = SeamConstraintRasterV1 {
            canvas_width: 6,
            canvas_height: 3,
            pins: {
                let mut p = vec![0u16; 18];
                p[2 * 6 + 5] = 65535; // max pin code survives the u16 encode
                p[0] = 1;
                p
            },
        };
        let sc = write_seam_constraint_asset_png(dir.path(), &raster).unwrap();
        // Content-addressed name under assets/.
        assert!(
            sc.layer
                .path
                .to_string_lossy()
                .starts_with("assets/seam_constraints_"),
            "{}",
            sc.layer.path.display()
        );
        assert!(dir.path().join(&sc.layer.path).is_file());

        let back = read_seam_constraint_asset_png(dir.path(), &sc).unwrap();
        assert_eq!(back, raster);

        // Corrupt-file gate: rewrite different content under the original
        // ref — the content-hash check must reject it loudly.
        let abs = dir.path().join(&sc.layer.path);
        let mut img = image::RgbImage::new(6, 3);
        for y in 0..3 {
            for x in 0..6 {
                img.put_pixel(x, y, image::Rgb([9, 0, 0]));
            }
        }
        img.save(&abs).unwrap();
        assert!(read_seam_constraint_asset_png(dir.path(), &sc).is_err());
    }

    #[test]
    fn load_seam_constraints_field_maps_canvas_to_output() {
        let dir = tempfile::tempdir().unwrap();
        // Authored 4x2 canvas: (1,0) pinned to image 0, (3,1) pinned to 1.
        let raster = SeamConstraintRasterV1 {
            canvas_width: 4,
            canvas_height: 2,
            pins: {
                let mut p = vec![0u16; 8];
                p[1] = 1; // authored (1,0) → image 0
                p[4 + 3] = 2; // authored (3,1) → image 1
                p
            },
        };
        let sc = write_seam_constraint_asset_png(dir.path(), &raster).unwrap();

        let mut project = constraint_test_project();
        project.seam_constraints = Some(sc);
        // Current base canvas 8x4 (2x the authored canvas), no crop.
        project.editor.output_width = 8;
        project.editor.output_height = 4;
        project.editor.crop_rect = None;

        let field = load_seam_constraints_field(dir.path(), &project, 8, 4)
            .unwrap()
            .expect("field materialized");
        assert_eq!((field.width, field.height), (8, 4));
        // Authored (1,0) covers base canvas (2..4, 0..2) by nearest scaling.
        assert_eq!(field.pins[2], 1);
        assert_eq!(field.pins[3], 1);
        assert_eq!(field.pins[0], 0);
        assert_eq!(field.pins[1], 0);
        // (3,1) authored → base canvas (6..8, 2..4) by nearest scaling.
        assert_eq!(field.pins[2 * 8 + 6], 2);
        assert_eq!(field.pins[3 * 8 + 7], 2);
        assert_eq!(field.pins[2 * 8 + 5], 0);

        // Crop window: cropping to x 2..8, y 0..4 makes output (0,0) = base
        // (2,0), which nearest-maps to authored (1,0) = pin 1; output pixel
        // (4,2) is base (6,2) = authored (3,1) = pin 2; output (5,3) is base
        // (7,3) = authored (3,1) as well.
        project.editor.crop_rect = Some(aurastitch_core::panorama::CropRect {
            x: 2,
            y: 0,
            width: 6,
            height: 4,
        });
        let cropped = load_seam_constraints_field(dir.path(), &project, 6, 4)
            .unwrap()
            .expect("cropped field");
        assert_eq!(
            cropped.pins[0], 1,
            "output (0,0) -> base (2,0) -> authored (1,0)"
        );
        assert_eq!(
            cropped.pins[2 * 6 + 4],
            2,
            "output (4,2) -> base (6,2) -> authored (3,1)"
        );
        assert_eq!(
            cropped.pins[3 * 6 + 5],
            2,
            "output (5,3) -> base (7,3) -> authored (3,1)"
        );
    }

    #[test]
    fn load_seam_constraints_missing_sidecar_is_clean_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = constraint_test_project();
        project.seam_constraints = Some(SeamConstraintsV1 {
            canvas_width: 4,
            canvas_height: 2,
            layer: SeamConstraintLayerRefV1 {
                path: PathBuf::from("assets/seam_constraints_missing.png"),
                content_hash: Some("deadbeef".to_string()),
                width: Some(4),
                height: Some(2),
            },
        });
        let field = load_seam_constraints_field(dir.path(), &project, 4, 2).unwrap();
        assert!(
            field.is_none(),
            "a missing sidecar drops constraints cleanly"
        );
    }

    /// E2 stroke semantics: a canvas-size change rescales the authored raster
    /// proportionally (deterministic nearest-neighbor), and the resampled
    /// raster re-encodes through the sidecar roundtrip.
    #[test]
    fn resample_seam_constraint_raster_scales_proportionally() {
        // 2x2 authored: bottom-right pixel pinned to image 0.
        let raster = SeamConstraintRasterV1 {
            canvas_width: 2,
            canvas_height: 2,
            pins: vec![0, 0, 0, 1],
        };
        // Identity at equal dims.
        assert_eq!(
            resample_seam_constraint_raster(&raster, 2, 2),
            raster,
            "same dims must be the identity"
        );
        // Upscale 2x: the pin covers the bottom-right quadrant.
        let up = resample_seam_constraint_raster(&raster, 4, 4);
        assert_eq!(up.canvas_width, 4);
        assert_eq!(up.canvas_height, 4);
        assert_eq!(
            up.pins,
            vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1]
        );
        // Downscale back to the authored size: byte-identical pin codes.
        let down = resample_seam_constraint_raster(&up, 2, 2);
        assert_eq!(down, raster);

        // Degenerate inputs produce an all-free raster at the new size.
        let empty = resample_seam_constraint_raster(
            &SeamConstraintRasterV1 {
                canvas_width: 0,
                canvas_height: 0,
                pins: Vec::new(),
            },
            3,
            3,
        );
        assert_eq!(empty.pins, vec![0u16; 9]);
    }

    /// A saved camera solution must still match its project after a save and
    /// reload. Control-point coordinates are arbitrary f64 sub-pixel values;
    /// without serde_json's `float_roundtrip` feature some of them reload one
    /// ulp off, the inputs hash changes and every export silently re-solves
    /// (seen on the 14-DNG Slovenia set: align's framing, a different solve's
    /// cameras).
    #[test]
    fn camera_solution_inputs_hash_survives_a_json_round_trip() {
        let mut project = constraint_test_project();
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 11) as f64 / (1u64 << 53) as f64 * 4000.0
        };
        let points = (0..5000)
            .map(|_| aurastitch_core::control_points::ControlPoint {
                id: None,
                image_i: 0,
                image_j: 1,
                point_i: [next(), next()],
                point_j: [next(), next()],
                enabled: None,
                weight: None,
            })
            .collect();
        project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 { version: 1, points },
        ));
        let before = camera_solution_inputs_hash(&project);
        let json = serde_json::to_string_pretty(&project).unwrap();
        let reloaded: AuraProjectV1 = serde_json::from_str(&json).unwrap();
        assert_eq!(camera_solution_inputs_hash(&reloaded), before);
    }
}

#[cfg(test)]
mod output_exif_tests {
    fn project(images: serde_json::Value, metadata: serde_json::Value) -> crate::AuraProjectV1 {
        let json = serde_json::json!({
            "version": 1,
            "images": images,
            "editor": serde_json::to_value(aurastitch_core::panorama::EditorState {
                output_width: 4,
                output_height: 2,
                ..Default::default()
            })
            .unwrap(),
            "metadata": metadata,
        });
        crate::AuraProjectV1::parse_bytes(json.to_string().as_bytes()).unwrap()
    }

    fn image(id: u32, exif: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "id": id, "image": { "path": format!("{id}.jpg") }, "exif": exif })
    }

    #[test]
    fn output_exif_copies_the_first_source_with_exif() {
        let images = serde_json::json!([
            image(0, serde_json::Value::Null),
            image(
                1,
                serde_json::json!({
                    "has_exif": true, "make_name": "Canon", "model_name": "Canon EOS 40D",
                    "f_number": 10.0, "iso": 100, "capture_time": "2011-04-22T06:58:14"
                })
            ),
            image(
                2,
                serde_json::json!({ "has_exif": true, "make_name": "Other" })
            ),
        ]);
        let gps = serde_json::json!({ "gps": { "lat_deg": 46.0, "lon_deg": 13.5 } });
        let e = project(images.clone(), gps.clone()).output_exif().unwrap();
        assert_eq!(e.make.as_deref(), Some("Canon"));
        assert_eq!(e.model.as_deref(), Some("Canon EOS 40D"));
        assert_eq!(e.date_time_original.as_deref(), Some("2011:04:22 06:58:14"));
        assert_eq!((e.f_number, e.iso), (Some(10.0), Some(100)));
        assert_eq!(e.gps.as_ref().map(|g| g.lat_deg), Some(46.0));

        let mut no_gps = gps.clone();
        no_gps["use_source_gps"] = serde_json::json!(false);
        assert!(project(images.clone(), no_gps)
            .output_exif()
            .unwrap()
            .gps
            .is_none());

        let mut off = gps;
        off["copy_source_exif"] = serde_json::json!(false);
        assert!(project(images, off).output_exif().is_none());

        let bare = serde_json::json!([image(0, serde_json::Value::Null)]);
        assert!(project(bare, serde_json::json!({})).output_exif().is_none());
    }
}
