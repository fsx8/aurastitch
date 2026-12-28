//! Fisheye/ultra-wide dataset gate: the committed circular-fisheye
//! fixture (`synthetic-photo-fisheye`) must align with the real detector AND
//! solve sub-pixel THROUGH `LensModelKind::FisheyeEquidistant` — the same
//! end-to-end wiring the lens-wave fixture tests pin in
//! `synthetic_photo::fisheye_fixture_tests`, but dataset-committed with
//! documented thresholds and a metric baseline for drift tracking.
//!
//! Gate (mirrors the lens wave):
//! 1. real-detector alignment produces >= `min_control_points` matches;
//! 2. the pipeline BA over a project whose lens group is
//!    `FisheyeEquidistant` lands mean reprojection <= 1.0 px;
//! 3. every solved camera carries the fisheye lens into the render warp;
//! 4. the solved yaw span recovers the fixture truth (28 deg +- tol);
//! 5. the render covers what the lenses see and matches its baseline.

use crate::datasets::{ensure_parent, DatasetPaths};
use anyhow::Context as _;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct FisheyeSolveConfig {
    version: u32,
    /// Input lens model of the fixture images.
    fisheye: FisheyeLensConfig,
    /// Real detector used to produce control points ("orb_rust" — compiled
    /// into BOTH builds, so the thresholds hold for either).
    #[serde(default = "default_detector")]
    detector: String,
    min_control_points: usize,
    max_mean_reprojection_px: f64,
    expected_yaw_span_deg: f64,
    yaw_span_tol_deg: f64,
    #[serde(default)]
    baseline_tol: SolveBaselineTolerance,
}

fn default_detector() -> String {
    "orb_rust".to_string()
}

#[derive(Debug, Clone, Deserialize)]
struct FisheyeLensConfig {
    format: String,
    fov_deg: f64,
}

impl FisheyeLensConfig {
    fn to_params(&self) -> aurastitch_core::lens::FisheyeCircleParams {
        let format = match self.format.trim().to_ascii_lowercase().as_str() {
            "fullframe" | "full-frame" => aurastitch_core::lens::FisheyeFormat::Fullframe,
            _ => aurastitch_core::lens::FisheyeFormat::Circular,
        };
        aurastitch_core::lens::FisheyeCircleParams {
            format,
            fov_deg: self.fov_deg,
            fisheye_factor: 0.0,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct SolveBaselineTolerance {
    #[serde(default = "default_mean_tol")]
    mean_abs: f64,
    #[serde(default = "default_yaw_tol")]
    yaw_span_abs: f64,
}

fn default_mean_tol() -> f64 {
    0.05
}
fn default_yaw_tol() -> f64 {
    0.25
}

impl Default for SolveBaselineTolerance {
    fn default() -> Self {
        Self {
            mean_abs: default_mean_tol(),
            yaw_span_abs: default_yaw_tol(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FisheyeSolveBaseline {
    version: u32,
    control_points: usize,
    mean_reprojection_error_px: f64,
    yaw_span_deg: f64,
}

/// Yaw from the y-up rotation matrix (gauge-invariant extraction; the same
/// helper the lens-wave fixture test uses).
fn yaw_deg(r: &[[f64; 3]; 3]) -> f64 {
    r[0][2].atan2(r[0][0]).to_degrees()
}

pub fn run_fisheye_solve_dataset(args: &crate::Args, ds: &DatasetPaths) -> anyhow::Result<()> {
    let dataset_dir = crate::datasets::datasets_dir().join(&ds.name);
    let cfg_path = dataset_dir.join("fisheye.json");
    let cfg: FisheyeSolveConfig = serde_json::from_slice(
        &std::fs::read(&cfg_path).with_context(|| format!("read {}", cfg_path.display()))?,
    )
    .with_context(|| format!("parse {}", cfg_path.display()))?;
    if cfg.version != 1 {
        anyhow::bail!(
            "{}: unsupported fisheye-solve config version {}",
            ds.name,
            cfg.version
        );
    }
    anyhow::ensure!(
        ds.inputs.len() >= 2,
        "{}: fisheye solve needs at least 2 inputs",
        ds.name
    );

    // Step 1: real-detector alignment for control points. Pixel-space
    // matching is lens-model independent; the model matters at the solve.
    let mut config = aurastitch_core::alignment::AlignmentPipelineConfig::default();
    match cfg.detector.trim().to_ascii_lowercase().as_str() {
        "orb_rust" | "orb-rust" => {
            config.feature_config.detector = aurastitch_core::alignment::FeatureDetector::OrbRust;
        }
        other => anyhow::bail!("{}: unknown detector '{}'", ds.name, other),
    }
    config.generate_debug_artifacts = false;
    let alignment = aurastitch_core::alignment::AlignmentPipeline::new(config)
        .align_paths(&ds.inputs)
        .map_err(|e| anyhow::anyhow!("{}: alignment failed: {e}", ds.name))?;
    anyhow::ensure!(
        alignment.success,
        "{}: alignment reported failure (pairs matched: {})",
        ds.name,
        alignment.report.summary.num_pairs_matched
    );
    anyhow::ensure!(
        alignment.control_points.len() >= cfg.min_control_points,
        "{}: expected >= {} control points, got {}",
        ds.name,
        cfg.min_control_points,
        alignment.control_points.len()
    );

    // Step 2: solve through the equidistant model.
    let fisheye = cfg.fisheye.to_params();
    let first = image::open(&ds.inputs[0])?;
    let (w, h) = (first.width(), first.height());
    let images: Vec<aurastitch_project::ProjectImageV1> = ds
        .inputs
        .iter()
        .enumerate()
        .map(|(i, path)| aurastitch_project::ProjectImageV1 {
            id: i as u32,
            image: aurastitch_project::ImageRef {
                path: std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: None,
            camera_metadata_override: None,
            lens_group_id: Some("lg0".to_string()),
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
        })
        .collect();
    let mut group = aurastitch_core::lens::LensGroup {
        id: "lg0".to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: aurastitch_core::lens::LensParams::from_image_size_default(w, h),
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    aurastitch_project::lens_db::set_lens_group_model(
        &mut group,
        aurastitch_core::lens::LensModelKind::FisheyeEquidistant,
        fisheye,
        Some((w, h)),
    );
    let mut project = aurastitch_project::fixture_project(images);
    project.lens_groups = vec![group];
    let cps: Vec<aurastitch_core::control_points::ControlPoint> = alignment
        .control_points
        .iter()
        .enumerate()
        .map(|(i, cp)| aurastitch_core::control_points::ControlPoint {
            id: Some(format!("auto_{i}")),
            image_i: cp.image_i,
            image_j: cp.image_j,
            point_i: [cp.x_i as f64, cp.y_i as f64],
            point_j: [cp.x_j as f64, cp.y_j as f64],
            enabled: Some(true),
            weight: Some(1.0),
        })
        .collect();
    project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: cps,
        },
    ));

    let artifacts_dir = args.artifacts_dir.join("fisheye_solve").join(&ds.name);
    std::fs::create_dir_all(&artifacts_dir)?;
    let proj_path = artifacts_dir.join("fisheye.aurastitch.json");
    project.editor.output_width = 512;
    project.editor.output_height = 256;
    project.save_json(&proj_path)?;

    let mut pipeline = aurastitch_pipeline::Pipeline::new(artifacts_dir.join(".aurastitch-cache"));
    pipeline.set_gpu_enabled(false);
    let artifacts = pipeline
        .compute_alignment_artifacts(
            &proj_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .map_err(|e| anyhow::anyhow!("{}: pipeline BA failed: {e}", ds.name))?;

    let mean_px = artifacts.ba.mean_reprojection_error;
    anyhow::ensure!(
        mean_px < cfg.max_mean_reprojection_px,
        "{}: fisheye solve must be sub-pixel (< {} px), got {mean_px} px",
        ds.name,
        cfg.max_mean_reprojection_px
    );

    // Step 3: every solved camera carries the fisheye lens (the render warp
    // dispatches sampling on the pose lens kind).
    for cam in &artifacts.ba.cameras {
        let lens = cam
            .lens
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{}: solved camera missing lens params", ds.name))?;
        anyhow::ensure!(
            lens.kind == aurastitch_core::lens::LensModelKind::FisheyeEquidistant,
            "{}: solved camera lens is {:?}, expected FisheyeEquidistant",
            ds.name,
            lens.kind
        );
        anyhow::ensure!(
            lens.fisheye.format == fisheye.format,
            "{}: solved camera fisheye format {:?} != fixture {:?}",
            ds.name,
            lens.fisheye.format,
            fisheye.format
        );
    }

    // Step 4: gauge-invariant yaw span vs fixture truth (first vs last shot).
    anyhow::ensure!(
        artifacts.ba.cameras.len() >= 2,
        "{}: expected >= 2 solved cameras",
        ds.name
    );
    let y0 = yaw_deg(&artifacts.ba.cameras[0].rotation);
    let y_last = yaw_deg(&artifacts.ba.cameras[artifacts.ba.cameras.len() - 1].rotation);
    let mut span = (y_last - y0).abs();
    if span > 180.0 {
        span = 360.0 - span;
    }
    anyhow::ensure!(
        (span - cfg.expected_yaw_span_deg).abs() <= cfg.yaw_span_tol_deg,
        "{}: solved yaw span {span:.3}deg outside fixture truth {} +- {}deg",
        ds.name,
        cfg.expected_yaw_span_deg,
        cfg.yaw_span_tol_deg
    );

    // Step 5: circles of 180 degrees cover every direction within 90 degrees of
    // an axis, so together they cover 180 degrees plus the yaw span of the
    // canvas width.
    let mut pixels = aurastitch_core::render::InMemoryTiledOutput::default();
    pipeline
        .render_final_to_output(
            &proj_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut pixels,
        )
        .map_err(|e| anyhow::anyhow!("{}: render failed: {e}", ds.name))?;
    let pano = pixels.into_image_rgba8()?;
    let covered = pano.pixels().filter(|p| p[3] == 255).count() as f64
        / f64::from(pano.width() * pano.height());
    let expected_coverage = (180.0 + span) / 360.0;
    tracing::info!(
        "fisheye-solve {}: the render covers {covered:.4} of the canvas, expected {expected_coverage:.4}",
        ds.name
    );
    anyhow::ensure!(
        (covered - expected_coverage).abs() <= 0.03,
        "{}: the render covers {covered:.4} of the canvas, the lenses see {expected_coverage:.4}",
        ds.name
    );
    let pano = image::DynamicImage::ImageRgba8(pano);
    pano.save(artifacts_dir.join("panorama.png"))?;
    let pano_baseline = ds.baseline.with_file_name("panorama.png");

    let measured = FisheyeSolveBaseline {
        version: 1,
        control_points: alignment.control_points.len(),
        mean_reprojection_error_px: mean_px,
        yaw_span_deg: span,
    };
    std::fs::write(
        artifacts_dir.join("solve.measured.json"),
        serde_json::to_vec_pretty(&measured)?,
    )?;
    tracing::info!(
        "fisheye-solve {}: {} cps, mean reprojection {mean_px:.4}px, yaw span {span:.3}deg",
        ds.name,
        measured.control_points
    );
    if args.update_baseline {
        ensure_parent(&ds.baseline)?;
        std::fs::write(&ds.baseline, serde_json::to_string_pretty(&measured)?)?;
        pano.save(&pano_baseline)?;
        tracing::info!("updated fisheye-solve baseline {}", ds.baseline.display());
        return Ok(());
    }

    let baseline_bytes = std::fs::read(&ds.baseline).map_err(|e| {
        anyhow::anyhow!(
            "baseline missing {}: {e} (run --dataset {} --update-baseline)",
            ds.baseline.display(),
            ds.name
        )
    })?;
    let expected: FisheyeSolveBaseline = serde_json::from_slice(&baseline_bytes)?;
    anyhow::ensure!(expected.version == 1, "unexpected baseline version");
    let tol = cfg.baseline_tol;
    let mean_diff = (expected.mean_reprojection_error_px - mean_px).abs();
    let span_diff = (expected.yaw_span_deg - span).abs();
    anyhow::ensure!(
        expected.control_points == alignment.control_points.len(),
        "{}: control point count drifted: baseline {} got {}",
        ds.name,
        expected.control_points,
        alignment.control_points.len()
    );
    anyhow::ensure!(
        mean_diff <= tol.mean_abs,
        "{}: mean reprojection drift {mean_diff:.4} > {} (baseline {:.4} got {mean_px:.4})",
        ds.name,
        tol.mean_abs,
        expected.mean_reprojection_error_px
    );
    anyhow::ensure!(
        span_diff <= tol.yaw_span_abs,
        "{}: yaw span drift {span_diff:.4} > {} (baseline {:.4} got {span:.4})",
        ds.name,
        tol.yaw_span_abs,
        expected.yaw_span_deg
    );

    let baseline =
        image::open(&pano_baseline).with_context(|| format!("read {}", pano_baseline.display()))?;
    let score = crate::ssim::ssim(&pano, &baseline)?;
    anyhow::ensure!(
        score >= args.min_ssim,
        "{}: SSIM {score:.4} below {} (render in {})",
        ds.name,
        args.min_ssim,
        artifacts_dir.display()
    );
    Ok(())
}
