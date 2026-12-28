//! Huge/out-of-core dataset gate: render a canvas far larger than
//! one tile through BOTH tiled-output backends — the in-memory control and
//! the disk-backed `MemmapTiledOutput` — and require byte-identical
//! readbacks, so "completes without OOM" is backed by "and the spilled
//! output is exactly the same bytes".
//!
//! The committed canvas (1536x768) is bounded so the suite stays in minutes;
//! `out_of_core.json` documents the scaling knob (raise `final_width` /
//! `final_height`, keep `tile` small). Chunk accounting pins both schedules:
//! the plain tile schedule the quality renderer uses, and the
//! work-pixel-budget banding knob (`RenderChunkSchedule::with_pixel_budget`)
//! that core uses to keep work buffers small.
//!
//! CPU-only by construction (`gpu: false`); the `--features gpu` build runs
//! the identical CPU path here.

use crate::datasets::{ensure_parent, DatasetPaths};
use anyhow::Context as _;
use aurastitch_core::render::{RenderChunkSchedule, TiledOutput as _};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct OutOfCoreConfig {
    version: u32,
    final_width: u32,
    final_height: u32,
    /// Tile edge the quality renderer schedules with.
    tile: u32,
    projection: String,
    cameras: Vec<aurastitch_core::types::CameraPose>,
    #[serde(default)]
    exposure_comp: String,
    #[serde(default)]
    seam: String,
    #[serde(default)]
    blend: String,
    /// Chunk-count floor for the plain tile schedule (documents the knob).
    min_chunks: u64,
    /// Work-pixel budget per band for `with_pixel_budget` (the banding knob).
    work_pixel_budget: u64,
    /// Chunk-count floor under the budgeted schedule.
    min_budgeted_chunks: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct OutOfCoreBaseline {
    version: u32,
    final_width: u32,
    final_height: u32,
    chunks: u64,
    budgeted_chunks: u64,
}

pub fn run_out_of_core_dataset(args: &crate::Args, ds: &DatasetPaths) -> anyhow::Result<()> {
    let dataset_dir = crate::datasets::datasets_dir().join(&ds.name);
    let cfg_path = dataset_dir.join("out_of_core.json");
    let cfg: OutOfCoreConfig = serde_json::from_slice(
        &std::fs::read(&cfg_path).with_context(|| format!("read {}", cfg_path.display()))?,
    )
    .with_context(|| format!("parse {}", cfg_path.display()))?;
    if cfg.version != 1 {
        anyhow::bail!(
            "{}: unsupported out-of-core config version {}",
            ds.name,
            cfg.version
        );
    }
    let projection = match cfg.projection.trim().to_ascii_lowercase().as_str() {
        "spherical" | "equirectangular" => aurastitch_core::Projection::Spherical,
        other => anyhow::bail!(
            "{}: out-of-core dataset supports 'spherical', got '{other}' \
(a typo must not silently render different geometry)",
            ds.name
        ),
    };
    anyhow::ensure!(
        ds.inputs.len() >= 2,
        "{}: out-of-core dataset needs at least 2 inputs",
        ds.name
    );

    // Chunk accounting: the renderer's plain schedule and the documented
    // banding knob. Feather blend => halo 0 (see final_render_quality).
    let halo = 0u32;
    let plain = RenderChunkSchedule::new(cfg.final_width, cfg.final_height, cfg.tile, halo)
        .map_err(|e| anyhow::anyhow!("schedule: {e}"))?;
    anyhow::ensure!(
        plain.len() >= cfg.min_chunks,
        "{}: tile schedule produced {} chunks < min {min}",
        ds.name,
        plain.len(),
        min = cfg.min_chunks
    );
    let budgeted = RenderChunkSchedule::with_pixel_budget(
        cfg.final_width,
        cfg.final_height,
        cfg.tile,
        halo,
        cfg.work_pixel_budget,
    )
    .map_err(|e| anyhow::anyhow!("budgeted schedule: {e}"))?;
    anyhow::ensure!(
        budgeted.len() >= cfg.min_budgeted_chunks,
        "{}: budgeted schedule produced {} chunks < min {min} (budget {} work px)",
        ds.name,
        budgeted.len(),
        cfg.work_pixel_budget,
        min = cfg.min_budgeted_chunks
    );

    let mut images = Vec::new();
    for p in &ds.inputs {
        let bytes = std::fs::read(p)?;
        images.push(image::load_from_memory(&bytes)?);
    }

    let editor = aurastitch_core::panorama::EditorState {
        global_yaw_deg: 0.0,
        global_pitch_deg: 0.0,
        global_roll_deg: 0.0,
        projection,
        projection_settings: Default::default(),
        crop_rect: None,
        view_offset_u: 0.0,
        view_offset_v: 0.0,
        output_width: cfg.final_width,
        output_height: cfg.final_height,
        rectilinear_hfov_deg: Some(90.0),
    };
    let exposure_comp = match cfg.exposure_comp.as_str() {
        "off" => aurastitch_core::photometric::exposure::ExposureCompStrength::Off,
        _ => aurastitch_core::photometric::exposure::ExposureCompStrength::On,
    };
    let seam = match cfg.seam.as_str() {
        "off" => aurastitch_core::final_render_quality::SeamEnable::Off,
        _ => aurastitch_core::final_render_quality::SeamEnable::On,
    };
    let blend = match cfg.blend.as_str() {
        "feather" | "linear" => aurastitch_core::final_render_quality::BlendMode::Feather,
        // Out-of-core streaming cannot stage the whole composite; the
        // gradient corrector stays on the in-memory path.
        "gradient" => {
            anyhow::bail!("blend=gradient is not supported by the out-of-core stress path")
        }
        _ => aurastitch_core::final_render_quality::BlendMode::Multiband,
    };
    let masks: std::collections::BTreeMap<u32, aurastitch_core::render::MaskImage> =
        Default::default();
    let phase = aurastitch_core::final_render_quality::QualityRenderParams {
        render_threads:
            aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: masks.clone(),
        mask_behavior: aurastitch_core::final_render_quality::MaskBehavior::Transparent,
        tile_size: cfg.tile,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam,
        seam_mode: aurastitch_core::final_render_quality::SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: aurastitch_core::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend,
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

    let exposure = if matches!(
        exposure_comp,
        aurastitch_core::photometric::exposure::ExposureCompStrength::Off
    ) {
        None
    } else {
        use aurastitch_core::photometric::exposure::ExposureCompensator as _;
        let exp_ctx = aurastitch_core::photometric::exposure::ExposureContext {
            excluded_images: None,
            images: &images,
            cameras: &cfg.cameras,
            masks: &masks,
            projection: editor.projection,
            params: &aurastitch_core::photometric::exposure::ExposureCompParams {
                strength: exposure_comp,
                mode: aurastitch_core::photometric::exposure::ExposureMode::Scalar,
                reference_image_idx: None,
                saturation_threshold: 0.999,
                per_image_gains: Default::default(),
            },
            image_group_ids: None,
            sample_grid: 16,
            samples_per_edge: 800,
            overlap_threshold: 0.01,
            input_decode: phase.color_policy.input_decode,
            viewpoint_plane_axis: "z".to_string(),

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        Some(
            aurastitch_core::photometric::exposure::CpuExposureCompensator
                .compute_gains(&exp_ctx)?,
        )
    };

    let artifacts_dir = args.artifacts_dir.join("out_of_core").join(&ds.name);
    std::fs::create_dir_all(&artifacts_dir)?;

    // Control render: fully in memory.
    let mut control = aurastitch_core::render::InMemoryTiledOutput::default();
    aurastitch_core::final_render_quality::render_quality_to_output(
        &images,
        &cfg.cameras,
        &editor,
        &masks,
        &phase,
        &mut control,
        exposure.as_ref(),
        None,
        None,
    )?;
    let (cw, ch) = control.dimensions().unwrap_or((0, 0));

    // Spill render: disk-backed output, same tiles.
    let spill_path = artifacts_dir.join("spill.rgba");
    let mut spilled = aurastitch_core::render::MemmapTiledOutput::new(spill_path.clone());
    aurastitch_core::final_render_quality::render_quality_to_output(
        &images,
        &cfg.cameras,
        &editor,
        &masks,
        &phase,
        &mut spilled,
        exposure.as_ref(),
        None,
        None,
    )?;
    spilled
        .flush()
        .map_err(|e| anyhow::anyhow!("spill flush: {e}"))?;
    anyhow::ensure!(
        spilled.dimensions() == Some((cw, ch)) && (cw, ch) == (cfg.final_width, cfg.final_height),
        "{}: spilled output dims {:?} != control {:?} != config {}x{}",
        ds.name,
        spilled.dimensions(),
        control.dimensions(),
        cfg.final_width,
        cfg.final_height
    );
    let spilled_bytes = spilled
        .read_to_vec_rgba8()
        .map_err(|e| anyhow::anyhow!("spill readback: {e}"))?;
    drop(spilled);
    let _ = std::fs::remove_file(&spill_path);

    let control_bytes = control
        .read_to_vec_rgba8()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    anyhow::ensure!(
        control_bytes.len() == spilled_bytes.len(),
        "{}: spilled byte length {} != control {}",
        ds.name,
        spilled_bytes.len(),
        control_bytes.len()
    );
    let diffs = control_bytes
        .iter()
        .zip(spilled_bytes.iter())
        .filter(|(a, b)| a != b)
        .count();
    anyhow::ensure!(
        diffs == 0,
        "{}: spilled output diverges from the in-memory control ({diffs} differing bytes)",
        ds.name
    );

    let pano = image::RgbaImage::from_raw(cw, ch, control_bytes)
        .ok_or_else(|| anyhow::anyhow!("failed to materialize control render"))?;
    let out_img = image::DynamicImage::ImageRgba8(pano);
    let render_path = artifacts_dir.join("render.png");
    out_img.save(&render_path)?;

    let measured = OutOfCoreBaseline {
        version: 1,
        final_width: cw,
        final_height: ch,
        chunks: plain.len(),
        budgeted_chunks: budgeted.len(),
    };

    if args.update_baseline {
        ensure_parent(&ds.baseline)?;
        out_img.save_with_format(&ds.baseline, image::ImageFormat::Pnm)?;
        ensure_parent(&ds.baseline)?;
        let metrics = ds.baseline.with_file_name("panorama.metrics.json");
        std::fs::write(&metrics, serde_json::to_string_pretty(&measured)?)?;
        tracing::info!(
            "updated out-of-core baseline {} (chunks {} budgeted {})",
            ds.baseline.display(),
            measured.chunks,
            measured.budgeted_chunks
        );
        return Ok(());
    }

    let baseline_bytes = std::fs::read(&ds.baseline).map_err(|e| {
        anyhow::anyhow!(
            "baseline missing {}: {e} (run --dataset {} --update-baseline)",
            ds.baseline.display(),
            ds.name
        )
    })?;
    let baseline = image::load_from_memory(&baseline_bytes)
        .map_err(|e| anyhow::anyhow!("baseline decode: {e}"))?;
    let score = crate::ssim::ssim(&out_img, &baseline)?;
    tracing::info!("ssim({}) = {:.4}", ds.name, score);
    if score < args.min_ssim {
        let diff = crate::ssim::diff_image(&out_img, &baseline)?;
        let diff_path = artifacts_dir.join("panorama.diff.png");
        diff.save(&diff_path)?;
        anyhow::bail!(
            "SSIM {:.4} below threshold {:.4} (diff at {})",
            score,
            args.min_ssim,
            diff_path.display()
        );
    }

    let metrics_path = ds.baseline.with_file_name("panorama.metrics.json");
    let expected: OutOfCoreBaseline = serde_json::from_slice(&std::fs::read(&metrics_path)?)?;
    anyhow::ensure!(
        expected == measured,
        "{}: out-of-core chunk accounting drifted\nexpected: {expected:?}\nmeasured: {measured:?}",
        ds.name
    );

    tracing::info!(
        "out-of-core {}: {}x{} byte-identical across the spill path ({} chunks, {} budgeted)",
        ds.name,
        cw,
        ch,
        measured.chunks,
        measured.budgeted_chunks
    );
    Ok(())
}
