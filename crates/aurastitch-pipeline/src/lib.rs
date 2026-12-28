use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use anyhow::Context as _;
use aurastitch_cache::{CacheKey, CacheStore};
use aurastitch_core::{
    bundle_adjuster::BundleAdjuster as _,
    photometric::exposure::{
        CpuExposureCompensator, ExposureCompStrength, ExposureCompensator as _, ExposureContext,
        ExposureMode, ExposureResult,
    },
    photometric::white_balance::apply_white_balance_to_gains,
    render::{
        plan_memory_budget, InMemoryTiledOutput, MaskImage, MemmapTiledOutput,
        MemoryBudgetDecision, MemoryBudgetRequest, RenderPixelLayout, TiledOutput,
        TiledOutputRgb16, TiledOutputRgbF32,
    },
    seam::{SeamContext, SeamMap},
};
use aurastitch_diagnostics as diag;
use aurastitch_metrics::now_rfc3339_utc;
use image::GenericImageView as _;
use serde::{Deserialize, Serialize};

pub mod blend_planes;
mod bracket_alignment;
mod capture_passes;
pub mod preflight;
pub mod render_checkpoint;
mod render_pipeline;
pub mod sequence;
pub mod support_bundle;

mod alignment_stage;
mod cache_keys;
mod final_render;
mod inputs;
mod photometric_stage;
mod preview;
pub use alignment_stage::*;
use cache_keys::*;
use final_render::*;
pub use inputs::*;
use photometric_stage::*;

pub(crate) fn wrap_stage_error(stage: &'static str, e: anyhow::Error) -> anyhow::Error {
    let info = diag::diagnose_anyhow(&e, Some(stage));
    anyhow::Error::new(diag::DiagnosticError::new(info).with_source(e))
}

const OBS_SCHEMA_V2: &str = "observations:v2";
const BA_V2: &str = "ba:v2";
/// Solver world-frame convention tag baked into BA cache keys and stored
/// solutions. "y-up" = solved rotations live in a right-handed world
/// with +y up (the render canvas convention). Pre-fix entries (implicitly
/// "root-camera y-down") render vertically flipped and must never be reused.
/// "-pinned" = solves with pinned images stay in the frame of those images,
/// and viewpoint-corrected ones score camera positions on both sides of a
/// match.
const BA_SOLVER_FRAME: &str = "y-up-2026-12-pinned";
// v6 lets the automatic developed capture solve use a representative source
// exposure when the first image would make the panorama materially darker.
// v7: cell-centered, area-averaged samples, ADR-0054 (also vignetting v8, response_fit v5).
const EXPOSURE_V2: &str = "exposure:v7";
// response_fit:v3 — the sparse normal-equation
// solver changed the accumulation arithmetic (fit values shift at
// accumulation-reordering scale), so pre-v3 cached fits are rejected and
// recomputed once. (The v1→v2 history: v2 reseeded the fit from
// pre-WB exposure-only gains.) Translated-camera sampling additionally
// invalidates per project via the `translated_sampling` key field.
// v4: pixel-space residuals (the log-space objective
// collapsed equal-exposure fits into a flat curve) + forward-response
// output bake; pre-v4 fits are rejected and recomputed once.
const RESPONSE_FIT_V1: &str = "response_fit:v5";
// Coarse labels are repaired against full-resolution donor coverage.
// v5: the binary envelope gained an 8-byte magic + version header, so
// pre-magic cached maps fail decode (and would decode arbitrary
// same-length bytes under the dims-only layout); the version bump
// invalidates them cleanly instead of relying on decode failure.
// v6 corrects an incomplete residual search in graph-cut refinement.
// v7: every stage that applies gains keeps clipped white white (`photometric/clip.rs`);
// so do deghost, flow, localwarp, tile and preview versions of the same date.
// v8: the min-cut refine sees what one frame alone shows, counts the seam at
// the rim of its band, and starts with a coarse pass.
// v9: the min-cut refine compares color, not only luma.
const SEAM_V2: &str = "seam:v9";
// Cached meshes now carry the safety attenuation applied during fitting.
const LOCALWARP_MESH_V1: &str = "localwarp:mesh-v3";
// v7: DNG OpcodeList2 GainMaps (phone lens shading) applied at decode.
// v8: in-house DNG decoder (rawloader removed for DNG): byte-identical on
// the corpus, but spec-correct where rawloader was not (big-endian and
// packed uncompressed samples, every strip, lossless JPEG predictors 2-7
// and tiles) and EXIF illuminant codes 1-16 keep the DNG camera profile.
const RAW_COLOR_DECODE_VERSION: &str = "raw-color-v8";
const RASTER_COLOR_DECODE_VERSION: &str = "raster-icc-v1";
/// Compatibility token for resumable tiles, including the capture highlight correction.
pub const RENDER_TILE_COMPATIBILITY: &str = "render-tiles:alpha-fill-deghost-v79";
const FLOW_BLOCK_V1: &str = "flow:block-v2";
// The version also enters seam keys. v3 samples bias in the seam solver's grid.
const DEGHOST_V1: &str = "deghost:v4";
// v4: rejected motion regions are split and retried with their full margin.
// v7: views with a clipped channel have no hue.
const DEGHOST_AUTO_V1: &str = "deghost:coherent-v7";
const DEGHOST_AUTO_PASSES_V1: &str = "deghost:capture-passes-v17";
const DEGHOST_RECTILINEAR_PASSES: &str = "deghost:rectilinear-capture-passes-v12";
const DEGHOST_ROTATED_CYLINDER: &str = "deghost:upright-cylinder-v7";
const RENDER_PREVIEW_V1: &str = "render:preview-v58";
// v6: area-averaged correspondences, joint per-image offsets, two-clamp
// validation, developed inputs fitted automatically (ADR-0041). v7: three
// frames suffice; over-cap curves are scaled to one stop, not dropped.
const VIGNETTING_V3: &str = "vignetting:v8";
const CA_V1: &str = "ca:v1";
const SEMANTIC_MASKS_V1: &str = "semantic_masks:v1";

/// Distinctive tail of the rotation-only-solve run warning (pushed by the
/// align flow's bundle_adjust stage when a Panorama-mode solve lands above
/// 5px mean reprojection). The desktop shell keys its dismissible
/// PlanarMosaic suggestion banner off this marker so the UI suggestion and
/// the pipeline warning can never drift apart.
pub const PLANAR_SUGGESTION_WARNING_MARKER: &str = "switch the project to PlanarMosaic mode";

pub type FinalRenderResult = (
    aurastitch_core::metrics::StitchMetrics,
    Vec<aurastitch_core::types::CameraPose>,
    Option<ExposureResult>,
    Option<SeamMap>,
    PipelineRunStats,
    aurastitch_metrics::RunReport,
);

/// Stereo final render result: (left, right).
pub type StereoFinalRenderResult = (FinalRenderResult, FinalRenderResult);

trait StereoFinalRenderWriter {
    // (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        editor: &aurastitch_core::panorama::EditorState,
        masks: &BTreeMap<u32, MaskImage>,
        params: &aurastitch_core::final_render_quality::QualityRenderParams,
        exposure: Option<&ExposureResult>,
        seam: Option<&SeamMap>,
        vignetting: Option<&aurastitch_core::photometric::vignetting::VignettingResult>,
    ) -> Result<(), aurastitch_core::Error>;

    fn take_diagnostics(
        &mut self,
    ) -> Option<aurastitch_core::final_render_quality::QualityRenderDiagnostics> {
        None
    }
}

struct StereoRgba8Writer<'a> {
    out: &'a mut dyn TiledOutput,
    diag: aurastitch_core::final_render_quality::QualityRenderDiagnostics,
}

impl<'a> StereoRgba8Writer<'a> {
    fn new(out: &'a mut dyn TiledOutput) -> Self {
        Self {
            out,
            diag: aurastitch_core::final_render_quality::QualityRenderDiagnostics::default(),
        }
    }
}

impl StereoFinalRenderWriter for StereoRgba8Writer<'_> {
    fn render(
        &mut self,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        editor: &aurastitch_core::panorama::EditorState,
        masks: &BTreeMap<u32, MaskImage>,
        params: &aurastitch_core::final_render_quality::QualityRenderParams,
        exposure: Option<&ExposureResult>,
        seam: Option<&SeamMap>,
        vignetting: Option<&aurastitch_core::photometric::vignetting::VignettingResult>,
    ) -> Result<(), aurastitch_core::Error> {
        aurastitch_core::final_render_quality::render_quality_to_output_with_diagnostics(
            images,
            cameras,
            editor,
            masks,
            params,
            self.out,
            exposure,
            seam,
            vignetting,
            &mut self.diag,
            // Stereo/16-bit writer path keeps stage-level progress for now.
            None,
        )
    }

    fn take_diagnostics(
        &mut self,
    ) -> Option<aurastitch_core::final_render_quality::QualityRenderDiagnostics> {
        Some(std::mem::take(&mut self.diag))
    }
}

struct StereoRgb16Writer<'a> {
    out: &'a mut dyn aurastitch_core::render::TiledOutputRgb16,
}

impl StereoFinalRenderWriter for StereoRgb16Writer<'_> {
    fn render(
        &mut self,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        editor: &aurastitch_core::panorama::EditorState,
        masks: &BTreeMap<u32, MaskImage>,
        params: &aurastitch_core::final_render_quality::QualityRenderParams,
        exposure: Option<&ExposureResult>,
        seam: Option<&SeamMap>,
        vignetting: Option<&aurastitch_core::photometric::vignetting::VignettingResult>,
    ) -> Result<(), aurastitch_core::Error> {
        aurastitch_core::final_render_quality::render_quality_to_output_rgb16(
            images, cameras, editor, masks, params, self.out, exposure, seam, vignetting,
        )
    }
}

struct StereoRgbF32Writer<'a> {
    out: &'a mut dyn aurastitch_core::render::TiledOutputRgbF32,
}

impl StereoFinalRenderWriter for StereoRgbF32Writer<'_> {
    fn render(
        &mut self,
        images: &[image::DynamicImage],
        cameras: &[aurastitch_core::types::CameraPose],
        editor: &aurastitch_core::panorama::EditorState,
        masks: &BTreeMap<u32, MaskImage>,
        params: &aurastitch_core::final_render_quality::QualityRenderParams,
        exposure: Option<&ExposureResult>,
        seam: Option<&SeamMap>,
        vignetting: Option<&aurastitch_core::photometric::vignetting::VignettingResult>,
    ) -> Result<(), aurastitch_core::Error> {
        aurastitch_core::final_render_quality::render_quality_to_output_rgb_f32(
            images, cameras, editor, masks, params, self.out, exposure, seam, vignetting,
        )
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PipelineRunStats {
    pub computed: BTreeMap<String, u64>,
    pub reused: BTreeMap<String, u64>,

    #[serde(default)]
    pub plugin_runs: Vec<aurastitch_metrics::PluginRunRecordV1>,

    /// Per-image retained local deformation after the safety check, when used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub localwarp_retained: Vec<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedLocalWarp {
    meshes: Vec<aurastitch_core::localwarp::MeshWarp>,
    retained: Vec<f64>,
}

impl PipelineRunStats {
    fn inc(map: &mut BTreeMap<String, u64>, k: &str) {
        *map.entry(k.to_string()).or_insert(0) += 1;
    }
    fn computed(&mut self, k: &str) {
        Self::inc(&mut self.computed, k);
    }
    fn reused(&mut self, k: &str) {
        Self::inc(&mut self.reused, k);
    }
}

#[derive(Debug)]
pub struct Pipeline {
    pub cache: CacheStore,
    pub plugins: aurastitch_plugins::PluginRegistry,
    gpu_enabled: bool,
    gpu_device_id: Option<String>,
    gpu_vram_budget_bytes: Option<u64>,
    metrics_enabled: bool,
    omit_generated_render_tracks: bool,
    memory_budget_bytes: Option<u64>,
    preview_render_tile_size: u32,
    /// Explicit final-render tile edge; `None` picks one per output size
    /// ([`aurastitch_core::final_render_quality::final_render_tile_size_for`]).
    final_render_tile_size: Option<u32>,
    // Small, process-local registration results; never retain decoded images.
    bracket_transforms:
        std::sync::Mutex<BTreeMap<Vec<u8>, Vec<aurastitch_core::hdr::BracketTransform>>>,
}

fn diff_map(
    after: &BTreeMap<String, u64>,
    before: &BTreeMap<String, u64>,
) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for (k, av) in after {
        let bv = before.get(k).copied().unwrap_or(0);
        if *av >= bv {
            let d = av - bv;
            if d > 0 {
                out.insert(k.clone(), d);
            }
        } else {
            // Shouldn't happen, but keep deterministic.
            out.insert(k.clone(), *av);
        }
    }
    out
}

fn cache_hit_rates(
    hits: &BTreeMap<String, u64>,
    misses: &BTreeMap<String, u64>,
) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    let mut keys: Vec<String> = hits.keys().chain(misses.keys()).cloned().collect();
    keys.sort();
    keys.dedup();
    for ns in keys {
        let h = hits.get(&ns).copied().unwrap_or(0);
        let m = misses.get(&ns).copied().unwrap_or(0);
        let total = h.saturating_add(m);
        let rate = if total == 0 {
            0.0
        } else {
            h as f64 / total as f64
        };
        out.insert(ns, rate);
    }
    out
}

pub(crate) fn estimate_memory_bytes(
    images: &[image::DynamicImage],
    output_size: (u32, u32),
) -> aurastitch_metrics::MemoryEstimateBytes {
    let decoded_inputs = images.iter().fold(0u64, |acc, img| {
        let px = (img.width() as u64).saturating_mul(img.height() as u64);
        acc.saturating_add(px.saturating_mul(4))
    });
    let output_buffers = (output_size.0 as u64)
        .saturating_mul(output_size.1 as u64)
        .saturating_mul(4)
        .saturating_mul(2);
    aurastitch_metrics::MemoryEstimateBytes {
        decoded_inputs,
        output_buffers,
        estimated_peak_working_set: decoded_inputs.saturating_add(output_buffers),
    }
}

pub(crate) fn planar_stub_metrics(
    project: &aurastitch_project::AuraProjectV1,
) -> aurastitch_core::metrics::StitchMetrics {
    aurastitch_core::metrics::StitchMetrics {
        backend: "planar-mosaic".to_string(),
        detector: project
            .stitch_params
            .as_ref()
            .map(|p| {
                aurastitch_core::alignment::features::detector_metrics_label(
                    p.feature_detector.as_str(),
                )
            })
            .unwrap_or_else(|| "akaze".to_string()),
        projection: "planar".to_string(),
        input_images: project.images.len(),
        warnings: Vec::new(),
        lens: Vec::new(),
        exif: project.images.iter().map(|img| img.exif.clone()).collect(),
        reprojection: aurastitch_core::metrics::ReprojectionStats {
            mean_px: 0.0,
            median_px: 0.0,
            points: 0,
        },
        tracks: None,
        optimizer_report: None,
        timings: aurastitch_core::metrics::StitchTimings {
            exif_ms: 0,
            decode_ms: 0,
            stitch_ms: 0,
            total_ms: 0,
        },
    }
}

// (render/SDK entry point — parameter-struct collapse tracked in improvement_backlog.md)
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_run_report(
    cache_before: &aurastitch_cache::CacheStats,
    cache_after: &aurastitch_cache::CacheStats,
    pipeline_stats: &PipelineRunStats,
    timings_ms: aurastitch_metrics::StageTimingsMs,
    started_at: Option<String>,
    finished_at: Option<String>,
    metrics_enabled: bool,
    memory_estimate_bytes: aurastitch_metrics::MemoryEstimateBytes,
) -> aurastitch_metrics::RunReport {
    let mut report = aurastitch_metrics::RunReport {
        started_at,
        finished_at,
        ..Default::default()
    };
    if !metrics_enabled {
        report.collection.enabled = false;
        return report;
    }

    report.cache.hits = diff_map(&cache_after.hits, &cache_before.hits);
    report.cache.misses = diff_map(&cache_after.misses, &cache_before.misses);
    report.cache.stores = diff_map(&cache_after.stores, &cache_before.stores);
    report.cache_hit_rate = cache_hit_rates(&report.cache.hits, &report.cache.misses);
    report.io.read_bytes = diff_map(&cache_after.read_bytes, &cache_before.read_bytes);
    report.io.write_bytes = diff_map(&cache_after.write_bytes, &cache_before.write_bytes);
    report.memory_estimate_bytes = memory_estimate_bytes;
    for (k, v) in &pipeline_stats.computed {
        report.pipeline.insert(format!("computed:{k}"), *v);
    }
    for (k, v) in &pipeline_stats.reused {
        report.pipeline.insert(format!("reused:{k}"), *v);
    }
    report.timings_ms = timings_ms;
    report.plugin_runs = pipeline_stats.plugin_runs.clone();
    report
}

/// Images, per-image masks, bracket groups, and the hash-refreshed project.
// Per-source sensor clipping maps (`None` for non-RAW
// sources and for merged HDR bracket plates — radiance has no sensor clip;
// see `load_images_and_masks`).
pub(crate) type LoadedImagesAndMasks = (
    Vec<image::DynamicImage>,
    BTreeMap<u32, MaskImage>,
    Vec<Vec<usize>>,
    aurastitch_project::AuraProjectV1,
    SensorClippingMaps,
);
/// Caller callback receiving the first rendered preview bytes.
pub type PreviewImageCallback<'a> = Option<&'a mut dyn FnMut(&[u8])>;
/// Caller callback receiving a progress label and fraction.
pub type PreviewProgressCallback<'a> = Option<&'a mut dyn FnMut(&'static str, f32)>;

impl Pipeline {
    pub(crate) fn final_render_env(&self) -> render_pipeline::FinalRenderEnv {
        render_pipeline::FinalRenderEnv {
            gpu_enabled: self.gpu_enabled,
            gpu_vram_budget_bytes: self.gpu_vram_budget_bytes,
            final_render_tile_size: self.final_render_tile_size,
            metrics_enabled: self.metrics_enabled,
            memory_budget_bytes: self.memory_budget_bytes,
        }
    }

    pub(crate) fn resolved_gpu_device_id(&self) -> Option<String> {
        self.gpu_device_id.clone().or_else(|| {
            std::env::var("AURASTITCH_GPU_DEVICE_ID")
                .ok()
                .and_then(|id| {
                    let trimmed = id.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                })
        })
    }

    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache: CacheStore::new(cache_dir),
            plugins: aurastitch_plugins::PluginRegistry::default(),
            gpu_enabled: false,
            gpu_device_id: None,
            gpu_vram_budget_bytes: None,
            metrics_enabled: true,
            omit_generated_render_tracks: false,
            memory_budget_bytes: None,
            preview_render_tile_size: 256,
            final_render_tile_size: None,
            bracket_transforms: std::sync::Mutex::new(BTreeMap::new()),
        }
    }

    /// Allow final renders to omit auto-generated track diagnostics when a
    /// fresh persisted camera solution can be used. Disabled by default.
    pub fn set_omit_generated_render_tracks(&mut self, enabled: bool) {
        self.omit_generated_render_tracks = enabled;
    }

    /// Omit generated render tracks only for this operation, restoring the
    /// previous setting even when the operation returns an error.
    pub fn with_omitted_generated_render_tracks<T>(
        &mut self,
        operation: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous = self.omit_generated_render_tracks;
        self.omit_generated_render_tracks = true;
        let result = operation(self);
        self.omit_generated_render_tracks = previous;
        result
    }

    pub fn set_gpu_enabled(&mut self, enabled: bool) {
        self.gpu_enabled = enabled;
    }

    pub fn gpu_enabled(&self) -> bool {
        self.gpu_enabled
    }

    pub fn set_gpu_device_id(&mut self, device_id: Option<String>) {
        self.gpu_device_id = device_id.and_then(|id| {
            let trimmed = id.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        });
    }

    pub fn gpu_device_id(&self) -> Option<&str> {
        self.gpu_device_id.as_deref()
    }

    pub fn set_gpu_vram_budget_bytes(&mut self, cap_bytes: Option<u64>) {
        self.gpu_vram_budget_bytes = cap_bytes;
    }

    pub fn gpu_vram_budget_bytes(&self) -> Option<u64> {
        self.gpu_vram_budget_bytes
    }

    pub fn set_metrics_enabled(&mut self, enabled: bool) {
        self.metrics_enabled = enabled;
    }

    pub fn metrics_enabled(&self) -> bool {
        self.metrics_enabled
    }

    pub fn set_memory_budget_bytes(&mut self, cap_bytes: Option<u64>) {
        self.memory_budget_bytes = cap_bytes;
    }

    pub fn memory_budget_bytes(&self) -> Option<u64> {
        self.memory_budget_bytes
    }

    pub fn set_preview_render_tile_size(&mut self, tile_size: u32) {
        self.preview_render_tile_size = tile_size.max(1);
    }

    pub fn set_final_render_tile_size(&mut self, tile_size: u32) {
        self.final_render_tile_size = Some(tile_size.max(1));
    }

    pub fn cache_dir(&self) -> &Path {
        self.cache.root()
    }

    /// Level-in-second-pass stage for a fresh solve; see
    /// [`apply_level_second_pass_stage`].
    fn apply_level_second_pass_stage(
        &mut self,
        project: &aurastitch_project::AuraProjectV1,
        obs: &aurastitch_core::observations::schema::ObservationsV2,
        ba: &mut aurastitch_core::types::BundleResultV2,
    ) {
        apply_level_second_pass_stage(project, obs, ba);
    }
}

#[derive(Debug)]
pub struct PreviewResult {
    pub preview_png: Vec<u8>,
    pub cameras: Vec<aurastitch_core::types::CameraPose>,
    /// Mean reprojection error of the solved cameras (`None` for planar/mosaic
    /// previews, whose placeholder cameras come from the planar solver).
    pub mean_reprojection_error_px: Option<f64>,
    pub exposure: ExposureResult,
    pub deghost: Option<aurastitch_core::deghost::DeghostBias>,
    pub seam: Option<SeamMap>,
    pub stats: PipelineRunStats,
    pub run_report: aurastitch_metrics::RunReport,
    /// Deterministic metadata-placement provenance of the solve (seeded
    /// priors + gravity auto-level outcome); `None` without metadata
    /// placement. Mirrors `camera_solution.placement` for callers that
    /// persist the solve (desktop align job).
    pub placement: Option<aurastitch_core::alignment::metadata_placement::MetadataPlacementSummary>,
}

#[derive(Debug, Clone, Copy)]
pub struct ProgressivePreviewOptions {
    /// Denominator used to downscale output dimensions for the coarse pass.
    ///
    /// Example: 8 means coarse pass runs at roughly 1/8 width and 1/8 height.
    pub coarse_scale_den: u32,
}

impl Default for ProgressivePreviewOptions {
    fn default() -> Self {
        Self {
            coarse_scale_den: 8,
        }
    }
}

#[derive(Debug)]
pub struct ProgressivePreviewResult {
    pub first_preview_png: Vec<u8>,
    pub refined: Option<PreviewResult>,
    pub time_to_first_preview_ms: u64,
}

#[derive(Debug)]
pub struct DetailViewResult {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub visible_source_ids: Vec<u32>,
    pub selected_source_id: Option<u32>,
}

/// Intermediate artifacts for alignment-only operations (observations + BA).
#[derive(Debug)]
pub struct AlignmentArtifacts {
    pub project: aurastitch_project::AuraProjectV1,
    pub obs_schema: aurastitch_core::observations::schema::ObservationsV2,
    pub ba: aurastitch_core::types::BundleResultV2,
    pub cameras: Vec<aurastitch_core::types::CameraPose>,
}

#[derive(Debug)]
pub struct FinalArtifacts {
    pub project: aurastitch_project::AuraProjectV1,
    pub images: Vec<image::DynamicImage>,
    /// Per-source sensor clipping maps, index-aligned with `images`.
    pub sensor_clipping: SensorClippingMaps,
    pub masks: BTreeMap<u32, MaskImage>,
    pub obs_schema: aurastitch_core::observations::schema::ObservationsV2,
    pub ba: aurastitch_core::types::BundleResultV2,
    pub cameras: Vec<aurastitch_core::types::CameraPose>,
    pub exposure: ExposureResult,
    pub vignetting: Option<aurastitch_core::photometric::vignetting::VignettingResult>,
    pub chromatic_aberration:
        Option<BTreeMap<String, aurastitch_core::color::ChromaticAberrationParams>>,
    pub localwarp: Option<aurastitch_core::localwarp::LocalWarpSet>,
    pub localwarp_retained: Vec<f64>,
    pub deghost: Option<aurastitch_core::deghost::DeghostBias>,
    pub seam: Option<SeamMap>,
}

struct RawCaptureToneReferences {
    shadow_luma: f32,
    median_luma: f32,
    highlight_luma: f32,
    has_bright_reference: bool,
    has_highlight_headroom: bool,
}

/// RANSAC inlier floor for AUTO-detected planar correspondences, shared by
/// the matcher (so pairs with fewer verified matches are not rejected
/// outright) and by the mosaic solver's RANSAC over the emitted control
/// points (so both stages agree on what constitutes a usable pair). The CPs
/// already passed geometric verification under the planar model, so a floor
/// of 8 is sound; the old combination (matcher 15, solver 12) starved the
/// solver on perfectly usable pairs.
pub(crate) const PLANAR_AUTO_MATCH_MIN_INLIERS: u32 = 8;

/// Per-source sensor clipping maps (`None` for non-RAW
/// sources; merged HDR bracket plates carry none — radiance has no sensor
/// clip). See `load_images_and_masks`.
pub type SensorClippingMaps = Vec<Option<std::sync::Arc<aurastitch_core::raw::SensorClipping>>>;

/// Cache stores are best-effort by design (aurastitch-cache degrades lock
/// contention to a cache-skip rather than failing the caller): a full disk
/// or read-only cache mount must not fail a render after all the expensive
/// stages already succeeded. Every stage cache store routes through here so
/// the degradation is at least visible in the logs.
fn warn_cache_store_error<T>(res: anyhow::Result<T>) {
    if let Err(e) = res {
        tracing::warn!("cache store skipped (best-effort): {e:#}");
    }
}

/// Run-lifetime ownership lock for an adapter scratch directory (exclusive
/// acquisition is required, and the first registration is inode-safe).
///
/// Protocol (complete form): every live adapter run holds the EXCLUSIVE OS
/// lock on its run directory's `.run.lock` from before its first file use
/// until after its last one (the guard's lifetime is the plugin call; the
/// adapter's outputs are returned in memory, so no scratch file is read
/// after the call). REGISTRATION PRECEDES USE: both adapter call sites
/// (CP generation, blend adapters) acquire this lock BEFORE the plugin is
/// invoked and before anything touches the scratch directory, so a live run
/// is never observable as lockless. The cache crate's sweep acquires the
/// same exclusive lock per candidate directory — through the SAME
/// inode-safe opener — and holds it through classification AND deletion, so
/// a run cannot begin unprotected file use during sweep ownership, a sweep
/// cannot delete under a live run, and a legacy directory's FIRST
/// registration is synchronized with the sweeper at this single protocol
/// point (open+create+try_lock on one shared inode): whichever side wins
/// the lock decides, and the loser sees contention — there is no
/// check-then-delete window. Lock/open errors fail the adapter call
/// conservatively (an inaccessible lock file is NOT proof of an abandoned
/// run); contention waits a bounded budget and then returns the retryable
/// [`AdapterRunLockError::Contended`] — two concurrent runs on one input
/// key serialize or fail cleanly, never run unprotected on shared paths. A
/// crashed pipeline's lock is released by the OS on process exit, making
/// the directory reclaimable again. The lock file itself is never
/// unlinked, never truncated, and its inode identity is persistent (A06);
/// creation goes through
/// `aurastitch_cache::open_persistent_lock_file` (create-new first, then
/// plain re-open, bounded retry), so two processes racing the first
/// registration converge on ONE inode instead of each locking a distinct
/// one.
///
/// Locking primitive: `std::fs::File::try_lock` (BSD `flock` on macOS and
/// Linux, `LockFileEx`-based advisory locking on Windows; released on
/// process death on every supported platform).
///
/// Lock order / ownership scope: the
/// per-directory `.run.lock` is EXCLUSIVE — run-lifetime on this side,
/// brief (single `try_lock`, never waits) on the sweep side. It does NOT
/// nest with batch state locks, cache entry locks, or the temporary-copy
/// reclamation lock: no code path takes two of these locks at once, and
/// this side never holds another lock while waiting for a `.run.lock` (it
/// waits bounded and fails retryably), while the sweep side never waits at
/// all. With no participant ever holding two locks, no lock cycle — hence
/// no deadlock — is possible with the existing run serialization.
pub(crate) fn acquire_adapter_run_lock(
    scratch_dir: &Path,
    wait_budget: std::time::Duration,
) -> Result<AdapterRunLock, AdapterRunLockError> {
    let _ = std::fs::create_dir_all(scratch_dir);
    let lock_path = scratch_dir.join(".run.lock");
    // Inode-safe open-or-create: create-new first, plain
    // re-open fallback, bounded retry — shared with the cache sweep so
    // first registration and legacy reclamation race on one inode. Never
    // truncates, never unlinks.
    let file = aurastitch_cache::open_persistent_lock_file(&lock_path).map_err(|e| {
        AdapterRunLockError::Open {
            path: lock_path.clone(),
            source: e,
        }
    })?;
    let deadline = std::time::Instant::now() + wait_budget;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(AdapterRunLock { _file: file }),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(e @ std::fs::TryLockError::Error(_)) => {
                return Err(AdapterRunLockError::Lock {
                    path: lock_path,
                    source: e,
                });
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(AdapterRunLockError::Contended { path: lock_path });
        }
        std::thread::sleep(ADAPTER_RUN_LOCK_POLL_INTERVAL);
    }
}

/// Poll interval while waiting for a contended adapter run lock.
const ADAPTER_RUN_LOCK_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Default bounded wait for a contended adapter run lock (runs of the same
/// input key are typically short relative to adapter work; past this the
/// caller gets a retryable error instead of blocking the pipeline).
pub(crate) const ADAPTER_RUN_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Why an adapter run could not take exclusive ownership of its scratch
/// directory.
#[derive(Debug)]
pub(crate) enum AdapterRunLockError {
    /// Another live run holds the lock past the wait budget. Retryable.
    Contended { path: PathBuf },
    /// The lock file could not be opened. Conservative: the run must not
    /// proceed unprotected (inaccessible ownership is not proof of an
    /// abandoned run).
    Open {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The lock could not be taken due to an OS-level error.
    Lock {
        path: PathBuf,
        source: std::fs::TryLockError,
    },
}

impl std::fmt::Display for AdapterRunLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Contended { path } => write!(
                f,
                "E_ADAPTER_RUN_LOCKED: adapter scratch dir {} is in use by another \
                 live run (waited {} ms) — retry after it finishes",
                path.display(),
                ADAPTER_RUN_LOCK_WAIT.as_millis()
            ),
            Self::Open { path, source } => {
                write!(
                    f,
                    "adapter run lock {} could not be opened: {source}",
                    path.display()
                )
            }
            Self::Lock { path, source } => {
                write!(
                    f,
                    "adapter run lock {} could not be locked: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for AdapterRunLockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open { source, .. } => Some(source),
            Self::Lock { source, .. } => Some(source),
            Self::Contended { .. } => None,
        }
    }
}

/// Owned exclusive adapter-run lock (dropping releases ownership; the
/// persistent `.run.lock` file itself is never removed).
#[derive(Debug)]
pub(crate) struct AdapterRunLock {
    #[allow(dead_code)]
    _file: std::fs::File,
}

pub(crate) fn sanitize_id_for_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "plugin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Adapter settings for a run of `tool_ids`. Fails when a tool is only set up
/// by the project, which may not choose programs.
pub(crate) fn load_adapters_config(
    project_path: &Path,
    tool_ids: &[&str],
) -> anyhow::Result<aurastitch_project::adapters::EffectiveAdapters> {
    let adapters = aurastitch_project::adapters::load_effective_adapters(Some(project_path))?;
    if let Some(message) = tool_ids
        .iter()
        .find_map(|id| adapters.missing_tool_message(id))
    {
        anyhow::bail!("{message}");
    }
    for ignored in &adapters.ignored_project_settings {
        tracing::warn!("ignored adapter setting of the project: {ignored}");
    }
    Ok(adapters)
}

pub(crate) fn tool_pins_from_adapters_cfg(
    adapters: &aurastitch_project::adapters::EffectiveAdapters,
) -> BTreeMap<String, aurastitch_plugins::ToolPinV1> {
    let mut out = BTreeMap::new();
    for (k, t) in &adapters.config.tools {
        out.insert(
            k.clone(),
            aurastitch_plugins::ToolPinV1 {
                executable: t.executable.clone(),
                pinned_version: t.pinned_version.clone(),
                project_version: adapters.project_versions.get(k).cloned(),
                version_args: t.version_args.clone(),
            },
        );
    }
    out
}

/// The versions that `tool_ids` have to match, for the adapter cache keys.
pub(crate) fn pinned_tool_versions(
    pins: &BTreeMap<String, aurastitch_plugins::ToolPinV1>,
    tool_ids: &[&str],
) -> BTreeMap<String, Option<String>> {
    tool_ids
        .iter()
        .map(|&id| {
            let pin = pins.get(id);
            let mut version = pin.and_then(|p| p.pinned_version.clone());
            if let Some(required) = pin.and_then(|p| p.project_version.as_deref()) {
                version = Some(format!(
                    "{}; project requires {required}",
                    version.unwrap_or_default()
                ));
            }
            (id.to_string(), version)
        })
        .collect()
}

/// Reuse decision for a project's persisted camera solution: returns the
/// stored poses as a bundle result when the solution is valid for `obs`
/// (covers every image, inputs hash matches, no explicit re-optimization
/// requested, no translation-needing workflow). `None` means re-solve.
/// Project-level pre-check that the persisted camera solution will certainly
/// win at [`project_camera_solution_result`] (and therefore that the
/// observation graph needs no alignment-derived tracks): the oneshot
/// `align:oneshot_rig_prior` provenance only.
///
/// Outcome of [`Pipeline::try_auto_align_for_observations`].
enum InPipelineAutoAlign {
    /// Fewer than two images: nothing to align.
    NotAttempted,
    /// A connected verified solve: tracks + solved cameras.
    Solved {
        tracks: aurastitch_core::observations::BuildTracksResult,
        cameras: Vec<aurastitch_core::types::CameraPose>,
    },
    /// The attempt ran and did not produce a connected verified solve.
    /// `detail` explains why (pipeline error, no verified pairs, or a
    /// disconnected verified graph) for the render gate's diagnostics.
    Failed {
        detail: String,
        recovery: Option<aurastitch_core::alignment::IsolatedSourceRecovery>,
    },
}

/// A connected, verified subset is available. Rendering still requires all
/// enabled inputs to connect. The desktop Align job can author the explicit
/// exclusion and retry before it commits a project change.
#[derive(Debug)]
pub struct IsolatedSourceAlignment {
    pub omitted_index: u32,
    pub control_points: Vec<aurastitch_core::alignment::matching::ControlPointMatch>,
    detail: String,
}
impl std::fmt::Display for IsolatedSourceAlignment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
impl std::error::Error for IsolatedSourceAlignment {}

#[cfg(test)]
mod tests;
// ---- Adapter run-lifetime ownership ----

/// With run A owning the run lock, run B on the
/// SAME logical key cannot take ownership (it cannot begin unprotected
/// file use on shared paths) and fails with the retryable contention
/// error. After A releases, B acquires.
#[test]
fn second_adapter_run_cannot_begin_file_use_without_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let run_dir = dir.path().join("plugin").join("inputkey");
    // Run A: holds exclusive ownership.
    let a = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0))
        .expect("run A acquires");
    // Run B: contention within a zero budget -> retryable failure.
    let b = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0));
    match &b {
        Err(AdapterRunLockError::Contended { .. }) => {}
        other => panic!("expected Contended, got {other:?}"),
    }
    drop(a);
    // After A finishes, B acquires (and the persistent file is reused,
    // never recreated).
    let lock_file = run_dir.join(".run.lock");
    assert!(lock_file.is_file());
    let b = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0))
        .expect("run B acquires after A releases");
    drop(b);
    assert!(
        lock_file.is_file(),
        "the persistent lock file is never unlinked"
    );
}

/// While the SWEEP owns a run directory's lock, a new adapter run
/// cannot begin unprotected file use — acquisition fails conservatively.
#[test]
fn sweep_ownership_blocks_a_new_adapter_run() {
    let dir = tempfile::tempdir().unwrap();
    let run_dir = dir.path().join("plugin").join("inputkey");
    // Simulate the sweep's held ownership (the sweep holds the same
    // exclusive lock through classification+deletion).
    std::fs::create_dir_all(&run_dir).unwrap();
    let lock_path = run_dir.join(".run.lock");
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    f.try_lock().expect("sweep acquires the run lock");
    let res = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0));
    assert!(
        matches!(res, Err(AdapterRunLockError::Contended { .. })),
        "a run must not begin file use during sweep ownership"
    );
    drop(f);
}

/// A lock file that cannot be OPENED (here: the path is a
/// directory, a deterministic cross-platform open failure) fails the
/// acquisition conservatively — no unprotected run, and the sweep side
/// skips rather than deletes.
#[test]
fn unopenable_run_lock_fails_the_run_conservatively() {
    let dir = tempfile::tempdir().unwrap();
    let run_dir = dir.path().join("plugin").join("inputkey");
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::create_dir(run_dir.join(".run.lock")).unwrap();
    let res = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0));
    assert!(
        matches!(res, Err(AdapterRunLockError::Open { .. })),
        "open failure must fail conservatively, got {res:?}"
    );
}

/// Process death releases ownership (the OS releases the
/// advisory lock on exit) — a child process holding the lock, killed,
/// makes the run directory reclaimable again, and the SAME persistent
/// lock path is reusable afterward.
/// Process death releases ownership (the OS releases the
/// advisory lock on exit) — a child process holding the lock, killed,
/// makes the run directory reclaimable again, and the SAME persistent
/// lock path is reusable afterward. Platform note: the child is a
/// python3 `fcntl.flock` holder (`#[cfg(unix)]`); Windows LockFileEx
/// release-on-death is the same documented OS contract and remains a
/// native-acceptance gate on real Windows.
#[test]
#[cfg(unix)]
fn child_process_death_releases_run_ownership() {
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let run_dir = dir.path().join("plugin").join("inputkey");
    let lock_path = run_dir.join(".run.lock");
    std::fs::create_dir_all(&run_dir).unwrap();

    // Child: take an exclusive flock on the persistent lock file and
    // hold it until killed. The script signals "locked" by writing a
    // marker file (observable by the parent without sleeps).
    let script = "import fcntl,sys,time\n\
                      f=open(sys.argv[1],'a+')\n\
                      fcntl.flock(f,fcntl.LOCK_EX)\n\
                      open(sys.argv[1]+'.held','w').write('1')\n\
                      time.sleep(600)\n";
    let mut child = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&lock_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the python3 lock-holder child");

    // Wait until the child OWNS the lock (observed state: the child's
    // marker file exists), then confirm it holds it.
    let held_marker = std::path::PathBuf::from(format!("{}.held", lock_path.display()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !held_marker.is_file() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        held_marker.is_file(),
        "the child must report lock ownership"
    );
    let probe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    assert!(
        matches!(probe.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        "the child must own the run lock"
    );
    drop(probe);
    child
        .kill()
        .expect("kill the child process (process death)");
    let _ = child.wait();

    // Process death released ownership: acquisition now succeeds on the
    // SAME persistent lock path.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0)) {
            Ok(acquired) => {
                drop(acquired);
                break;
            }
            Err(AdapterRunLockError::Contended { .. }) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => panic!("ownership must be reacquirable after death: {e}"),
        }
    }
    assert!(
        lock_path.is_file(),
        "the persistent lock file survives process death"
    );
}

/// Reverse ownership. The SWEEP side holds
/// the legacy directory's `.run.lock`, created through the SAME inode-safe
/// production creation path the sweeper uses
/// (`aurastitch_cache::open_persistent_lock_file`); a new run's
/// acquisition with a short injected wait budget must fail RETRYABLY
/// (`E_ADAPTER_RUN_LOCKED` / `Contended`) WITHOUT accessing shared files,
/// and after release the run acquires and only THEN establishes its inputs
/// (observable acquisition-then-use ordering).
#[test]
fn first_acquisition_fails_retryable_under_sweep_ownership_and_never_touches_files() {
    let dir = tempfile::tempdir().unwrap();
    let run_dir = dir.path().join("plugin").join("inputkey");
    std::fs::create_dir_all(&run_dir).unwrap();
    // Legacy aged shared file the (about-to-start) run intends to use.
    let shared = run_dir.join("shared.tmp");
    std::fs::write(&shared, b"payload-v1").unwrap();

    // Sweep-side ownership through the production creation path (this is
    // exactly how `sweep_adapter_scratch` takes per-directory ownership).
    let lock_path = run_dir.join(".run.lock");
    let owner = aurastitch_cache::open_persistent_lock_file(&lock_path)
        .expect("sweep opens the legacy dir's first lock");
    owner
        .try_lock()
        .expect("sweep takes exclusive ownership before classification");

    // A new run attempts acquisition with a short injected wait budget:
    // it must fail retryably and must not touch anything in the dir.
    let res = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_millis(400));
    let err = match res {
        Err(e @ AdapterRunLockError::Contended { .. }) => e,
        other => panic!("expected retryable Contended, got {other:?}"),
    };
    assert!(
        err.to_string().contains("E_ADAPTER_RUN_LOCKED"),
        "contention must surface as the retryable E_ADAPTER_RUN_LOCKED contract"
    );
    let mut names: Vec<String> = std::fs::read_dir(&run_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![".run.lock".to_string(), "shared.tmp".to_string()],
        "a contended acquisition must not create or modify any shared file"
    );
    assert_eq!(
        std::fs::read(&shared).unwrap(),
        b"payload-v1",
        "shared files are untouched while sweep ownership is held"
    );

    // The sweep finishes; ownership releases. The run now acquires and
    // only AFTER success establishes valid inputs (the production call
    // sites invoke the adapter strictly after this guard exists).
    drop(owner);
    let guard = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0))
        .expect("the run acquires after sweep ownership is released");
    std::fs::write(run_dir.join("inputs.valid"), b"ok").unwrap();
    assert!(
        run_dir.join("inputs.valid").is_file(),
        "file use happens strictly after acquisition success"
    );
    drop(guard);
    assert!(
        lock_path.is_file(),
        "the persistent lock file is never unlinked"
    );
}

/// Concurrent FIRST registrations. Threads
/// race the create+lock on a lockless directory through the production
/// acquisition: exactly one acquires, all racers observe the SAME lock
/// inode (unix dev+ino), and after the final owner exits the sweep reclaims
/// the directory's aged files (eventual reclamation, age-gated).
#[test]
#[cfg(unix)]
fn concurrent_first_registrations_elect_one_owner_on_one_inode() {
    use std::os::unix::fs::MetadataExt;
    use std::sync::mpsc;
    let dir = tempfile::tempdir().unwrap();
    // The reclamation phase runs the production cache sweep, so the run
    // dir lives under a real cache root (with its safety marker).
    let mut store = CacheStore::new(dir.path().join("cache"));
    let key = CacheKey::hash_str("normal-entry");
    store.put_bytes("seam", &key, "json", b"payload").unwrap();
    let run_dir = dir
        .path()
        .join("cache")
        .join("adapters")
        .join("plugin")
        .join("inputkey");
    let aged = run_dir.join("plate.tmp");
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::write(&aged, b"x".repeat(32)).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600);
    std::fs::File::options()
        .write(true)
        .open(&aged)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let racers = 4usize;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(racers));
    let (tx, rx) = mpsc::channel::<(bool, (u64, u64), Option<AdapterRunLock>)>();
    let mut handles = Vec::new();
    for _ in 0..racers {
        let barrier = barrier.clone();
        let tx = tx.clone();
        let run_dir = run_dir.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            // The production acquisition (inode-safe create-or-open +
            // try_lock). The winner HOLDS its guard and ships it to the
            // main thread, which keeps the ownership alive until the
            // reclamation phase.
            match acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0)) {
                Ok(guard) => {
                    let md = std::fs::metadata(run_dir.join(".run.lock")).unwrap();
                    tx.send((true, (md.dev(), md.ino()), Some(guard))).unwrap();
                }
                Err(AdapterRunLockError::Contended { .. }) => {
                    let md = std::fs::metadata(run_dir.join(".run.lock")).unwrap();
                    tx.send((false, (md.dev(), md.ino()), None)).unwrap();
                }
                Err(e) => panic!("unexpected acquisition error: {e}"),
            }
        }));
    }
    drop(tx);
    let mut results: Vec<(bool, (u64, u64), Option<AdapterRunLock>)> = Vec::new();
    for _ in 0..racers {
        results.push(rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap());
    }
    for h in handles {
        h.join().expect("racer thread must not panic");
    }
    let winners = results.iter().filter(|(acquired, _, _)| *acquired).count();
    assert_eq!(
        winners, 1,
        "exactly one racer acquires the first registration: {results:?}"
    );
    let first = results[0].1;
    assert!(
        results.iter().all(|(_, inode, _)| *inode == first),
        "all racers observed the SAME lock inode: {results:?}"
    );
    let mut lock_entries = 0;
    for entry in std::fs::read_dir(&run_dir).unwrap().filter_map(Result::ok) {
        if entry.file_name().to_string_lossy() == ".run.lock" {
            lock_entries += 1;
        }
    }
    assert_eq!(lock_entries, 1, "exactly one lock file exists");

    // The final owner (the winner's guard, held in `results`) exits; the
    // aged file is reclaimable (age-gated) and the persistent lock
    // survives reclamation.
    drop(results);
    let report = store
        .sweep_adapter_scratch(std::time::Duration::from_secs(7 * 24 * 3600))
        .unwrap();
    assert_eq!(
        report.removed_files, 1,
        "the aged file is reclaimed after the final owner exits"
    );
    assert_eq!(report.skipped_live_dirs, 0);
    assert!(!aged.exists());
    assert!(run_dir.join(".run.lock").is_file());
}

/// Inode identity of the production acquisition: the
/// create-or-open path reuses the persistent inode (never replaces it) and
/// never truncates its content, across repeated acquisitions.
#[test]
#[cfg(unix)]
fn acquisition_reuses_the_persistent_inode_without_truncating() {
    use std::io::Write as _;
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let run_dir = dir.path().join("plugin").join("inputkey");
    std::fs::create_dir_all(&run_dir).unwrap();
    let lock_path = run_dir.join(".run.lock");

    // The persistent inode is created through the shared production
    // creation path and carries content (never truncated later).
    let mut creator = aurastitch_cache::open_persistent_lock_file(&lock_path)
        .expect("create the persistent lock inode");
    creator.write_all(b"persistent-lock-marker").unwrap();
    drop(creator);
    let md0 = std::fs::metadata(&lock_path).unwrap();
    let inode0 = (md0.dev(), md0.ino());

    // Acquisition #1 reuses that exact inode, content intact.
    let guard1 = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0))
        .expect("first acquisition");
    let md1 = std::fs::metadata(&lock_path).unwrap();
    assert_eq!((md1.dev(), md1.ino()), inode0, "inode is persistent");
    assert_eq!(
        std::fs::read(&lock_path).unwrap(),
        b"persistent-lock-marker",
        "acquisition must never truncate the persistent lock file"
    );

    // Acquisition #2 after release: same inode again.
    drop(guard1);
    let guard2 = acquire_adapter_run_lock(&run_dir, std::time::Duration::from_secs(0))
        .expect("second acquisition");
    let md2 = std::fs::metadata(&lock_path).unwrap();
    assert_eq!((md2.dev(), md2.ino()), inode0, "inode identity is stable");
    assert_eq!(
        std::fs::read(&lock_path).unwrap(),
        b"persistent-lock-marker"
    );
    drop(guard2);
}

// ---
// Previews honor the hole-area policy.
//
// Fixture: the two-image minimal project (64x32 canvas) with image 0 fully
// mask-excluded (red 255), so the canvas half image 0 covers is an uncovered
// hole region. `hole_fill = "diffuse"` with iterations = 8: with the area gate
// ACTIVE and the limit BELOW the hole component's area the reachable hole band
// stays unfilled (alpha 0); with the limit ABOVE it the reachable band fills
// (alpha 255). The acceptance contract is preview == final eligibility under
// the chosen policy (full-canvas staging through
// `compute_hole_area_staging_with_cancel`) — the previous preview ran
// reach-only and filled the band even when the final render did not, so
// `preview_honors_the_area_limit_like_final` fails without that staging.
#[cfg(test)]
mod hole_fill_preview_tests;

#[cfg(test)]
mod cache_key_tests;
