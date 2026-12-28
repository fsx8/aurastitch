//! Exposure, white balance, vignetting, seam, blend, deghost and hole-fill settings.

use serde::{Deserialize, Serialize};

use crate::AuraProjectV1;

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
    /// Bend the two frames of a seam toward each other where near and far
    /// objects leave a step (`aurastitch_core::render::seam_align`).
    /// Default `false` = absent = older projects render as before; new
    /// projects switch it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seam_align: bool,
    /// Take up brightness and color differences between the two frames of a
    /// seam with gains that fade out slowly
    /// (`aurastitch_core::render::seam_level`). Default `false` = absent =
    /// older projects render as before; new projects switch it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seam_level: bool,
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

fn default_saturation_threshold() -> f64 {
    0.999
}

fn default_photometric_response() -> String {
    "srgb".to_string()
}

impl PhotometricSettingsV1 {
    /// Defaults for a new capture. Keep the legacy serde defaults separate
    /// so opening an existing project preserves its authored color.
    /// Settings for a project created from new captures, shared by every
    /// entry point (desktop session, CLI `align`/`stitch`, SDK, engine): the
    /// source white balance, optimum seams (graphcut at half
    /// resolution with an 8 px min-cut refine, frames aligned along them)
    /// and automatic deghosting.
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
            seam_align: true,
            seam_level: true,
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
            seam_align: false,
            seam_level: false,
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

impl AuraProjectV1 {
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
}
