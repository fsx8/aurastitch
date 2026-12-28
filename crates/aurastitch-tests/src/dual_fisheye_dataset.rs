//! Dual-fisheye / one-shot-360 dataset gate: the committed stacked
//! side-by-side source (`dual-fisheye-oneshot`) must split through
//! `DualFisheyeProcessor` + `Oneshot360Config` (the serde config path) into
//! two eyes that are byte-exact against the committed expected renders, with
//! the documented flip/mask/orientation conventions intact — and the split
//! eyes must then SOLVE (one-shot rig solve: poses from the rig geometry,
//! overlap-ring control points only corroborate) and RENDER as a full
//! 360°x180° equirectangular panorama through the real quality renderer.
//!
//! Honesty notes (what this gate does and does not prove):
//! - The rig prior IS the ground truth here (yaw 0/180 known by
//!   construction); the gate pins that the solve reproduces it exactly and
//!   does not silently claim ring control points: for an exact-180°-fov rig
//!   the plausible shared band degenerates to the boundary ring, so
//!   `solved_from` must be `RigPrior` with zero control points.
//! - The rendered coverage is bounded by rig GEOMETRY, not by the solve: the
//!   auto mask's full-include circle sits at `mask_radius_ratio`·H (θ ≈ 86.4°
//!   for ratio 0.48), so a band around the seam great circle keeps only the
//!   mask's soft-edge partial weights toward the rim and the geometric ring
//!   itself has no data from either eye. The gate pins that measured
//!   coverage, content at all four cardinal longitudes, and per-eye placement
//!   error — the physical seam/CP co-visibility a normal stitch would measure
//!   does not exist for this fixture.
//! - The committed fixture renders 256px eyes; resolution-sensitive stage
//!   inputs are most forgiving at that scale. The optional `pipeline_scale`
//!   section rebuilds the SAME rig at rig resolution and pins the CLI-path
//!   stage set (seam on/simple, multiband, feather 0, exposure gains) so the
//!   pipeline render cannot lose content the fixture path keeps (the
//!   historical auto-mask soft-edge loss).

use crate::datasets::{ensure_parent, DatasetPaths};
use anyhow::Context as _;
use aurastitch_core::alignment::dual_fisheye::{DualFisheyeProcessor, Oneshot360Config};
use aurastitch_core::alignment::{solve_oneshot_rig, OneshotSolveConfig, OneshotSolvedFrom};
use aurastitch_core::render::{
    bearing_from_pixel, camera_rotation_matrix, InMemoryTiledOutput, MaskImage, TiledOutput as _,
};
use image::GenericImageView as _;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
pub struct DualFisheyeDatasetConfig {
    version: u32,
    /// Stacked source image path (relative to the dataset dir).
    source: String,
    /// The one-shot-360 import config, deserialized through the real
    /// `Oneshot360Config` serde surface.
    oneshot: Oneshot360Config,
    expect: DualFisheyeExpect,
    /// Rig-solve gate (poses from geometry, ring gate honest).
    solve: DualFisheyeSolveExpect,
    /// Full-360 render gate (real quality renderer over the solved poses).
    render: DualFisheyeRenderExpect,
    /// Optional pipeline-scale render gate (see
    /// [`DualFisheyePipelineScaleExpect`]).
    #[serde(default)]
    pipeline_scale: Option<DualFisheyePipelineScaleExpect>,
}

#[derive(Debug, Clone, Deserialize)]
struct DualFisheyeExpect {
    /// Committed expected front-eye render (relative to the dataset dir).
    front_expected: String,
    /// Committed expected back-eye render. The processor flips the back eye
    /// horizontally (`flip_back_horizontally`), so the gate compares the
    /// extracted back against the horizontal flip of this file.
    back_expected: String,
    expected_overlap_min_deg: f32,
    /// Auto-mask polarity is the exclude convention (value = exclude
    /// weight): the included center must be at (or below) the max value and
    /// the excluded corner at (or above) the min value.
    mask_center_max_value: u8,
    mask_corner_min_value: u8,
}

#[derive(Debug, Clone, Deserialize)]
struct DualFisheyeSolveExpect {
    detector: String,
    /// Yaw separation the rig prior must produce (wrapped to 0..=180).
    prior_separation_deg: f64,
    /// Expected provenance for this rig (`rig_prior` for an exact-180°-fov
    /// rig: no physically plausible ring band, no control points).
    solved_from: String,
    /// Expected ring control points (0: the degenerate band prunes all).
    max_ring_control_points: usize,
}

#[derive(Debug, Clone, Deserialize)]
struct DualFisheyeRenderExpect {
    canvas_width: u32,
    canvas_height: u32,
    /// Overall covered (alpha > 0) fraction of the canvas. Bounded above by
    /// the rig geometry: the auto mask excludes a band around the seam great
    /// circle that neither eye can see.
    min_coverage_fraction: f64,
    /// Covered fraction required inside each cardinal window (lon centers
    /// 0/90/180/270, the lat band below). This is the actual "full 360"
    /// claim: content at every compass direction, not just the two eye
    /// centers.
    min_cardinal_window_fraction: f64,
    /// Cardinal window half-width in longitude degrees and its latitude band.
    cardinal_window_lon_half_width_deg: f64,
    cardinal_lat_min_deg: f64,
    cardinal_lat_max_deg: f64,
    /// Per-eye placement check: canvas content at the solved-geometry
    /// location must match the eye pixel (mean abs diff over sampled px).
    placement_samples_per_axis: u32,
    placement_max_mean_abs_diff: f64,
    /// Fraction of sampled placement px allowed to be uncovered.
    placement_max_miss_fraction: f64,
}

/// Pipeline-scale (CLI-path) render gate. The committed fixture renders
/// 256px eyes, where resolution-sensitive stage inputs are at their most
/// forgiving; a real one-shot rig feeds 2K+ eyes through the CLI/pipeline
/// quality render (seam on/simple, multiband blend, feather 0, exposure
/// gains on — the project default stage set). This gate rebuilds the SAME
/// rig at `eye_size` and pins the rendered coverage of that path, so a
/// stage/input that only loses content at rig resolution cannot hide behind
/// the small fixture (the historical case: the auto mask's fixed-width soft
/// edge hard-excluded the rim annulus at 2048px and cost ~12% of the canvas
/// while the 256px gate stayed at 98.45%).
#[derive(Debug, Clone, Deserialize)]
struct DualFisheyePipelineScaleExpect {
    /// Eye resolution (square) of the rebuilt rig source.
    eye_size: u32,
    canvas_width: u32,
    canvas_height: u32,
    /// Coverage floor for the pipeline-scale render (measured band + margin).
    min_coverage_fraction: f64,
    /// Cardinal-window floor at pipeline scale (same window geometry as the
    /// fixture-scale render gate).
    min_cardinal_window_fraction: f64,
    cardinal_window_lon_half_width_deg: f64,
    cardinal_lat_min_deg: f64,
    cardinal_lat_max_deg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DualFisheyeSplitBaseline {
    version: u32,
    expected_overlap_degrees: f32,
    front_crop_applied: bool,
    back_crop_applied: bool,
    front_eye_width: u32,
    front_eye_height: u32,
    back_eye_width: u32,
    back_eye_height: u32,
    /// Solve provenance (expected "rig_prior" for this rig).
    solved_from: String,
    ring_control_points: usize,
    /// Measured render metrics (baseline-checked with tolerances).
    render_coverage_fraction: f64,
    render_placement_mean_abs_diff: f64,
    render_placement_miss_fraction: f64,
    /// Pipeline-scale (CLI-path) render coverage; `None` when the dataset
    /// config carries no `pipeline_scale` section.
    #[serde(default)]
    pipeline_scale_coverage_fraction: Option<f64>,
}

fn check_same_pixels(
    got: &image::DynamicImage,
    expected: &image::DynamicImage,
    what: &str,
) -> anyhow::Result<()> {
    let got = got.to_rgb8();
    let expected = expected.to_rgb8();
    anyhow::ensure!(
        got.dimensions() == expected.dimensions(),
        "{what}: dimension mismatch got {:?} expected {:?}",
        got.dimensions(),
        expected.dimensions()
    );
    anyhow::ensure!(
        got.as_raw() == expected.as_raw(),
        "{what}: pixels differ (byte-exact split expected)"
    );
    Ok(())
}

/// Inverse of the renderer's spherical base-output mapping
/// (`world_dir_for_base_output`, default settings, no offsets): lon =
/// (u-0.5)·2π, lat = (0.5−v)·π.
fn spherical_world_dir_to_pixel(dir: &nalgebra::Vector3<f64>, w: u32, h: u32) -> (i64, i64) {
    let lon = dir.x.atan2(dir.z);
    let lat = dir.y.clamp(-1.0, 1.0).asin();
    let u = lon / std::f64::consts::TAU + 0.5;
    let v = 0.5 - lat / std::f64::consts::PI;
    let px = (u * (w.max(2) - 1) as f64).round() as i64;
    let py = (v * (h.max(2) - 1) as f64).round() as i64;
    (px.clamp(0, (w - 1) as i64), py.clamp(0, (h - 1) as i64))
}

/// Covered fraction (alpha > 0) inside one cardinal window: lon centers
/// ±`lon_half_width_deg` around `lon_center_deg`, lat band
/// [`lat_min_deg`, `lat_max_deg`], sampled on a fixed 24x24 grid.
fn cardinal_window_covered_fraction(
    canvas: &image::RgbaImage,
    rw: u32,
    rh: u32,
    lon_center_deg: f64,
    lon_half_width_deg: f64,
    lat_min_deg: f64,
    lat_max_deg: f64,
) -> f64 {
    let mut covered = 0usize;
    let mut total = 0usize;
    let lon_half = lon_half_width_deg.to_radians();
    let lat_min = lat_min_deg.to_radians();
    let lat_max = lat_max_deg.to_radians();
    let steps = 24usize;
    for i in 0..steps {
        let lon = (lon_center_deg.to_radians() - lon_half)
            + (2.0 * lon_half) * (i as f64 + 0.5) / steps as f64;
        for j in 0..steps {
            let lat = lat_min + (lat_max - lat_min) * (j as f64 + 0.5) / steps as f64;
            let dir =
                nalgebra::Vector3::new(lat.cos() * lon.sin(), lat.sin(), lat.cos() * lon.cos());
            let (px, py) = spherical_world_dir_to_pixel(&dir, rw, rh);
            total += 1;
            if canvas.get_pixel(px as u32, py as u32).0[3] > 0 {
                covered += 1;
            }
        }
    }
    covered as f64 / total.max(1) as f64
}

/// Pipeline-scale (CLI-path) render gate: rebuild the SAME rig at `scale.eye_size`
/// through the deterministic fixture generator, then render through the
/// pipeline's default quality stage set (seam on/simple with the project
/// priorities, multiband blend, feather 0, exposure gains on — the CLI
/// project defaults). Returns the measured coverage fraction.
///
/// Rationale: the committed fixture's 256px eyes are the most forgiving
/// input a resolution-sensitive stage input can get (the auto mask's soft
/// edge covered the whole shaved annulus there by accident of scale). This
/// gate pins the path the CLI actually runs at rig resolution, so input-level
/// content loss cannot hide behind the small fixture.
fn run_pipeline_scale_gate(
    ds: &DatasetPaths,
    scale: &DualFisheyePipelineScaleExpect,
    params: &aurastitch_core::alignment::dual_fisheye::DualFisheyeParams,
    solve_cfg: &OneshotSolveConfig,
    artifacts_dir: &std::path::Path,
) -> anyhow::Result<f64> {
    use aurastitch_core::final_render_quality::{
        self, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
    };
    use aurastitch_core::photometric::exposure::{
        CpuExposureCompensator, ExposureCompParams, ExposureCompStrength, ExposureCompensator,
        ExposureContext, ExposureMode,
    };
    use aurastitch_core::seam::{
        optimum::OptimumSeamFinder, SeamContext, SeamFinder as _, SeamParams,
    };

    // Deterministic rig source at pipeline scale (same generator as the
    // committed fixture, size parameterized; hash texture, no RNG).
    let front = crate::synthetic_photo::render_shot(
        &crate::synthetic_photo::oneshot360_eye_spec_sized(0.0, scale.eye_size),
        0,
    );
    let back = crate::synthetic_photo::render_shot(
        &crate::synthetic_photo::oneshot360_eye_spec_sized(180.0, scale.eye_size),
        0,
    );
    let mut source = image::RgbImage::new(front.width() * 2, front.height());
    for (x, y, px) in front.enumerate_pixels() {
        source.put_pixel(x, y, *px);
    }
    let ew = front.width();
    for (x, y, px) in back.enumerate_pixels() {
        source.put_pixel(ew + x, y, *px);
    }
    // The processor consumes a file path (content-sniffed ingest); the scale
    // source rides in the artifacts dir as a diagnostic.
    let source_path = artifacts_dir.join("pipeline_scale_source.png");
    source
        .save(&source_path)
        .with_context(|| format!("{}: write pipeline-scale source", ds.name))?;
    let import = DualFisheyeProcessor::process(&source_path, params)
        .map_err(|e| anyhow::anyhow!("{}: pipeline-scale split failed: {e}", ds.name))?;
    anyhow::ensure!(
        import.front_image.width() == scale.eye_size
            && import.front_image.height() == scale.eye_size,
        "{}: pipeline-scale split produced {}px eyes, expected {}",
        ds.name,
        import.front_image.width(),
        scale.eye_size
    );

    let eyes = vec![import.front_image.clone(), import.back_image.clone()];
    let rig = solve_oneshot_rig(&eyes, params, solve_cfg)
        .map_err(|e| anyhow::anyhow!("{}: pipeline-scale rig solve failed: {e}", ds.name))?;

    let mut masks: BTreeMap<u32, MaskImage> = BTreeMap::new();
    if let Some(m) = &import.front_mask {
        masks.insert(
            0,
            MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(m.clone())),
        );
    }
    if let Some(m) = &import.back_mask {
        masks.insert(
            1,
            MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(m.clone())),
        );
    }

    let editor = aurastitch_core::panorama::EditorState {
        global_yaw_deg: 0.0,
        global_pitch_deg: 0.0,
        global_roll_deg: 0.0,
        projection: aurastitch_core::Projection::Spherical,
        projection_settings: Default::default(),
        crop_rect: None,
        view_offset_u: 0.0,
        view_offset_v: 0.0,
        output_width: scale.canvas_width,
        output_height: scale.canvas_height,
        rectilinear_hfov_deg: Some(90.0),
    };

    // Exposure gains exactly as the pipeline's exposure stage computes them
    // (strength On / scalar mode are the project defaults; sample geometry is
    // the pipeline's pinned 32/2000/0.01).
    let exp_ctx = ExposureContext {
        images: &eyes,
        cameras: &rig.cameras,
        masks: &masks,
        projection: editor.projection,
        params: &ExposureCompParams {
            strength: ExposureCompStrength::On,
            mode: ExposureMode::Scalar,
            reference_image_idx: None,
            saturation_threshold: 0.999,
            per_image_gains: BTreeMap::new(),
        },
        image_group_ids: None,
        sample_grid: 32,
        samples_per_edge: 2000,
        overlap_threshold: 0.01,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        viewpoint_plane_axis: "z".to_string(),
        excluded_images: None,

        sensor_clip_levels: None,

        sensor_clipping: None,
    };
    let exposure = CpuExposureCompensator
        .compute_gains(&exp_ctx)
        .map_err(|e| anyhow::anyhow!("{}: pipeline-scale exposure failed: {e}", ds.name))?;

    // Seam map exactly as the pipeline's seam stage builds it (Simple finder,
    // project priorities — [0, 0] here; no localwarp/deghost for this rig).
    let gains: Vec<_> = exposure.gains.clone();
    let seam_ctx = SeamContext {
        images: &eyes,
        cameras: &rig.cameras,
        editor: &editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &masks,
        gains: &gains,
        priorities: Some(&[0i32, 0]),
        seam_params: Some(SeamParams::default()),
        localwarp: None,
        deghost: None,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };
    let seam = OptimumSeamFinder
        .compute_seam(&seam_ctx)
        .map_err(|e| anyhow::anyhow!("{}: pipeline-scale seam failed: {e}", ds.name))?;

    // Quality render: the CLI project default stage set (blend multiband,
    // feather 0, seam on/simple, fusion off, tonemap/hole-fill off).
    let phase = QualityRenderParams {
        render_threads:
            aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: masks.clone(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 256,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: None,
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            "srgb",
            "srgb",
        ),
        view_transform: aurastitch_core::color::ViewTransform::None,
        localwarp: None,
        hole_fill: aurastitch_core::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    };
    let mut output = InMemoryTiledOutput::default();
    final_render_quality::render_quality_to_output(
        &eyes,
        &rig.cameras,
        &editor,
        &masks,
        &phase,
        &mut output,
        Some(&exposure),
        Some(&seam),
        None,
    )
    .map_err(|e| anyhow::anyhow!("{}: pipeline-scale render failed: {e}", ds.name))?;
    let (rw, rh) = output
        .dimensions()
        .ok_or_else(|| anyhow::anyhow!("{}: pipeline-scale render produced no output", ds.name))?;
    anyhow::ensure!(
        (rw, rh) == (scale.canvas_width, scale.canvas_height),
        "{}: pipeline-scale render dims {rw}x{rh} != canvas {}x{}",
        ds.name,
        scale.canvas_width,
        scale.canvas_height
    );
    let canvas = image::RgbaImage::from_raw(rw, rh, output.read_to_vec_rgba8()?)
        .ok_or_else(|| anyhow::anyhow!("{}: pipeline-scale render readback failed", ds.name))?;

    let coverage_fraction = {
        let covered = canvas.pixels().filter(|px| px.0[3] > 0).count();
        covered as f64 / (rw as usize * rh as usize) as f64
    };
    anyhow::ensure!(
        coverage_fraction >= scale.min_coverage_fraction,
        "{}: pipeline-scale render coverage {:.4} < min {:.4} (the CLI-path \
         render at rig resolution must fill the canvas up to the same rig \
         blind band the fixture-scale gate pins)",
        ds.name,
        coverage_fraction,
        scale.min_coverage_fraction
    );
    for &lon_c in &[0.0f64, 90.0, 180.0, 270.0] {
        let frac = cardinal_window_covered_fraction(
            &canvas,
            rw,
            rh,
            lon_c,
            scale.cardinal_window_lon_half_width_deg,
            scale.cardinal_lat_min_deg,
            scale.cardinal_lat_max_deg,
        );
        anyhow::ensure!(
            frac >= scale.min_cardinal_window_fraction,
            "{}: pipeline-scale cardinal window at lon {lon_c:.0}° covered only \
             {:.4} < min {:.4}",
            ds.name,
            frac,
            scale.min_cardinal_window_fraction
        );
    }

    canvas.save(artifacts_dir.join("pipeline_scale_render.png"))?;
    tracing::info!(
        "dual-fisheye {}: pipeline-scale ({}px eyes, CLI stage set) coverage {:.1}%",
        ds.name,
        scale.eye_size,
        coverage_fraction * 100.0
    );

    // ---- Pipeline reuse gate (persisted-solution export path) ------------
    //
    // `align --dual-fisheye` persists ZERO control points plus the
    // `align:oneshot_rig_prior` camera solution (ADR-0032): the export enters
    // the pipeline with empty tracks and must REUSE the stored poses at the
    // bundle-adjustment stage. The historical behavior first re-ran a
    // degenerate in-pipeline auto-align on the self-similar eye texture
    // (hundreds of false CPs, a wildly swept focal, seconds wasted) whose CPs
    // then poisoned the optimizer report ("invalid lens-bearing" WARN) before
    // the persisted solution won at BA anyway. Rebuild the CLI-shaped project
    // (eye files + auto masks on disk, no control points, persisted rig
    // solution with materialized content hashes) and render it through the
    // ACTUAL pipeline final render: a regression that vetoes the reuse while
    // the graph carries no alignment tracks collapses this render to identity
    // cameras and fails the same coverage floor.
    {
        let proj_dir = artifacts_dir.join("pipeline_reuse_project");
        let assets = proj_dir.join("assets");
        std::fs::create_dir_all(&assets)
            .with_context(|| format!("{}: create pipeline-reuse project dir", ds.name))?;
        let front_path = assets.join("front.png");
        let back_path = assets.join("back.png");
        eyes[0].save(&front_path)?;
        eyes[1].save(&back_path)?;
        let mask_paths = [assets.join("front_mask.png"), assets.join("back_mask.png")];
        for (id, mask) in [(0u32, &masks[&0u32]), (1u32, &masks[&1u32])] {
            let img = image::RgbImage::from_raw(mask.width, mask.height, mask.values.clone())
                .ok_or_else(|| {
                    anyhow::anyhow!("{}: reuse-gate mask {id} readback failed", ds.name)
                })?;
            img.save(&mask_paths[id as usize])?;
        }

        let mk_image = |id: u32, path: &std::path::Path| aurastitch_project::ProjectImageV1 {
            id,
            image: aurastitch_project::ImageRef {
                path: path.to_path_buf(),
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
            unplaced: None,
        };
        let mut project = aurastitch_project::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![
                mk_image(0, std::path::Path::new("assets/front.png")),
                mk_image(1, std::path::Path::new("assets/back.png")),
            ],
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
            // The one-shot rig solve honestly reports zero ring control
            // points: the CLI-shaped project carries none.
            control_points: None,
            masks: BTreeMap::from([
                (
                    0u32,
                    aurastitch_project::MaskRefV1 {
                        path: std::path::Path::new("assets/front_mask.png").to_path_buf(),
                        content_hash: None,
                        width: None,
                        height: None,
                    },
                ),
                (
                    1u32,
                    aurastitch_project::MaskRefV1 {
                        path: std::path::Path::new("assets/back_mask.png").to_path_buf(),
                        content_hash: None,
                        width: None,
                        height: None,
                    },
                ),
            ]),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: aurastitch_project::OutputSettingsV1::default(),
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement: Default::default(),
            editor: editor.clone(),
            parallax: Default::default(),
            editor_ui: Default::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        // Materialize content hashes BEFORE building the solution (the CLI
        // `align` does the same): the inputs hash covers content identity,
        // and the pipeline's hash refresh at load must not make the stored
        // solution look stale. v2 full-content digests so the
        // migration refresh has nothing left to change.
        for img in &mut project.images {
            let abs = proj_dir.join(&img.image.path);
            let h = aurastitch_project::compute_image_hash_v2(&abs)?;
            // Record the stat of the bytes JUST hashed so the persisted
            // solution survives the refresh's warm metadata-hint path.
            let (mtime, size) = match std::fs::metadata(&abs) {
                Ok(m) => (
                    m.modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| aurastitch_project::image_mtime_key(&d)),
                    Some(m.len()),
                ),
                Err(_) => (None, None),
            };
            aurastitch_project::record_image_hash_v2(&mut img.image, h, mtime, size);
        }
        project.camera_solution = aurastitch_project::build_camera_solution(
            &project,
            &rig.cameras,
            // The exact solver provenance the CLI persists for one-shot rigs.
            "align:oneshot_rig_prior",
            0.0,
        );
        let project_path = proj_dir.join("project.json");
        project.save_json(&project_path)?;

        let mut pipeline = aurastitch_pipeline::Pipeline::new(proj_dir.join(".aurastitch-cache"));
        pipeline.set_gpu_enabled(false);
        let mut reuse_output = InMemoryTiledOutput::default();
        pipeline
            .render_final_to_output(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut reuse_output,
            )
            .map_err(|e| {
                anyhow::anyhow!(
                    "{}: pipeline render from the persisted oneshot_rig_prior \
                     solution failed: {e}",
                    ds.name
                )
            })?;
        let (rw, rh) = reuse_output.dimensions().ok_or_else(|| {
            anyhow::anyhow!("{}: pipeline reuse render produced no output", ds.name)
        })?;
        anyhow::ensure!(
            (rw, rh) == (scale.canvas_width, scale.canvas_height),
            "{}: pipeline reuse render dims {rw}x{rh} != canvas {}x{}",
            ds.name,
            scale.canvas_width,
            scale.canvas_height
        );
        let reuse_canvas = image::RgbaImage::from_raw(rw, rh, reuse_output.read_to_vec_rgba8()?)
            .ok_or_else(|| anyhow::anyhow!("{}: pipeline reuse render readback failed", ds.name))?;
        let reuse_coverage = {
            let covered = reuse_canvas.pixels().filter(|px| px.0[3] > 0).count();
            covered as f64 / (rw as usize * rh as usize) as f64
        };
        anyhow::ensure!(
            reuse_coverage >= scale.min_coverage_fraction,
            "{}: pipeline render from the persisted oneshot_rig_prior solution \
             covered only {:.4} < min {:.4} (the export path must reuse the \
             stored rig poses, not fall back to identity cameras)",
            ds.name,
            reuse_coverage,
            scale.min_coverage_fraction
        );
        reuse_canvas.save(artifacts_dir.join("pipeline_reuse_render.png"))?;
        tracing::info!(
            "dual-fisheye {}: pipeline persisted-solution reuse render coverage {:.1}%",
            ds.name,
            reuse_coverage * 100.0
        );
    }

    Ok(coverage_fraction)
}

pub fn run_dual_fisheye_dataset(args: &crate::Args, ds: &DatasetPaths) -> anyhow::Result<()> {
    let dataset_dir = crate::datasets::datasets_dir().join(&ds.name);
    let cfg_path = dataset_dir.join("dual_fisheye.json");
    let cfg: DualFisheyeDatasetConfig = serde_json::from_slice(
        &std::fs::read(&cfg_path).with_context(|| format!("read {}", cfg_path.display()))?,
    )
    .with_context(|| format!("parse {}", cfg_path.display()))?;
    if cfg.version != 2 {
        anyhow::bail!(
            "{}: unsupported dual-fisheye config version {}",
            ds.name,
            cfg.version
        );
    }
    anyhow::ensure!(
        cfg.oneshot.use_dual_fisheye,
        "{}: oneshot config must enable dual-fisheye processing",
        ds.name
    );

    let source_path = dataset_dir.join(&cfg.source);
    // Content-based format detection must accept the source (one-shot 360
    // sources are not extension-gated).
    anyhow::ensure!(
        DualFisheyeProcessor::detect_dual_fisheye(&source_path)?,
        "{}: detect_dual_fisheye must accept the 2:1 stacked source",
        ds.name
    );

    let import = DualFisheyeProcessor::process(&source_path, &cfg.oneshot.params)
        .map_err(|e| anyhow::anyhow!("{}: dual-fisheye split failed: {e}", ds.name))?;

    // Byte-exact extraction gates.
    let front_expected = image::open(dataset_dir.join(&cfg.expect.front_expected))
        .with_context(|| format!("open {}", cfg.expect.front_expected))?;
    let back_expected = image::open(dataset_dir.join(&cfg.expect.back_expected))
        .with_context(|| format!("open {}", cfg.expect.back_expected))?;
    check_same_pixels(&import.front_image, &front_expected, "front eye")?;
    // flip_back_horizontally: the extracted back eye equals the horizontal
    // flip of the committed back-hemisphere render.
    let flipped_back = image::DynamicImage::ImageRgba8(image::imageops::flip_horizontal(
        &back_expected.to_rgba8(),
    ));
    check_same_pixels(&import.back_image, &flipped_back, "back eye (flipped)")?;

    // Orientation conventions.
    let p = &cfg.oneshot.params;
    anyhow::ensure!(
        (import.metadata.front_yaw_applied - p.front_yaw_offset_deg).abs() < f32::EPSILON
            && (import.metadata.back_yaw_applied - p.back_yaw_offset_deg).abs() < f32::EPSILON,
        "{}: yaw offsets not applied as configured (front {}, back {})",
        ds.name,
        import.metadata.front_yaw_applied,
        import.metadata.back_yaw_applied
    );
    anyhow::ensure!(
        import.metadata.front_crop_applied && import.metadata.back_crop_applied,
        "{}: expected both crop halves to be applied",
        ds.name
    );
    anyhow::ensure!(
        import.metadata.expected_overlap_degrees >= cfg.expect.expected_overlap_min_deg,
        "{}: expected overlap {} < min {}",
        ds.name,
        import.metadata.expected_overlap_degrees,
        cfg.expect.expected_overlap_min_deg
    );

    // Auto masks: circular, exclude polarity (center included = 0,
    // corner excluded = 255).
    for (name, mask) in [("front", &import.front_mask), ("back", &import.back_mask)] {
        let mask = mask
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{}: {name} auto mask missing", ds.name))?;
        let cx = mask.width() / 2;
        let cy = mask.height() / 2;
        anyhow::ensure!(
            mask.get_pixel(cx, cy).0[0] <= cfg.expect.mask_center_max_value,
            "{}: {name} mask center exclude value above {} (mask must include the lens center)",
            ds.name,
            cfg.expect.mask_center_max_value
        );
        anyhow::ensure!(
            mask.get_pixel(0, 0).0[0] >= cfg.expect.mask_corner_min_value,
            "{}: {name} mask corner exclude value below {} (mask must exclude the corners)",
            ds.name,
            cfg.expect.mask_corner_min_value
        );
    }

    // Alignment-source projection: two logical sources with the configured
    // yaw offsets and the generated masks.
    let sources = DualFisheyeProcessor.to_alignment_sources(&import);
    anyhow::ensure!(
        sources.len() == 2,
        "{}: to_alignment_sources must yield the front+back pair",
        ds.name
    );
    anyhow::ensure!(
        (sources[0].1 - p.front_yaw_offset_deg).abs() < f32::EPSILON
            && (sources[1].1 - p.back_yaw_offset_deg).abs() < f32::EPSILON,
        "{}: alignment-source yaw offsets drifted",
        ds.name
    );
    anyhow::ensure!(
        sources[0].2.is_some() && sources[1].2.is_some(),
        "{}: alignment sources must carry the auto masks",
        ds.name
    );

    // ---- Rig solve gate -------------------------------------------------
    //
    // The split eyes go through the real one-shot rig solve. Ground truth is
    // known (yaw offsets carried by the rig params): the solve must
    // reproduce it exactly, carry the fisheye lens on every pose, and NOT
    // claim ring control points this rig cannot physically have.
    let eyes = vec![import.front_image.clone(), import.back_image.clone()];
    let detector = match cfg.solve.detector.trim().to_ascii_lowercase().as_str() {
        "orb_rust" | "orb-rust" => aurastitch_core::alignment::FeatureDetector::OrbRust,
        other => anyhow::bail!("{}: unknown solve detector '{other}'", ds.name),
    };
    let solve_cfg = OneshotSolveConfig {
        detector,
        ..OneshotSolveConfig::default()
    };
    let rig = solve_oneshot_rig(&eyes, p, &solve_cfg)
        .map_err(|e| anyhow::anyhow!("{}: one-shot rig solve failed: {e}", ds.name))?;

    anyhow::ensure!(
        rig.cameras.len() == 2,
        "{}: rig solve must produce one pose per eye, got {}",
        ds.name,
        rig.cameras.len()
    );
    for (i, cam) in rig.cameras.iter().enumerate() {
        let lens = cam
            .lens
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{}: solved eye {i} carries no lens params", ds.name))?;
        anyhow::ensure!(
            lens.kind == aurastitch_core::lens::LensModelKind::FisheyeEquidistant
                && lens.fisheye.format == aurastitch_core::lens::FisheyeFormat::Circular,
            "{}: solved eye {i} lens is not a circular equidistant fisheye",
            ds.name
        );
    }
    let (sep, from) = {
        let s = rig
            .stats
            .pairs
            .first()
            .ok_or_else(|| anyhow::anyhow!("{}: rig solve produced no pair stats", ds.name))?;
        (s.prior_separation_deg, s.solved_from)
    };
    anyhow::ensure!(
        (sep - cfg.solve.prior_separation_deg).abs() < 1e-6,
        "{}: rig prior separation {} != expected {}",
        ds.name,
        sep,
        cfg.solve.prior_separation_deg
    );
    let solved_from_str = match from {
        OneshotSolvedFrom::RigPrior => "rig_prior",
        OneshotSolvedFrom::RigPriorRefined => "rig_prior_refined",
    };
    anyhow::ensure!(
        solved_from_str == cfg.solve.solved_from,
        "{}: solve provenance {solved_from_str} != expected {} (an exact-180°-fov \
         rig must solve from the rig prior, not from ring CPs)",
        ds.name,
        cfg.solve.solved_from
    );
    anyhow::ensure!(
        rig.control_points.len() <= cfg.solve.max_ring_control_points,
        "{}: ring control points {} > max {} (the degenerate band must prune all \
         cross-eye matches for this rig)",
        ds.name,
        rig.control_points.len(),
        cfg.solve.max_ring_control_points
    );
    // Poses equal the known rig geometry: front = identity, back = R_y(180).
    let r0 = &rig.cameras[0].rotation;
    anyhow::ensure!(
        (r0[0][0] - 1.0).abs() < 1e-9
            && (r0[1][1] - 1.0).abs() < 1e-9
            && (r0[2][2] - 1.0).abs() < 1e-9,
        "{}: front pose drifted from identity",
        ds.name
    );
    let r1 = &rig.cameras[1].rotation;
    anyhow::ensure!(
        (r1[0][0] + 1.0).abs() < 1e-6
            && (r1[1][1] - 1.0).abs() < 1e-6
            && (r1[2][2] + 1.0).abs() < 1e-6,
        "{}: back pose drifted from R_y(180)",
        ds.name
    );

    // ---- Full-360 render gate -------------------------------------------
    //
    // Real quality renderer over the SOLVED poses and the auto masks, onto a
    // full 2:1 equirect canvas. Seam optimization is off and `zero_overlap`
    // stays false: this rig has zero physical co-visibility (the plausible
    // shared band degenerates to the boundary ring), so there is no seam to
    // optimize and no overlap-dependent stage to run — feather blending of
    // the masked eyes is the honest path. (`zero_overlap: true` would FORCE
    // a seam on, which is meaningless for disjoint visibility cones.)
    let canvas_w = cfg.render.canvas_width;
    let canvas_h = cfg.render.canvas_height;
    let editor = aurastitch_core::panorama::EditorState {
        global_yaw_deg: 0.0,
        global_pitch_deg: 0.0,
        global_roll_deg: 0.0,
        projection: aurastitch_core::Projection::Spherical,
        projection_settings: Default::default(),
        crop_rect: None,
        view_offset_u: 0.0,
        view_offset_v: 0.0,
        output_width: canvas_w,
        output_height: canvas_h,
        rectilinear_hfov_deg: Some(90.0),
    };
    let mut masks: BTreeMap<u32, MaskImage> = BTreeMap::new();
    if let Some(m) = &import.front_mask {
        masks.insert(
            0,
            MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(m.clone())),
        );
    }
    if let Some(m) = &import.back_mask {
        masks.insert(
            1,
            MaskImage::from_image_rgb(&image::DynamicImage::ImageLuma8(m.clone())),
        );
    }
    let phase = aurastitch_core::final_render_quality::QualityRenderParams {
        render_threads:
            aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: masks.clone(),
        mask_behavior: aurastitch_core::final_render_quality::MaskBehavior::Transparent,
        tile_size: 256,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: aurastitch_core::final_render_quality::SeamEnable::Off,
        seam_mode: aurastitch_core::final_render_quality::SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: aurastitch_core::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: aurastitch_core::final_render_quality::BlendMode::Feather,
        multiband_levels: None,
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            "srgb",
            "srgb",
        ),
        view_transform: aurastitch_core::color::ViewTransform::None,
        localwarp: None,
        hole_fill: aurastitch_core::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    };
    let mut output = InMemoryTiledOutput::default();
    aurastitch_core::final_render_quality::render_quality_to_output(
        &eyes,
        &rig.cameras,
        &editor,
        &masks,
        &phase,
        &mut output,
        None,
        None,
        None,
    )
    .map_err(|e| anyhow::anyhow!("{}: full-360 render failed: {e}", ds.name))?;
    let (rw, rh) = output
        .dimensions()
        .ok_or_else(|| anyhow::anyhow!("{}: render produced no output", ds.name))?;
    anyhow::ensure!(
        (rw, rh) == (canvas_w, canvas_h),
        "{}: render dims {rw}x{rh} != canvas {canvas_w}x{canvas_h}",
        ds.name
    );
    let canvas_bytes = output.read_to_vec_rgba8()?;
    let canvas = image::RgbaImage::from_raw(rw, rh, canvas_bytes)
        .ok_or_else(|| anyhow::anyhow!("{}: render readback failed", ds.name))?;

    // Coverage: fraction of canvas px with alpha > 0. Bounded above by rig
    // geometry (the seam blind band), so the gate pins the measured band.
    let coverage_fraction = {
        let covered = canvas.pixels().filter(|px| px.0[3] > 0).count();
        covered as f64 / (rw as usize * rh as usize) as f64
    };
    anyhow::ensure!(
        coverage_fraction >= cfg.render.min_coverage_fraction,
        "{}: render coverage {:.4} < min {:.4} (the split eyes must fill the \
         360° canvas up to the known rig blind band)",
        ds.name,
        coverage_fraction,
        cfg.render.min_coverage_fraction
    );

    // Cardinal windows: content at every compass direction (the "full 360"
    // claim). Windows sit in the lat band [cardinal_lat_min, cardinal_lat_max]
    // around each of lon 0/90/180/270, clear of the equatorial blind band.
    for &lon_c in &[0.0f64, 90.0, 180.0, 270.0] {
        let frac = cardinal_window_covered_fraction(
            &canvas,
            rw,
            rh,
            lon_c,
            cfg.render.cardinal_window_lon_half_width_deg,
            cfg.render.cardinal_lat_min_deg,
            cfg.render.cardinal_lat_max_deg,
        );
        anyhow::ensure!(
            frac >= cfg.render.min_cardinal_window_fraction,
            "{}: cardinal window at lon {lon_c:.0}° covered only {:.4} < min {:.4} \
             (a full 360 panorama needs content at every compass direction)",
            ds.name,
            frac,
            cfg.render.min_cardinal_window_fraction
        );
    }

    // Placement: canvas content at the solved-geometry location must match
    // the eye pixel. For a deterministic grid of mask-included eye px, map
    // eye px -> (solved pose) -> world dir -> canvas px and compare. This is
    // the seam-quality stand-in for a fixture with zero physical overlap: a
    // wrong solve (the historical degenerate-roll failure) displaces the
    // warped content and the diff explodes.
    let mut diff_sum = 0.0f64;
    let mut diff_count = 0usize;
    let mut miss_count = 0usize;
    for (eye_idx, (eye, cam)) in eyes.iter().zip(rig.cameras.iter()).enumerate() {
        let mask = masks
            .get(&(eye_idx as u32))
            .ok_or_else(|| anyhow::anyhow!("{}: eye {eye_idx} mask missing", ds.name))?;
        let (ew, eh) = eye.dimensions();
        let eye_rgb = eye.to_rgb8();
        let rot = camera_rotation_matrix(cam);
        let step_x = (ew / cfg.render.placement_samples_per_axis).max(1);
        let step_y = (eh / cfg.render.placement_samples_per_axis).max(1);
        let mut py = step_y / 2;
        while py < eh {
            let mut px = step_x / 2;
            while px < ew {
                // Only sample px the mask includes (blend weight > 0). The
                // mask's soft edge extends past the image rim by design, so a
                // weight-carrying px can still sit outside the lens model —
                // those have no bearing and the renderer skips them too.
                if mask.sample_nearest(px as f64, py as f64) > 1e-6 {
                    if let Ok(local) = bearing_from_pixel(cam, ew, eh, px as f64, py as f64) {
                        let eye_px = eye_rgb.get_pixel(px, py).0;
                        let world = rot * local;
                        let (cx, cy) = spherical_world_dir_to_pixel(&world, rw, rh);
                        let out = canvas.get_pixel(cx as u32, cy as u32).0;
                        if out[3] == 0 {
                            miss_count += 1;
                        } else {
                            for c in 0..3 {
                                diff_sum += (out[c] as f64 - eye_px[c] as f64).abs();
                            }
                            diff_count += 1;
                        }
                    }
                }
                px += step_x;
            }
            py += step_y;
        }
    }
    let placement_mean_abs_diff = if diff_count > 0 {
        diff_sum / (3 * diff_count) as f64
    } else {
        f64::INFINITY
    };
    let sampled = diff_count + miss_count;
    let placement_miss_fraction = if sampled > 0 {
        miss_count as f64 / sampled as f64
    } else {
        1.0
    };
    anyhow::ensure!(
        placement_mean_abs_diff <= cfg.render.placement_max_mean_abs_diff,
        "{}: placement mean abs diff {:.2} > max {} (warped content must land \
         where the solved geometry says)",
        ds.name,
        placement_mean_abs_diff,
        cfg.render.placement_max_mean_abs_diff
    );
    anyhow::ensure!(
        placement_miss_fraction <= cfg.render.placement_max_miss_fraction,
        "{}: placement miss fraction {:.4} > max {} (solved-geometry eye content \
         must be present in the render)",
        ds.name,
        placement_miss_fraction,
        cfg.render.placement_max_miss_fraction
    );

    // Diagnostic artifacts + the pipeline-scale gate both write into the
    // artifacts dir (off by default; the suite writes into the artifacts
    // dir only when --artifacts-dir points somewhere).
    let artifacts_dir = args.artifacts_dir.join("dual_fisheye").join(&ds.name);
    std::fs::create_dir_all(&artifacts_dir)?;
    canvas.save(artifacts_dir.join("oneshot_render.png"))?;

    // ---- Pipeline-scale (CLI-path) render gate ---------------------------
    let pipeline_scale_coverage = match cfg.pipeline_scale.as_ref() {
        Some(scale) => Some(run_pipeline_scale_gate(
            ds,
            scale,
            p,
            &solve_cfg,
            &artifacts_dir,
        )?),
        None => None,
    };

    let measured = DualFisheyeSplitBaseline {
        version: 2,
        expected_overlap_degrees: import.metadata.expected_overlap_degrees,
        front_crop_applied: import.metadata.front_crop_applied,
        back_crop_applied: import.metadata.back_crop_applied,
        front_eye_width: import.front_image.width(),
        front_eye_height: import.front_image.height(),
        back_eye_width: import.back_image.width(),
        back_eye_height: import.back_image.height(),
        solved_from: solved_from_str.to_string(),
        ring_control_points: rig.control_points.len(),
        render_coverage_fraction: coverage_fraction,
        render_placement_mean_abs_diff: placement_mean_abs_diff,
        render_placement_miss_fraction: placement_miss_fraction,
        pipeline_scale_coverage_fraction: pipeline_scale_coverage,
    };

    if args.update_baseline {
        ensure_parent(&ds.baseline)?;
        std::fs::write(&ds.baseline, serde_json::to_string_pretty(&measured)?)?;
        tracing::info!("updated dual-fisheye baseline {}", ds.baseline.display());
        return Ok(());
    }

    let baseline_bytes = std::fs::read(&ds.baseline).map_err(|e| {
        anyhow::anyhow!(
            "baseline missing {}: {e} (run --dataset {} --update-baseline)",
            ds.baseline.display(),
            ds.name
        )
    })?;
    let expected: DualFisheyeSplitBaseline = serde_json::from_slice(&baseline_bytes)?;
    anyhow::ensure!(expected.version == 2, "unexpected baseline version");
    let split_metadata_matches = expected.expected_overlap_degrees
        == measured.expected_overlap_degrees
        && expected.front_crop_applied == measured.front_crop_applied
        && expected.back_crop_applied == measured.back_crop_applied
        && expected.front_eye_width == measured.front_eye_width
        && expected.front_eye_height == measured.front_eye_height
        && expected.back_eye_width == measured.back_eye_width
        && expected.back_eye_height == measured.back_eye_height;
    anyhow::ensure!(
        split_metadata_matches,
        "{}: split metadata drifted vs baseline\nexpected: {expected:?}\nmeasured: {measured:?}",
        ds.name
    );
    anyhow::ensure!(
        expected.solved_from == measured.solved_from
            && expected.ring_control_points == measured.ring_control_points,
        "{}: solve provenance drifted vs baseline\nexpected: {expected:?}\nmeasured: {measured:?}",
        ds.name
    );
    // Render metrics with platform tolerance (float warp differs in the last
    // ulp across arches; the fisheye gate pins with abs tolerances too).
    anyhow::ensure!(
        (expected.render_coverage_fraction - measured.render_coverage_fraction).abs() <= 0.02,
        "{}: render coverage drifted vs baseline\nexpected: {expected:?}\nmeasured: {measured:?}",
        ds.name
    );
    anyhow::ensure!(
        (expected.render_placement_mean_abs_diff - measured.render_placement_mean_abs_diff).abs()
            <= 1.0,
        "{}: placement diff drifted vs baseline\nexpected: {expected:?}\nmeasured: {measured:?}",
        ds.name
    );
    anyhow::ensure!(
        (expected.render_placement_miss_fraction - measured.render_placement_miss_fraction).abs()
            <= 0.01,
        "{}: placement miss fraction drifted vs baseline\nexpected: {expected:?}\nmeasured: {measured:?}",
        ds.name
    );
    // Pipeline-scale coverage (present only when the config carries the
    // `pipeline_scale` section; a config/baseline mismatch means the baseline
    // needs --update-baseline).
    match (expected.pipeline_scale_coverage_fraction, measured.pipeline_scale_coverage_fraction) {
        (None, None) => {}
        (Some(_), None) | (None, Some(_)) => anyhow::bail!(
            "{}: pipeline_scale config/baseline mismatch (run --dataset {} --update-baseline)",
            ds.name,
            ds.name
        ),
        (Some(exp), Some(got)) => anyhow::ensure!(
            (exp - got).abs() <= 0.02,
            "{}: pipeline-scale render coverage drifted vs baseline\nexpected: {exp:.4}\nmeasured: {got:.4}",
            ds.name
        ),
    }

    tracing::info!(
        "dual-fisheye {}: split byte-exact, solve from {} ({} ring CPs), \
         full-360 render coverage {:.1}%, placement diff {:.2}/255",
        ds.name,
        measured.solved_from,
        measured.ring_control_points,
        measured.render_coverage_fraction * 100.0,
        measured.render_placement_mean_abs_diff
    );
    Ok(())
}
