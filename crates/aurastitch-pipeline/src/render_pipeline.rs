//! Shared final-render stage orchestration.
//!
//! The five per-format final-render entry points (RGBA8, RGB f32, RGB f32
//! filtered, RGB16, RGB16 filtered) used to be near-identical ~350-line copies
//! that had already drifted (blend adapters, cancel/progress, output digests
//! and stage diagnostics existed only on the RGBA8 path). This module
//! single-sources the stage sequence: images/masks → observations → BA →
//! straightening → exposure → vignetting → CA → localwarp → deghost → seam →
//! blend selection → render → report/metrics. Per-format behavior lives in the
//! [`FinalRenderHooks`] implementations.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use aurastitch_core::{
    photometric::exposure::ExposureResult,
    render::{MaskImage, TiledOutput, TiledOutputRgb16, TiledOutputRgbF32},
    seam::SeamMap,
};

use crate::{
    apply_ca_to_images, automatic_blend_mode, build_run_report, collect_planar_correspondences,
    encode_seam_map, estimate_memory_bytes, export_post_process_report, hole_fill_from_project,
    image_sig_for_key, load_adapters_config, mark_images_changed, now_rfc3339_utc,
    planar_mosaic_ransac_config, planar_stub_metrics, render_time_straighten_constraints,
    resolve_external_patch_assets, sanitize_id_for_path, sha256_hex_bytes, stable_json_sha256_hex,
    tonemap_from_project, tool_pins_from_adapters_cfg, view_transform_from_project,
    wrap_stage_error, FinalRenderResult, Pipeline, PipelineRunStats,
};

/// Pipeline configuration snapshot the orchestration reads from `Pipeline`.
pub(crate) struct FinalRenderEnv {
    pub gpu_enabled: bool,
    pub gpu_vram_budget_bytes: Option<u64>,
    pub final_render_tile_size: Option<u32>,
    pub metrics_enabled: bool,
    pub memory_budget_bytes: Option<u64>,
}

impl FinalRenderEnv {
    /// The tile edge for an `out_w x out_h` render: the explicit setting, or
    /// the per-output-size default.
    pub fn tile_size_for(&self, out_w: u32, out_h: u32) -> u32 {
        self.final_render_tile_size
            .unwrap_or_else(|| {
                aurastitch_core::final_render_quality::final_render_tile_size_for(out_w, out_h)
            })
            .max(1)
    }
}

/// Arguments for [`FinalRenderHooks::render_core`].
pub(crate) struct CoreRenderArgs<'a> {
    pub images: &'a [image::DynamicImage],
    pub cameras: &'a [aurastitch_core::types::CameraPose],
    pub params: &'a aurastitch_core::final_render_quality::QualityRenderParams,
    pub masks: &'a BTreeMap<u32, MaskImage>,
    pub exposure: &'a ExposureResult,
    pub seam: Option<&'a SeamMap>,
    pub vignetting: Option<&'a aurastitch_core::photometric::vignetting::VignettingResult>,
    pub tile_filter: Option<&'a dyn Fn(u32, u32, u32, u32) -> bool>,
    pub diag: &'a mut aurastitch_core::final_render_quality::QualityRenderDiagnostics,
    /// Optional (tiles completed, tiles scheduled) reporter for the in-core
    /// render loop; observation only (ux-review follow-up: sub-stage progress).
    pub tile_progress: Option<&'a mut dyn FnMut(usize, usize)>,
}

/// Arguments for [`FinalRenderHooks::render_planar_mosaic`].
pub(crate) struct PlanarRenderArgs<'a> {
    pub images: &'a [image::DynamicImage],
    pub image_sizes: &'a [(u32, u32)],
    pub canvas_from_image: &'a [[f64; 9]],
    pub planar_editor: &'a aurastitch_core::panorama::EditorState,
    pub masks: &'a BTreeMap<u32, MaskImage>,
    pub mask_behavior: &'a str,
    pub blend: &'a str,
    pub multiband_levels: Option<u32>,
    pub feather_radius: u16,
    pub tile_size: u32,
    pub color_policy: aurastitch_core::color::ColorPolicy,
    pub tile_filter: Option<&'a dyn Fn(u32, u32, u32, u32) -> bool>,
}

/// Per-format behavior for the shared final-render orchestration.
///
/// Everything not expressible as data on this trait is identical across the
/// formats and lives in [`run_final_render_stages`].
pub(crate) trait FinalRenderHooks {
    /// Short format label used in error messages.
    fn label(&self) -> &'static str;

    /// Output color policy for this format (profile resolution differs per format).
    fn output_color_policy(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> aurastitch_core::color::ColorPolicy;

    /// Tone-map parameters and application mode for `QualityRenderParams`.
    fn tonemap_policy(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> (
        Option<aurastitch_core::hdr::ToneMapParams>,
        aurastitch_core::hdr::ToneMapApplicationMode,
    );

    /// Backend tag recorded in `StitchMetrics`.
    fn metrics_backend(&self) -> &'static str;

    /// Whether the planar-mosaic early-return is implemented for this format.
    fn supports_planar_mosaic(&self) -> bool {
        false
    }

    /// Render a planar mosaic into this format's output sink.
    fn render_planar_mosaic(&mut self, _args: PlanarRenderArgs<'_>) -> anyhow::Result<()> {
        anyhow::bail!("planar mosaic rendering is not supported for this output format")
    }

    /// Whether blend adapters can drive this format's output sink.
    fn supports_blend_adapters(&self) -> bool {
        false
    }

    /// The format's output sink as an RGBA8 tiled output (blend adapters are RGBA8-only).
    fn as_adapter_output(&mut self) -> Option<&mut dyn TiledOutput> {
        None
    }

    /// Run the in-core renderer for this format.
    fn render_core(&mut self, args: CoreRenderArgs<'_>) -> anyhow::Result<()>;

    /// Whether core render errors are wrapped with stage diagnostics
    /// (legacy RGBA8 path behavior; preserved to keep error text stable).
    fn wraps_render_errors(&self) -> bool {
        false
    }

    /// Deterministic digest over everything written to the output sink.
    fn output_digest(&mut self) -> Option<String> {
        None
    }
}

fn check_cancel(cancel: Option<&AtomicBool>) -> anyhow::Result<()> {
    if let Some(c) = cancel {
        if c.load(Ordering::Relaxed) {
            anyhow::bail!("cancelled");
        }
    }
    Ok(())
}

fn progress(
    on_progress: &mut Option<&mut dyn FnMut(&'static str, f32)>,
    stage: &'static str,
    done: u32,
    total: u32,
) {
    let Some(cb) = on_progress.as_deref_mut() else {
        return;
    };
    let total = total.max(1);
    let p = (done as f32 / total as f32).clamp(0.0, 1.0);
    cb(stage, p);
}

/// Order-independent digest over the tiles a render writes.
///
/// The u8 quality render writes tiles from a worker pool (ADR-0038), so the
/// write order is not deterministic. Each tile is hashed on its own and the
/// final digest folds the per-tile digests sorted by tile rectangle, so the
/// same pixels always produce the same digest whatever the write order. A
/// tile rectangle written twice keeps the last write (the output keeps the
/// last write too).
struct TileDigest {
    domain: &'static [u8],
    dims: Option<(u32, u32)>,
    tiles: std::collections::BTreeMap<(u32, u32, u32, u32), [u8; 32]>,
}

impl TileDigest {
    fn new(domain: &'static [u8]) -> Self {
        Self {
            domain,
            dims: None,
            tiles: std::collections::BTreeMap::new(),
        }
    }

    fn init(&mut self, width: u32, height: u32) {
        self.dims = Some((width, height));
        self.tiles.clear();
    }

    fn record(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        len: usize,
        bytes: impl FnOnce(&mut sha2::Sha256),
    ) {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::default();
        hasher.update((len as u64).to_le_bytes());
        bytes(&mut hasher);
        self.tiles.insert((y, x, h, w), hasher.finalize().into());
    }

    fn digest_hex(&self) -> String {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::default();
        hasher.update(self.domain);
        let (width, height) = self.dims.unwrap_or((0, 0));
        hasher.update(width.to_le_bytes());
        hasher.update(height.to_le_bytes());
        for (&(y, x, h, w), tile) in &self.tiles {
            hasher.update(x.to_le_bytes());
            hasher.update(y.to_le_bytes());
            hasher.update(w.to_le_bytes());
            hasher.update(h.to_le_bytes());
            hasher.update(tile);
        }
        hex::encode(hasher.finalize())
    }
}

/// Hashing RGBA8 output wrapper (order-independent digest, see [`TileDigest`]).
pub(crate) struct HashingTiledOutput<'a> {
    inner: &'a mut dyn TiledOutput,
    digest: TileDigest,
}

impl<'a> HashingTiledOutput<'a> {
    pub(crate) fn new(inner: &'a mut dyn TiledOutput) -> Self {
        Self {
            inner,
            digest: TileDigest::new(b"tiled_output_rgba8_v2"),
        }
    }

    pub(crate) fn digest_hex(&self) -> String {
        self.digest.digest_hex()
    }
}

impl TiledOutput for HashingTiledOutput<'_> {
    fn init(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        self.digest.init(width, height);
        self.inner.init(width, height)
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.inner.dimensions()
    }

    fn write_tile_rgba8(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        use sha2::Digest as _;
        self.digest
            .record(x, y, w, h, rgba.len(), |s| s.update(rgba));
        self.inner.write_tile_rgba8(x, y, w, h, rgba)
    }
}

/// Hashing RGB16 output wrapper (order-independent digest, see [`TileDigest`]).
pub(crate) struct HashingTiledOutputRgb16<'a> {
    inner: &'a mut dyn TiledOutputRgb16,
    digest: TileDigest,
}

impl<'a> HashingTiledOutputRgb16<'a> {
    pub(crate) fn new(inner: &'a mut dyn TiledOutputRgb16) -> Self {
        Self {
            inner,
            digest: TileDigest::new(b"tiled_output_rgb16_v2"),
        }
    }

    fn digest_hex(&self) -> String {
        self.digest.digest_hex()
    }
}

impl TiledOutputRgb16 for HashingTiledOutputRgb16<'_> {
    fn init(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        self.digest.init(width, height);
        self.inner.init(width, height)
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.inner.dimensions()
    }

    fn write_tile_rgb16(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb16: &[u16],
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        use sha2::Digest as _;
        self.digest.record(x, y, w, h, rgb16.len(), |s| {
            for v in rgb16 {
                s.update(v.to_le_bytes());
            }
        });
        self.inner.write_tile_rgb16(x, y, w, h, rgb16)
    }
}

/// Hashing RGB f32 output wrapper (order-independent digest, see [`TileDigest`]).
pub(crate) struct HashingTiledOutputRgbF32<'a> {
    inner: &'a mut dyn TiledOutputRgbF32,
    digest: TileDigest,
}

impl<'a> HashingTiledOutputRgbF32<'a> {
    pub(crate) fn new(inner: &'a mut dyn TiledOutputRgbF32) -> Self {
        Self {
            inner,
            digest: TileDigest::new(b"tiled_output_rgb_f32_v2"),
        }
    }

    fn digest_hex(&self) -> String {
        self.digest.digest_hex()
    }
}

impl TiledOutputRgbF32 for HashingTiledOutputRgbF32<'_> {
    fn init(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        self.digest.init(width, height);
        self.inner.init(width, height)
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.inner.dimensions()
    }

    fn write_tile_rgb_f32(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb_f32: &[f32],
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        use sha2::Digest as _;
        self.digest.record(x, y, w, h, rgb_f32.len(), |s| {
            for v in rgb_f32 {
                s.update(v.to_le_bytes());
            }
        });
        self.inner.write_tile_rgb_f32(x, y, w, h, rgb_f32)
    }
}

// ---
// Per-format hooks implementations.

/// RGBA8 final-render hooks (the "gold" path: blend adapters, diagnostics).
pub(crate) struct Rgba8FinalRenderHooks<'a> {
    hashing_out: HashingTiledOutput<'a>,
}

impl<'a> Rgba8FinalRenderHooks<'a> {
    pub(crate) fn new(out: &'a mut dyn TiledOutput) -> Self {
        Self {
            hashing_out: HashingTiledOutput::new(out),
        }
    }
}

impl FinalRenderHooks for Rgba8FinalRenderHooks<'_> {
    fn label(&self) -> &'static str {
        "rgba8"
    }

    fn output_color_policy(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> aurastitch_core::color::ColorPolicy {
        // This entrypoint writes RGBA8 tiles. Resolve its display/output
        // transfer as LDR, even when the project also has an HDR profile
        // configured for float exports.
        let ldr_req = project.output.requested_ldr_profile();
        let resolved = aurastitch_core::color::resolve_output_profile(
            &ldr_req,
            project.output.format.as_str(),
            aurastitch_core::color::OutputPixelKind::Ldr,
        )
        .resolved;
        aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            resolved.as_str(),
            project.output.input_assume.as_str(),
        )
    }

    fn tonemap_policy(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> (
        Option<aurastitch_core::hdr::ToneMapParams>,
        aurastitch_core::hdr::ToneMapApplicationMode,
    ) {
        (
            tonemap_from_project(&project.photometric),
            aurastitch_core::hdr::ToneMapApplicationMode::Full,
        )
    }

    fn metrics_backend(&self) -> &'static str {
        "phase-f"
    }

    fn supports_blend_adapters(&self) -> bool {
        true
    }

    fn as_adapter_output(&mut self) -> Option<&mut dyn TiledOutput> {
        Some(&mut self.hashing_out)
    }

    fn supports_planar_mosaic(&self) -> bool {
        true
    }

    fn render_planar_mosaic(&mut self, args: PlanarRenderArgs<'_>) -> anyhow::Result<()> {
        aurastitch_core::mosaic::render_planar_mosaic_to_output(
            args.images,
            args.image_sizes,
            args.canvas_from_image,
            args.planar_editor,
            args.masks,
            args.mask_behavior,
            args.blend,
            args.multiband_levels,
            u32::from(args.feather_radius),
            args.tile_size,
            args.color_policy,
            args.tile_filter,
            &mut self.hashing_out,
        )
        .map_err(anyhow::Error::from)
    }

    fn render_core(&mut self, args: CoreRenderArgs<'_>) -> anyhow::Result<()> {
        if let Some(filter) = args.tile_filter {
            aurastitch_core::final_render_quality::render_quality_to_output_filtered_with_diagnostics(
                args.images,
                args.cameras,
                &args.params.editor,
                args.masks,
                args.params,
                &mut self.hashing_out,
                Some(args.exposure),
                args.seam,
                args.vignetting,
                filter,
                args.diag,
                args.tile_progress,
            )
            .map_err(anyhow::Error::from)?;
        } else {
            aurastitch_core::final_render_quality::render_quality_to_output_with_diagnostics(
                args.images,
                args.cameras,
                &args.params.editor,
                args.masks,
                args.params,
                &mut self.hashing_out,
                Some(args.exposure),
                args.seam,
                args.vignetting,
                args.diag,
                args.tile_progress,
            )
            .map_err(anyhow::Error::from)?;
        }
        Ok(())
    }

    fn wraps_render_errors(&self) -> bool {
        true
    }

    fn output_digest(&mut self) -> Option<String> {
        Some(self.hashing_out.digest_hex())
    }
}

/// RGB f32 final-render hooks (HDR/scene-linear output).
pub(crate) struct RgbF32FinalRenderHooks<'a> {
    hashing_out: HashingTiledOutputRgbF32<'a>,
}

impl<'a> RgbF32FinalRenderHooks<'a> {
    pub(crate) fn new(out: &'a mut dyn TiledOutputRgbF32) -> Self {
        Self {
            hashing_out: HashingTiledOutputRgbF32::new(out),
        }
    }
}

impl FinalRenderHooks for RgbF32FinalRenderHooks<'_> {
    fn label(&self) -> &'static str {
        "rgb_f32"
    }

    fn output_color_policy(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> aurastitch_core::color::ColorPolicy {
        // HDR (float) exports must remain scene-linear and must not clamp to
        // [0, 1]. Use the HDR output profile policy, which enforces a linear
        // encoding.
        let hdr_req = project.output.requested_hdr_profile();
        let hdr_decision = aurastitch_core::color::resolve_output_profile(
            &hdr_req,
            project.output.format.as_str(),
            aurastitch_core::color::OutputPixelKind::Hdr,
        );
        aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            hdr_decision.resolved.as_str(),
            project.output.input_assume.as_str(),
        )
    }

    fn tonemap_policy(
        &self,
        _project: &aurastitch_project::AuraProjectV1,
    ) -> (
        Option<aurastitch_core::hdr::ToneMapParams>,
        aurastitch_core::hdr::ToneMapApplicationMode,
    ) {
        // Radiance output should not be tone mapped; keep scene-linear values.
        (
            None,
            aurastitch_core::hdr::ToneMapApplicationMode::ExposureOnly,
        )
    }

    fn metrics_backend(&self) -> &'static str {
        "hdr-f32"
    }

    fn supports_planar_mosaic(&self) -> bool {
        true
    }

    fn render_planar_mosaic(&mut self, args: PlanarRenderArgs<'_>) -> anyhow::Result<()> {
        aurastitch_core::mosaic::render_planar_mosaic_to_output_rgb_f32(
            args.images,
            args.image_sizes,
            args.canvas_from_image,
            args.planar_editor,
            args.masks,
            args.mask_behavior,
            args.blend,
            args.multiband_levels,
            u32::from(args.feather_radius),
            args.tile_size,
            args.color_policy,
            args.tile_filter,
            &mut self.hashing_out,
        )
        .map_err(anyhow::Error::from)
    }

    fn render_core(&mut self, args: CoreRenderArgs<'_>) -> anyhow::Result<()> {
        if let Some(filter) = args.tile_filter {
            aurastitch_core::final_render_quality::render_quality_to_output_rgb_f32_filtered(
                args.images,
                args.cameras,
                &args.params.editor,
                args.masks,
                args.params,
                &mut self.hashing_out,
                Some(args.exposure),
                args.seam,
                args.vignetting,
                filter,
            )
            .map_err(anyhow::Error::from)?;
        } else {
            aurastitch_core::final_render_quality::render_quality_to_output_rgb_f32(
                args.images,
                args.cameras,
                &args.params.editor,
                args.masks,
                args.params,
                &mut self.hashing_out,
                Some(args.exposure),
                args.seam,
                args.vignetting,
            )
            .map_err(anyhow::Error::from)?;
        }
        Ok(())
    }

    fn output_digest(&mut self) -> Option<String> {
        Some(self.hashing_out.digest_hex())
    }
}

/// RGB16 final-render hooks (16-bit LDR output).
pub(crate) struct Rgb16FinalRenderHooks<'a> {
    hashing_out: HashingTiledOutputRgb16<'a>,
}

impl<'a> Rgb16FinalRenderHooks<'a> {
    pub(crate) fn new(out: &'a mut dyn TiledOutputRgb16) -> Self {
        Self {
            hashing_out: HashingTiledOutputRgb16::new(out),
        }
    }
}

impl FinalRenderHooks for Rgb16FinalRenderHooks<'_> {
    fn label(&self) -> &'static str {
        "rgb16"
    }

    fn output_color_policy(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> aurastitch_core::color::ColorPolicy {
        let ldr_req = project.output.requested_ldr_profile();
        let resolved = aurastitch_core::color::resolve_output_profile(
            &ldr_req,
            project.output.format.as_str(),
            aurastitch_core::color::OutputPixelKind::Ldr,
        )
        .resolved;
        aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            resolved.as_str(),
            project.output.input_assume.as_str(),
        )
    }

    fn tonemap_policy(
        &self,
        project: &aurastitch_project::AuraProjectV1,
    ) -> (
        Option<aurastitch_core::hdr::ToneMapParams>,
        aurastitch_core::hdr::ToneMapApplicationMode,
    ) {
        (
            tonemap_from_project(&project.photometric),
            aurastitch_core::hdr::ToneMapApplicationMode::Full,
        )
    }

    fn metrics_backend(&self) -> &'static str {
        "phase-f"
    }

    fn supports_planar_mosaic(&self) -> bool {
        true
    }

    fn render_planar_mosaic(&mut self, args: PlanarRenderArgs<'_>) -> anyhow::Result<()> {
        aurastitch_core::mosaic::render_planar_mosaic_to_output_rgb16(
            args.images,
            args.image_sizes,
            args.canvas_from_image,
            args.planar_editor,
            args.masks,
            args.mask_behavior,
            args.blend,
            args.multiband_levels,
            u32::from(args.feather_radius),
            args.tile_size,
            args.color_policy,
            args.tile_filter,
            &mut self.hashing_out,
        )
        .map_err(anyhow::Error::from)
    }

    fn render_core(&mut self, args: CoreRenderArgs<'_>) -> anyhow::Result<()> {
        if let Some(filter) = args.tile_filter {
            aurastitch_core::final_render_quality::render_quality_to_output_rgb16_filtered(
                args.images,
                args.cameras,
                &args.params.editor,
                args.masks,
                args.params,
                &mut self.hashing_out,
                Some(args.exposure),
                args.seam,
                args.vignetting,
                filter,
            )
            .map_err(anyhow::Error::from)?;
        } else {
            aurastitch_core::final_render_quality::render_quality_to_output_rgb16(
                args.images,
                args.cameras,
                &args.params.editor,
                args.masks,
                args.params,
                &mut self.hashing_out,
                Some(args.exposure),
                args.seam,
                args.vignetting,
            )
            .map_err(anyhow::Error::from)?;
        }
        Ok(())
    }

    fn output_digest(&mut self) -> Option<String> {
        Some(self.hashing_out.digest_hex())
    }
}

/// Run the planar-mosaic early-return (formats that support it).
#[allow(clippy::too_many_arguments)]
fn run_planar_mosaic_early_return(
    pipeline: &mut Pipeline,
    hooks: &mut dyn FinalRenderHooks,
    project: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    masks: &BTreeMap<u32, MaskImage>,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
    stats: PipelineRunStats,
    mut timings: aurastitch_metrics::StageTimingsMs,
    cache_before: aurastitch_cache::CacheStats,
    started_at: Option<String>,
    t_total: Instant,
) -> anyhow::Result<FinalRenderResult> {
    let image_sizes: Vec<(u32, u32)> = images.iter().map(|i| (i.width(), i.height())).collect();
    let model = project.planar.transform_model;
    let (pairs, used_manual) = collect_planar_correspondences(project, images, masks)?;
    let ransac = planar_mosaic_ransac_config(model, used_manual);
    let pair_xforms =
        aurastitch_core::mosaic::estimate_planar_pair_transforms(model, &pairs, ransac);
    let ref_id = project.planar.reference_image_id.unwrap_or(0);
    let sol = aurastitch_core::mosaic::solve_planar_mosaic_v1(&image_sizes, ref_id, &pair_xforms)?;

    let mut planar_editor = project.editor.clone();
    if planar_editor.crop_rect.is_none() {
        planar_editor.output_width = sol.bounds.width_ceil().max(1);
        planar_editor.output_height = sol.bounds.height_ceil().max(1);
    }

    let color_policy = hooks.output_color_policy(project);
    let t_render = Instant::now();
    hooks.render_planar_mosaic(PlanarRenderArgs {
        images,
        image_sizes: &image_sizes,
        canvas_from_image: &sol.canvas_from_image,
        planar_editor: &planar_editor,
        masks,
        mask_behavior: project.photometric.mask_behavior.as_str(),
        blend: project.photometric.blend.as_str(),
        multiband_levels: project.photometric.multiband_levels,
        feather_radius: project.photometric.feather_radius,
        // The planar mosaic keeps its historical tile edge (the quality
        // render's tile-size invariance was verified, the mosaic's was not).
        tile_size: pipeline
            .final_render_env()
            .final_render_tile_size
            .unwrap_or(aurastitch_core::final_render_quality::SMALL_OUTPUT_FINAL_RENDER_TILE_SIZE)
            .max(1),
        color_policy,
        tile_filter,
    })?;
    timings.set("render_final_ms", t_render.elapsed().as_millis() as u64);
    timings.set("total_ms", t_total.elapsed().as_millis() as u64);

    let finished_at = now_rfc3339_utc();
    let cache_after = pipeline.cache.stats().clone();
    let memory_estimate = estimate_memory_bytes(images, planar_editor.output_size());
    let run_report = build_run_report(
        &cache_before,
        &cache_after,
        &stats,
        timings,
        started_at,
        finished_at,
        pipeline.final_render_env().metrics_enabled,
        memory_estimate,
    );
    Ok((
        planar_stub_metrics(project),
        Vec::new(),
        None,
        None,
        stats,
        run_report,
    ))
}

/// Run the blend-adapter flow (RGBA8 output sinks only).
#[allow(clippy::too_many_arguments)]
fn run_blend_adapter(
    pipeline: &Pipeline,
    hooks: &mut dyn FinalRenderHooks,
    project_path: &Path,
    project_dir: &Path,
    project_adjusted: &aurastitch_project::AuraProjectV1,
    images: &[image::DynamicImage],
    cameras: &[aurastitch_core::types::CameraPose],
    masks: &BTreeMap<u32, MaskImage>,
    exposure: &ExposureResult,
    seam: Option<&SeamMap>,
    vignetting: Option<&aurastitch_core::photometric::vignetting::VignettingResult>,
    viewpoint_plane_axis: &str,
    blend_sel: &str,
    stats: &mut PipelineRunStats,
) -> anyhow::Result<()> {
    let resolved = pipeline
        .plugins
        .blend_by_id_with_api(blend_sel, aurastitch_plugins::BLEND_ADAPTER_API_MAJOR)?;
    let plugin_sig = resolved
        .descriptor
        .cache_signature(resolved.negotiated_api_major);

    let adapters_cfg = load_adapters_config(project_path)?;
    let tool_pins = tool_pins_from_adapters_cfg(&adapters_cfg);

    #[derive(serde::Serialize)]
    struct BlendAdapterInputV1 {
        plugin_sig: String,
        image_sigs: Vec<(u32, String)>,
        editor_sig: String,
        cameras_sig: String,
        exposure_sig: String,
        seam_sig: Option<String>,
        vignetting_sig: Option<String>,
        pinned_tool_versions: BTreeMap<String, Option<String>>,
    }

    let seam_sig = if let Some(s) = seam {
        Some(sha256_hex_bytes(&encode_seam_map(s)?))
    } else {
        None
    };
    let vignetting_sig = if let Some(v) = vignetting {
        Some(stable_json_sha256_hex(v)?)
    } else {
        None
    };

    let mut pinned_tool_versions: BTreeMap<String, Option<String>> = BTreeMap::new();
    for &tool_id in resolved.descriptor.tool_ids {
        let pinned = tool_pins
            .get(tool_id)
            .and_then(|p| p.pinned_version.as_ref().map(|s| s.to_string()));
        pinned_tool_versions.insert(tool_id.to_string(), pinned);
    }

    let manifest = BlendAdapterInputV1 {
        plugin_sig: plugin_sig.clone(),
        image_sigs: image_sig_for_key(project_adjusted, images)?,
        editor_sig: stable_json_sha256_hex(&project_adjusted.editor)?,
        cameras_sig: stable_json_sha256_hex(&cameras)?,
        exposure_sig: stable_json_sha256_hex(exposure)?,
        seam_sig,
        vignetting_sig,
        pinned_tool_versions,
    };
    let input_key = aurastitch_cache::CacheKey::from_bytes(&crate::stable_json_bytes(&manifest)?);
    let scratch_dir = pipeline
        .cache
        .root_dir()
        .join("adapters")
        .join(sanitize_id_for_path(resolved.descriptor.id))
        .join(&input_key.0);

    let ctx = aurastitch_plugins::BlendAdapterContext {
        project_dir,
        images,
        cameras,
        editor: &project_adjusted.editor,
        masks,
        exposure: Some(exposure),
        seam,
        vignetting,
        viewpoint_plane_axis,
        scratch_dir: scratch_dir.as_path(),
        tool_pins: &tool_pins,
        allow_nondeterministic: adapters_cfg.allow_nondeterministic,
    };
    // Adapter run-lifetime ownership:
    // exclusive acquisition is REQUIRED — the error fails the adapter call
    // conservatively (contention is retryable; lock/open errors never run
    // unprotected). The guard is held through the plugin call; the adapter
    // outputs are returned in memory, so no scratch file is read after it.
    let _adapter_run_lock =
        crate::acquire_adapter_run_lock(&scratch_dir, crate::ADAPTER_RUN_LOCK_WAIT)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

    let out = match hooks.as_adapter_output() {
        Some(out) => out,
        None => anyhow::bail!("format {} cannot drive blend adapters", hooks.label()),
    };

    let mut rec = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resolved.plugin.blend_to_output(&ctx, out)
    })) {
        Ok(r) => r?,
        Err(_) => anyhow::bail!("blend adapter panicked (id={})", resolved.descriptor.id),
    };

    if rec.cache_signature.is_none() {
        rec.cache_signature = Some(plugin_sig);
    }
    if rec.capabilities.is_empty() {
        rec.capabilities = resolved
            .descriptor
            .capabilities
            .iter()
            .map(|s| (*s).to_string())
            .collect();
    }
    rec.input_digest_sha256 = Some(input_key.0.clone());
    // output digest attached after all writes.
    stats.plugin_runs.push(rec);
    Ok(())
}

/// Attach GPU stage diagnostics to the run report (ADR-0027 telemetry
/// contract + ADR-0029 addendum): the warp stage per its existing rule, and
/// the blend/fill/tonemap/dither/fused stage entries whenever the render
/// recorded them with anything to say (requested, used, or a
/// fallback/inapplicable reason) — a CPU-only render with no GPU story
/// stays lean. The fused slot (ADR-0031) is the only telemetry for the
/// default render's encode stage, which has no separable stage to carry it.
pub(crate) fn attach_gpu_reports(
    run_report: &mut aurastitch_metrics::RunReport,
    render_diag: &aurastitch_core::final_render_quality::QualityRenderDiagnostics,
) {
    let mut gpu_report = aurastitch_metrics::GpuRunReport::default();

    if let Some(g) = render_diag.gpu_warp.clone() {
        let should_include = g.requested || g.used || g.vram_cap_bytes.is_some();
        if should_include {
            let mut ws = aurastitch_metrics::GpuWarpSamplingReport {
                requested: g.requested,
                supported: g.supported,
                enabled: g.enabled,
                used: g.used,
                vram_cap_bytes: g.vram_cap_bytes,
                fallback_reason: g.fallback_reason.clone(),
                requested_device_id: g.requested_device_id.clone(),
                selected_device_id: g.selected_device_id.clone(),
                selected_device_name: g.selected_device_name.clone(),
                selected_backend: g.selected_backend.clone(),
                ..Default::default()
            };

            if let Some(d) = g.vram_decision {
                ws.vram_decision = Some(aurastitch_metrics::GpuWarpVramDecisionReport {
                    cap_bytes: d.cap_bytes,
                    overhead_bytes: d.overhead_bytes,
                    residency: match d.residency {
                        aurastitch_core::render::GpuWarpInputResidency::CacheAll => {
                            "cache_all".to_string()
                        }
                        aurastitch_core::render::GpuWarpInputResidency::StreamPerDispatch => {
                            "stream_per_dispatch".to_string()
                        }
                    },
                    within_budget: d.within_budget,
                    max_dispatch_pixels: d.max_dispatch_pixels,
                    effective_dispatch_pixels: d.effective_dispatch_pixels,
                    estimated_peak_bytes: d.estimated_peak_bytes,
                    cached_inputs_bytes: g.cached_inputs_bytes,
                    worst_streaming_input_bytes: g.worst_streaming_input_bytes,
                    per_dispatch_fixed_bytes: g.per_dispatch_fixed_bytes,
                    per_pixel_bytes: g.per_pixel_bytes,
                    requested_pixels: g.requested_pixels,
                });
            }

            if let Some(p) = g.parity {
                ws.parity = Some(aurastitch_metrics::GpuWarpParityReport {
                    enabled: p.enabled,
                    checked: p.checked,
                    tripped: p.tripped,
                    samples: p.samples,
                    max_abs: p.max_abs as f64,
                    mean_abs: p.mean_abs,
                    tolerance_max_abs: p.tolerance_max_abs as f64,
                    tolerance_mean_abs: p.tolerance_mean_abs,
                    rgb_alpha_edge_skips: p.rgb_alpha_edge_skips,
                });
            }

            gpu_report.warp_sampling = Some(ws);
        }
    }

    let stage_says_something = |requested: bool, used: bool, fallback_reason: &Option<String>| {
        requested || used || fallback_reason.is_some()
    };

    if let Some(b) = render_diag
        .gpu_blend
        .as_ref()
        .filter(|b| stage_says_something(b.requested, b.used, &b.fallback_reason))
    {
        gpu_report.blend = Some(aurastitch_metrics::GpuStageReport {
            requested: b.requested,
            supported: b.supported,
            enabled: b.enabled,
            used: b.used,
            // Blend has no fused arm: the multiband pyramid stage always
            // runs its own separable kernel (ADR-0029/0031).
            fused: false,
            tiles_gpu: b.tiles_gpu,
            tiles_cpu: b.tiles_cpu,
            fallback_reason: b.fallback_reason.clone(),
            requested_device_id: b.requested_device_id.clone(),
            selected_device_id: b.selected_device_id.clone(),
            selected_device_name: b.selected_device_name.clone(),
            selected_backend: b.selected_backend.clone(),
            multiband_levels: b.multiband_levels,
            fusion_multires: b.fusion_multires,
            max_work_tile: b.max_work_tile,
        });
    }

    let pixel_stage_report =
        |d: &aurastitch_core::final_render_quality::GpuPixelStageDiagnostics| {
            aurastitch_metrics::GpuStageReport {
                requested: d.requested,
                supported: d.supported,
                enabled: d.enabled,
                used: d.used,
                fused: d.fused,
                tiles_gpu: d.tiles_gpu,
                tiles_cpu: d.tiles_cpu,
                fallback_reason: d.fallback_reason.clone(),
                requested_device_id: d.requested_device_id.clone(),
                selected_device_id: d.selected_device_id.clone(),
                selected_device_name: d.selected_device_name.clone(),
                selected_backend: d.selected_backend.clone(),
                ..Default::default()
            }
        };
    if let Some(d) = render_diag
        .gpu_fill
        .as_ref()
        .filter(|d| stage_says_something(d.requested, d.used, &d.fallback_reason))
    {
        gpu_report.fill = Some(pixel_stage_report(d));
    }
    if let Some(d) = render_diag
        .gpu_tonemap
        .as_ref()
        .filter(|d| stage_says_something(d.requested, d.used, &d.fallback_reason))
    {
        gpu_report.tonemap = Some(pixel_stage_report(d));
    }
    if let Some(d) = render_diag
        .gpu_dither
        .as_ref()
        .filter(|d| stage_says_something(d.requested, d.used, &d.fallback_reason))
    {
        gpu_report.dither = Some(pixel_stage_report(d));
    }
    // The fused kernel as its own stage (ADR-0031): on the default render
    // (no tonemap, dither Off) this slot is the only GPU telemetry for the
    // encode — the separable tonemap/dither stages are inapplicable and
    // stay absent.
    if let Some(d) = render_diag
        .gpu_fused
        .as_ref()
        .filter(|d| stage_says_something(d.requested, d.used, &d.fallback_reason))
    {
        gpu_report.fused = Some(pixel_stage_report(d));
    }

    if gpu_report.warp_sampling.is_some()
        || gpu_report.blend.is_some()
        || gpu_report.fill.is_some()
        || gpu_report.tonemap.is_some()
        || gpu_report.dither.is_some()
        || gpu_report.fused.is_some()
    {
        run_report.gpu = Some(gpu_report);
    }
}

/// The single implementation of the final-render stage sequence shared by all
/// output formats.
///
/// Per-format behavior (output sink, in-core renderer entry point, blend
/// adapter support, color/tonemap policy, metrics backend) comes from
/// `hooks`; everything else is shared code.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_final_render_stages(
    pipeline: &mut Pipeline,
    hooks: &mut dyn FinalRenderHooks,
    project_path: &Path,
    project_input: &aurastitch_project::AuraProjectV1,
    ba_backend: aurastitch_core::ba_backend::BaBackend,
    cancel: Option<&AtomicBool>,
    mut on_progress: Option<&mut dyn FnMut(&'static str, f32)>,
    tile_filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>,
) -> anyhow::Result<FinalRenderResult> {
    let mut stats = PipelineRunStats::default();
    let mut timings = aurastitch_metrics::StageTimingsMs::default();
    let cache_before = pipeline.cache.stats().clone();
    let started_at = now_rfc3339_utc();
    let t_total = Instant::now();
    let project_dir: PathBuf = project_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let env = pipeline.final_render_env();

    let mut warnings: Vec<String> = Vec::new();

    let total_stages = 10;
    let mut stage_done = 0u32;

    check_cancel(cancel)?;
    progress(&mut on_progress, "load_images", stage_done, total_stages);
    let t = Instant::now();
    let (mut images, masks, bracket_groups, project_hash_refreshed, sensor_clipping) = pipeline
        .load_and_merge_images(&project_dir, project_input)
        .map_err(|e| wrap_stage_error("load_images", e))?;
    let project_remapped =
        pipeline.remap_project_for_brackets(&project_hash_refreshed, &bracket_groups);
    let project = &project_remapped;
    timings.set("load_images_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;

    // Memory-budget guard: fail fast on canvases that cannot fit the
    // configured RAM cap instead of allocating into an OOM mid-render.
    // (CLI HDR export paths run their own stricter per-format checks with
    // disk-backed outputs; this guards the pipeline render API itself.)
    if let Some(cap) = env.memory_budget_bytes {
        let (out_w, out_h) = project.editor.output_size();
        let decision = aurastitch_core::render::plan_memory_budget(
            aurastitch_core::render::MemoryBudgetRequest {
                threads: aurastitch_core::final_render_quality::default_render_threads() as u32,
                width: out_w,
                height: out_h,
                pixel_layout: aurastitch_core::render::RenderPixelLayout::Rgba8,
                requested_tile_size: env.tile_size_for(out_w, out_h),
                min_tile_size: 16,
                scratch_tiles: 12,
                prefer_spill_to_disk: false,
                cap_bytes: Some(cap),
            },
        );
        // This render path materializes the full canvas in the caller's
        // in-memory output; a decision that only fits by claiming
        // spill-to-disk is a failure here (the disk-backed output lives in
        // the CLI export paths, which run their own per-format checks).
        if !decision.within_budget || decision.spill_to_disk {
            anyhow::bail!(
                "final render memory cap too low for in-memory output: cap={} canvas={}x{} (needs ~{} MB); raise the cap or use a disk-backed export path",
                cap,
                out_w,
                out_h,
                (out_w as u64 * out_h as u64 * 4).saturating_add(8 * 1024 * 1024) / (1024 * 1024)
            );
        }
        tracing::info!(
            cap_bytes = decision.cap_bytes.unwrap_or(0),
            tile_size = decision.effective_tile_size,
            estimated_peak_bytes = decision.estimated_peak_bytes,
            "final render memory budget decision"
        );
    }

    // Planar/mosaic mode bypasses panorama BA/render stages.
    // Formats that never supported planar projects keep the panorama fallback.
    if project.stitch_mode == aurastitch_core::types::StitchMode::PlanarMosaic
        && hooks.supports_planar_mosaic()
    {
        return run_planar_mosaic_early_return(
            pipeline,
            hooks,
            project,
            &images,
            &masks,
            tile_filter,
            stats,
            timings,
            cache_before,
            started_at,
            t_total,
        );
    }

    check_cancel(cancel)?;
    progress(&mut on_progress, "observations", stage_done, total_stages);
    let t = Instant::now();
    let obs_schema = pipeline
        .compute_render_observations_schema(project, &images, &mut stats)
        .map_err(|e| wrap_stage_error("observations", e))?;
    timings.set("observations_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;

    check_cancel(cancel)?;
    progress(&mut on_progress, "bundle_adjust", stage_done, total_stages);
    let t = Instant::now();
    let (ba, _placement) = pipeline
        .compute_bundle_adjust_with_images(
            project,
            &obs_schema,
            ba_backend,
            &mut stats,
            Some(&images),
        )
        .map_err(|e| wrap_stage_error("bundle_adjust", e))?;
    let cameras = ba.cameras.clone();
    timings.set("ba_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;

    // F4: Straightening. A failing straightening solve must not silently drop
    // the rotation; surface it as a run-report warning instead.
    let mut project_adjusted = project.clone();
    if let Some(constraints) = render_time_straighten_constraints(project) {
        match aurastitch_core::ba::compute_straightening_rotation_angles_v2(
            &obs_schema,
            &cameras,
            constraints,
        ) {
            Ok((p, r)) => {
                project_adjusted.editor.global_pitch_deg = p;
                project_adjusted.editor.global_roll_deg = r;
            }
            Err(e) => warnings.push(format!(
                "straightening failed; rendered without straightening rotation: {e}"
            )),
        }
    }

    // F6: Diagnostics
    let track_diagnostics =
        aurastitch_core::ba::compute_track_diagnostics_v2(&obs_schema, &cameras).ok();

    check_cancel(cancel)?;
    progress(&mut on_progress, "exposure", stage_done, total_stages);
    let t = Instant::now();
    let exposure = pipeline
        .compute_exposure(
            &project_adjusted,
            &images,
            &cameras,
            &masks,
            &sensor_clipping,
            &mut stats,
        )
        .map_err(|e| wrap_stage_error("exposure", e))?;
    // Opt-in EMoR response fit: linearizes the inputs
    // and replaces the exposure/vignetting results when the project sets
    // photometric.response="emor"; a no-op otherwise.
    let (exposure, vignetting_from_fit, bake_sig) = pipeline
        .apply_response_fit_stage(
            &project_adjusted,
            &mut images,
            &cameras,
            &masks,
            &sensor_clipping,
            &obs_schema,
            exposure,
            cancel,
            &mut stats,
        )
        .map_err(|e| wrap_stage_error("response_fit", e))?;
    // Later stages are keyed on the pixels they receive, not on the file.
    let mut stage_project = project_adjusted.clone();
    if let Some(sig) = &bake_sig {
        mark_images_changed(&mut stage_project, "response", sig);
    }
    timings.set("exposure_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;

    check_cancel(cancel)?;
    progress(&mut on_progress, "vignetting", stage_done, total_stages);
    let vignetting = match vignetting_from_fit {
        Some(v) => Some(v),
        None => pipeline.compute_vignetting(
            &stage_project,
            &images,
            &cameras,
            &masks,
            &sensor_clipping,
            &exposure,
            &obs_schema,
            &mut stats,
        )?,
    };
    stage_done += 1;

    check_cancel(cancel)?;
    progress(
        &mut on_progress,
        "chromatic_aberration",
        stage_done,
        total_stages,
    );
    if let Some(by) = pipeline.compute_chromatic_aberration(
        &stage_project,
        &images,
        &cameras,
        &obs_schema,
        &mut stats,
    )? {
        let input_decode = match project_adjusted.output.input_assume.as_str() {
            "linear" => aurastitch_core::color::InputDecodePolicy::AssumeLinear,
            _ => aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        };
        images = apply_ca_to_images(&images, &cameras, &obs_schema, &by, input_decode);
        mark_images_changed(&mut stage_project, "ca", &stable_json_sha256_hex(&by)?);
    }
    stage_done += 1;

    check_cancel(cancel)?;
    progress(&mut on_progress, "localwarp", stage_done, total_stages);
    let t = Instant::now();
    let localwarp = pipeline.compute_localwarp_mesh(
        &stage_project,
        &images,
        &cameras,
        &masks,
        &exposure,
        &mut stats,
    )?;
    timings.set("localwarp_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;

    check_cancel(cancel)?;
    progress(&mut on_progress, "deghost", stage_done, total_stages);
    let t = Instant::now();
    let deghost = pipeline.compute_deghost_bias(
        &stage_project,
        &images,
        &cameras,
        &masks,
        &exposure,
        localwarp.as_ref(),
        &mut stats,
    )?;
    timings.set("deghost_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;

    check_cancel(cancel)?;
    progress(&mut on_progress, "seam", stage_done, total_stages);
    let t = Instant::now();
    let seam = pipeline.compute_seam(
        &project_dir,
        &stage_project,
        &images,
        &cameras,
        &masks,
        &exposure,
        localwarp.as_ref(),
        deghost.as_ref(),
        &mut stats,
        &mut warnings,
    )?;
    timings.set("seam_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;

    let blend_sel = project_adjusted.photometric.blend.trim().to_string();
    let use_blend_adapter = blend_sel.starts_with("blend:");
    let (blend, multiband_levels) = if use_blend_adapter {
        if !hooks.supports_blend_adapters() {
            // Blend adapters can only drive RGBA8 sinks; failing loudly beats
            // silently substituting an in-core blend mode.
            anyhow::bail!(
                "blend adapter '{blend_sel}' is not supported for this output format; \
                 use an 8-bit RGBA output or an in-core blend mode"
            );
        }
        // Blend adapters bypass the in-core blender selection; keep a conservative
        // default for other stages that read `QualityRenderParams`.
        (
            aurastitch_core::final_render_quality::BlendMode::Multiband,
            project_adjusted.photometric.multiband_levels,
        )
    } else {
        match blend_sel.as_str() {
            "feather" | "linear" => (
                aurastitch_core::final_render_quality::BlendMode::Feather,
                None,
            ),
            "gradient" => (
                aurastitch_core::final_render_quality::BlendMode::GradientSeam,
                None,
            ),
            _ => (
                aurastitch_core::final_render_quality::BlendMode::Multiband,
                project_adjusted.photometric.multiband_levels,
            ),
        }
    };
    let blend = if use_blend_adapter {
        blend
    } else {
        automatic_blend_mode(&project_adjusted, blend, &exposure, deghost.as_ref())
    };
    let color_policy = hooks.output_color_policy(&project_adjusted);
    // ADR-0012: exposure fusion auto-enables on high-DR inputs.
    let exposure_fusion = aurastitch_core::photometric::high_dr::exposure_fusion_effective(
        project_adjusted.photometric.exposure_fusion,
        project_adjusted.photometric.exposure_fusion_auto,
        &images,
    );
    let view_transform = view_transform_from_project(
        &project_dir,
        &project_adjusted,
        color_policy.output,
        &images,
        &exposure.gains,
        &sensor_clipping,
        blend,
        exposure_fusion,
    );
    // Zero-overlap forces a seam even when disabled (shared core helper, keeps
    // this path consistent with the core render entry point).
    let seam_enable = aurastitch_core::final_render_quality::seam_enabled_from_str(
        project_adjusted.photometric.zero_overlap,
        blend,
        &project_adjusted.photometric.seam,
    );
    let seam_mode = match project_adjusted.photometric.seam_mode.as_str() {
        "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
        _ => aurastitch_core::final_render_quality::SeamMode::Simple,
    };
    let mask_behavior = match project_adjusted.photometric.mask_behavior.as_str() {
        "seam_only" => aurastitch_core::final_render_quality::MaskBehavior::SeamOnly,
        _ => aurastitch_core::final_render_quality::MaskBehavior::Transparent,
    };

    let mut patches = project_adjusted.patches.clone();
    resolve_external_patch_assets(&project_dir, &mut patches);

    let (tonemap, tonemap_mode) = hooks.tonemap_policy(&project_adjusted);
    let params = aurastitch_core::final_render_quality::QualityRenderParams {
        render_threads:
            aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: project_adjusted.editor.clone(),
        masks: masks.clone(),
        mask_behavior,
        tile_size: {
            let (out_w, out_h) = project_adjusted.editor.output_size();
            env.tile_size_for(out_w, out_h)
        },
        gpu: env.gpu_enabled,
        gpu_device_id: pipeline.resolved_gpu_device_id(),
        vram_cap_bytes: env.gpu_vram_budget_bytes,
        seam: seam_enable,
        seam_mode,
        seam_params: aurastitch_core::seam::SeamParams {
            priority_weight: project_adjusted.photometric.seam_priority_weight,
            smoothness_weight: project_adjusted.photometric.seam_smoothness_weight,
            levels: project_adjusted.photometric.seam_levels,
            mincut_band: project_adjusted.photometric.seam_mincut_band,
            precision_log2: project_adjusted.photometric.seam_precision,
            init: project_adjusted.photometric.seam_init,
            mask_seam_only: project_adjusted.photometric.mask_behavior == "seam_only",
        },
        priorities: Some(project_adjusted.images.iter().map(|i| i.priority).collect()),
        // per-image Blend Priority: only the crossfade
        // (seam finding off) consults it.
        blend_priorities: Some(
            project_adjusted
                .images
                .iter()
                .map(|i| i.blend_priority)
                .collect::<Vec<_>>(),
        ),
        blend,
        multiband_levels,
        feather_radius: project_adjusted.photometric.feather_radius,
        exposure_fusion,
        exposure_fusion_sigma: project_adjusted.photometric.exposure_fusion_sigma,
        exposure_fusion_algorithm: project_adjusted.photometric.exposure_fusion_algorithm,
        // Fusion-single is inert on bracketed projects (merged bracket
        // planes already carry the exposure spread).
        exposure_fusion_single: project_adjusted.fusion_single_effective(),
        zero_overlap: project_adjusted.photometric.zero_overlap,
        color_policy,
        view_transform,
        localwarp: localwarp.clone(),
        hole_fill: hole_fill_from_project(&project_adjusted.photometric),
        vignetting: vignetting.clone(),
        viewpoint_plane_axis: project_adjusted
            .optimize
            .as_ref()
            .map(|o| o.viewpoint_plane_axis.clone())
            .unwrap_or_else(|| "z".to_string()),
        parallax: project_adjusted.parallax.clone(),
        patches,
        tonemap,
        tonemap_mode,
        // 8-bit output dither; Off (default) is byte-identical.
        dither: project_adjusted.output.dither,
    };

    check_cancel(cancel)?;
    progress(&mut on_progress, "render_final", stage_done, total_stages);
    let t = Instant::now();

    let mut render_diag =
        aurastitch_core::final_render_quality::QualityRenderDiagnostics::default();

    let adapter_ran = if use_blend_adapter {
        if tile_filter.is_some() {
            anyhow::bail!("blend adapters do not support tile-filtered rendering/resume mode");
        }
        run_blend_adapter(
            pipeline,
            hooks,
            project_path,
            &project_dir,
            &stage_project,
            &images,
            &cameras,
            &masks,
            &exposure,
            seam.as_ref(),
            vignetting.as_ref(),
            params.viewpoint_plane_axis.as_str(),
            blend_sel.as_str(),
            &mut stats,
        )?;
        true
    } else {
        // Sub-stage progress (ux-review follow-up): map in-core tile
        // completion onto the render_final stage's fraction of the overall
        // bar. Stage id and stage boundaries stay unchanged; only `p` moves
        // inside the render_final band (see DECISIONS.md ADR-0035).
        let total_stages_f = total_stages.max(1) as f32;
        let stage_base = stage_done;
        let mut tile_progress = on_progress.as_mut().map(|cb| {
            move |done: usize, total: usize| {
                let frac = if total > 0 {
                    (done as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                cb("render_final", (stage_base as f32 + frac) / total_stages_f);
            }
        });
        let args = CoreRenderArgs {
            images: &images,
            cameras: &cameras,
            params: &params,
            masks: &masks,
            exposure: &exposure,
            seam: seam.as_ref(),
            vignetting: vignetting.as_ref(),
            tile_filter,
            diag: &mut render_diag,
            tile_progress: tile_progress
                .as_mut()
                .map(|f| f as &mut dyn FnMut(usize, usize)),
        };
        let result = hooks.render_core(args);
        if hooks.wraps_render_errors() {
            result.map_err(|e| wrap_stage_error("render_final", e))?;
        } else {
            result?;
        }
        false
    };

    // Attach final output digest to the most recent blend adapter run record (if any).
    if adapter_ran {
        if let Some(last) = stats.plugin_runs.last_mut() {
            if matches!(last.kind, aurastitch_metrics::PluginRunKind::BlendAdapter) {
                last.output_digest_sha256 = hooks.output_digest();
            }
        }
    }
    timings.set("render_final_ms", t.elapsed().as_millis() as u64);
    stage_done += 1;
    progress(&mut on_progress, "done", stage_done, total_stages);
    timings.set("total_ms", t_total.elapsed().as_millis() as u64);
    let finished_at = now_rfc3339_utc();
    let cache_after = pipeline.cache.stats().clone();
    let memory_estimate = estimate_memory_bytes(&images, project_adjusted.editor.output_size());
    let mut run_report = build_run_report(
        &cache_before,
        &cache_after,
        &stats,
        timings,
        started_at,
        finished_at,
        env.metrics_enabled,
        memory_estimate,
    );
    run_report.post_process = Some(export_post_process_report(&project_adjusted.photometric));
    if !warnings.is_empty() {
        run_report.warnings = warnings;
    }

    attach_gpu_reports(&mut run_report, &render_diag);

    let observation_count: u32 = obs_schema.observations.len() as u32;
    let mut metrics = aurastitch_core::metrics::StitchMetrics {
        backend: hooks.metrics_backend().to_string(),
        detector: project_adjusted
            .stitch_params
            .as_ref()
            .map(|p| {
                aurastitch_core::alignment::features::detector_metrics_label(
                    p.feature_detector.as_str(),
                )
            })
            .unwrap_or_else(|| "akaze".to_string()),
        projection: project_adjusted.editor.projection.as_str().to_string(),
        input_images: project_adjusted.images.len(),
        warnings: Vec::new(),
        lens: Vec::new(),
        exif: Vec::new(),
        reprojection: aurastitch_core::metrics::ReprojectionStats {
            mean_px: track_diagnostics
                .as_ref()
                .map(|t| {
                    if t.is_empty() {
                        0.0
                    } else {
                        t.iter().map(|d| d.mean_error_px).sum::<f64>() / (t.len() as f64)
                    }
                })
                .unwrap_or(0.0),
            median_px: 0.0,
            points: observation_count,
        },
        tracks: track_diagnostics.clone(),
        optimizer_report: None,
        timings: aurastitch_core::metrics::StitchTimings {
            exif_ms: 0,
            decode_ms: 0,
            stitch_ms: 0,
            total_ms: 0,
        },
    };

    // Rebuild the graph from the pre-BA observation schema (the same tracks the
    // bundle adjustment actually consumed) instead of re-running feature
    // detection/matching on the CA-modified images above. Errors are logged so
    // a report failure is never fully silent.
    let graph = obs_schema.to_graph();
    match graph.generate_optimizer_report(&cameras) {
        Ok(report) => metrics.optimizer_report = Some(report),
        Err(e) => tracing::warn!("optimizer report generation failed: {e}"),
    }

    Ok((metrics, cameras, Some(exposure), seam, stats, run_report))
}

#[cfg(test)]
mod tests {
    use super::attach_gpu_reports;
    use aurastitch_core::final_render_quality::{
        GpuPixelStageDiagnostics, GpuWarpDiagnostics, QualityRenderDiagnostics,
    };

    #[test]
    fn output_digest_ignores_tile_write_order() {
        // The u8 render writes tiles from a worker pool (ADR-0038); the
        // digest must depend on the pixels, not on which tile landed first.
        use aurastitch_core::render::{InMemoryTiledOutput, TiledOutput};
        let tiles: [(u32, u32, [u8; 16]); 2] = [(0, 0, [1; 16]), (2, 0, [7; 16])];
        let digest = |order: &[usize]| {
            let mut inner = InMemoryTiledOutput::default();
            let mut out = super::HashingTiledOutput::new(&mut inner);
            out.init(4, 2).unwrap();
            for &i in order {
                let (x, y, px) = tiles[i];
                out.write_tile_rgba8(x, y, 2, 2, &px).unwrap();
            }
            out.digest_hex()
        };
        assert_eq!(digest(&[0, 1]), digest(&[1, 0]));

        let mut inner = InMemoryTiledOutput::default();
        let mut out = super::HashingTiledOutput::new(&mut inner);
        out.init(4, 2).unwrap();
        out.write_tile_rgba8(0, 0, 2, 2, &[1; 16]).unwrap();
        out.write_tile_rgba8(2, 0, 2, 2, &[8; 16]).unwrap();
        assert_ne!(out.digest_hex(), digest(&[0, 1]), "pixels must matter");
    }

    #[test]
    fn fused_diagnostics_map_to_the_fused_slot() {
        // ADR-0031 default-render shape: only the fused slot has a story
        // (the encode fused into the kernel; no separable tonemap/dither
        // stage is applicable), so the run report carries exactly that.
        let diag = QualityRenderDiagnostics {
            gpu_fused: Some(GpuPixelStageDiagnostics {
                requested: true,
                supported: true,
                enabled: true,
                used: true,
                fused: true,
                selected_device_id: Some("metal:apple-m1".to_string()),
                tiles_gpu: 6,
                tiles_cpu: 0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut report = aurastitch_metrics::RunReport::new();
        attach_gpu_reports(&mut report, &diag);

        let gpu = report
            .gpu
            .as_ref()
            .expect("fused-only render still has a GPU story");
        let fused = gpu.fused.as_ref().expect("fused slot attached");
        assert!(fused.requested);
        assert!(fused.used);
        assert!(fused.fused, "the dedicated slot is definitionally fused");
        assert_eq!(fused.tiles_gpu, 6);
        assert_eq!(fused.selected_device_id.as_deref(), Some("metal:apple-m1"));
        assert!(gpu.warp_sampling.is_none());
        assert!(gpu.blend.is_none());
        assert!(gpu.fill.is_none());
        assert!(gpu.tonemap.is_none());
        assert!(gpu.dither.is_none());
    }

    #[test]
    fn separable_slots_carry_the_fused_marker_and_lean_renders_stay_lean() {
        // When the fused kernel also covered the tonemap work, the tonemap
        // slot's `fused` marker rides along. An all-CPU render with nothing
        // to say attaches no GPU section at all.
        let diag = QualityRenderDiagnostics {
            gpu_warp: Some(GpuWarpDiagnostics {
                requested: true,
                used: true,
                ..Default::default()
            }),
            gpu_tonemap: Some(GpuPixelStageDiagnostics {
                requested: true,
                supported: true,
                enabled: true,
                used: true,
                fused: true,
                tiles_gpu: 3,
                tiles_cpu: 0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut report = aurastitch_metrics::RunReport::new();
        attach_gpu_reports(&mut report, &diag);
        let gpu = report.gpu.as_ref().unwrap();
        let tonemap = gpu.tonemap.as_ref().expect("tonemap slot attached");
        assert!(tonemap.used);
        assert!(tonemap.fused, "per-stage fused marker is mapped verbatim");
        assert!(gpu.fused.is_none(), "no fused diagnostics, no fused slot");

        let cpu_only = QualityRenderDiagnostics {
            gpu_fused: Some(GpuPixelStageDiagnostics {
                requested: false,
                used: false,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut report = aurastitch_metrics::RunReport::new();
        attach_gpu_reports(&mut report, &cpu_only);
        assert!(
            report.gpu.is_none(),
            "a CPU render with no GPU story stays lean"
        );
    }
}
