mod calibration;
mod datasets;
mod dual_fisheye_dataset;
mod fisheye_solve;
#[cfg(test)]
mod masking;
mod out_of_core;
// The runner only asks which photos are missing; `fetch-photos` uses the rest.
#[allow(dead_code)]
mod photos;
mod quality_lab;
mod ssim;
mod synthetic_photo;

use anyhow::Context as _;
use clap::Parser;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Mean reprojection limit for datasets that do not set their own.
pub(crate) const DEFAULT_MAX_MEAN_REPROJECTION_PX: f64 = 1.0;

#[derive(Parser, Debug)]
#[command(name = "aurastitch-tests")]
#[command(about = "Baseline-driven regression runner for AuraStitch")]
struct Args {
    /// Run a specific dataset (default: all).
    #[arg(long)]
    dataset: Option<String>,

    /// Update baseline outputs instead of asserting.
    #[arg(long, default_value_t = false)]
    update_baseline: bool,

    #[arg(long, default_value_t = 0.95)]
    min_ssim: f64,

    /// Mean reprojection limit in pixels. Default: the dataset's own limit
    /// (`quality_lab.json`), else 1.
    #[arg(long)]
    max_mean_reprojection: Option<f64>,

    /// Where to write failure artifacts (diff/metrics).
    #[arg(long, default_value = "target/aurastitch-tests")]
    artifacts_dir: PathBuf,

    /// Allow running even if lens heuristics warn (passed to core).
    #[arg(long, default_value_t = true)]
    force: bool,

    /// Generate a deterministic synthetic-photo dataset into the
    /// datasets dir instead of running gates. One of: "parallax",
    /// "rolling-shutter", "fisheye", "multirow", "multirow-2x4",
    /// "dual-fisheye", "hdr-brackets", "moving-subject", "patch-content",
    /// "out-of-core".
    #[arg(long)]
    generate_synthetic_photo: Option<String>,

    /// Add a real-photo gate from your own photos: copies images from --dataset-dir into datasets/real-<name>/,
    /// writes the quality_lab.json + README, and prints the follow-up
    /// baseline commands.
    #[arg(long)]
    add_real_dataset: Option<String>,

    /// Source directory of the photos for --add-real-dataset.
    #[arg(long, requires = "add_real_dataset")]
    dataset_dir: Option<PathBuf>,

    /// Reprojection gate (px) recorded in the new dataset's README for
    /// --add-real-dataset (the runner flag is applied per run).
    #[arg(long, default_value_t = 10.0)]
    threshold: f64,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let args = Args::parse();

    // Fixture/tooling modes first: they do not run gates.
    if let Some(kind) = &args.generate_synthetic_photo {
        let datasets_dir = datasets::datasets_dir();
        let dir = match kind.as_str() {
            "parallax" | "rolling-shutter" => {
                let (name, spec, tags) = if kind == "parallax" {
                    (
                        "synthetic-photo-parallax",
                        synthetic_photo::parallax_spec(),
                        vec!["synthetic", "parallax", "handheld", "translation"],
                    )
                } else {
                    (
                        "synthetic-photo-rolling-shutter",
                        synthetic_photo::rolling_shutter_spec(),
                        vec!["synthetic", "rolling-shutter", "pan"],
                    )
                };
                synthetic_photo::write_synthetic_photo_dataset(&datasets_dir, name, &spec, &tags)?
            }
            "fisheye" => {
                let dir = synthetic_photo::write_synthetic_photo_dataset(
                    &datasets_dir,
                    "synthetic-photo-fisheye",
                    &synthetic_photo::fisheye_spec(),
                    &["synthetic", "circular-fisheye", "equidistant"],
                )?;
                write_fisheye_solve_config(&dir)?;
                dir
            }
            "multirow" => synthetic_photo::write_synthetic_photo_dataset(
                &datasets_dir,
                "synthetic-photo-multirow",
                &synthetic_photo::multirow_spec(),
                &["synthetic", "multirow", "two-axis-rotation"],
            )?,
            "multirow-2x4" => synthetic_photo::write_synthetic_photo_dataset(
                &datasets_dir,
                "synthetic-photo-multirow-2x4",
                &synthetic_photo::multirow_2x4_spec(),
                &["synthetic", "multirow", "two-axis-rotation", "2x4-grid"],
            )?,
            "dual-fisheye" => {
                synthetic_photo::write_dual_fisheye_dataset(&datasets_dir, "dual-fisheye-oneshot")?
            }
            "hdr-brackets" => synthetic_photo::write_hdr_bracket_dataset(
                &datasets_dir,
                "final-quality-hdr-brackets",
            )?,
            "moving-subject" => synthetic_photo::write_moving_subject_dataset(
                &datasets_dir,
                "final-quality-moving-subject",
            )?,
            "patch-content" => synthetic_photo::write_patch_content_dataset(
                &datasets_dir,
                "final-quality-patch-content",
            )?,
            "out-of-core" => {
                synthetic_photo::write_out_of_core_dataset(&datasets_dir, "out-of-core-spill")?
            }
            other => anyhow::bail!(
                "unknown synthetic-photo kind '{other}' (expected parallax | rolling-shutter | \
fisheye | multirow | multirow-2x4 | dual-fisheye | hdr-brackets | moving-subject | patch-content | \
out-of-core)"
            ),
        };
        tracing::info!(
            "wrote dataset {} — next: refresh its baseline \
(`--dataset <name> --update-baseline`, plus the fisheye solve baseline), verify without \
--update-baseline, and commit the directory",
            dir.display()
        );
        return Ok(());
    }

    if let Some(name) = &args.add_real_dataset {
        let source = args
            .dataset_dir
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("--add-real-dataset requires --dataset-dir <photos>"))?;
        let dir = add_real_dataset(&datasets::datasets_dir(), name, source, args.threshold)?;
        tracing::info!(
            "wrote real dataset skeleton {} — next: cargo run -p aurastitch-tests -- \
--dataset real-{name} --max-mean-reprojection {} --update-baseline, \
verify it passes WITHOUT --update-baseline, then commit the directory",
            dir.display(),
            args.threshold
        );
        return Ok(());
    }

    let dataset_names = match &args.dataset {
        Some(name) => vec![name.clone()],
        None => datasets::list_datasets()?,
    };

    let mut failures = 0u32;
    for name in dataset_names {
        if let Err(e) = run_dataset(&args, &name) {
            failures += 1;
            tracing::error!("dataset {name} failed: {e:#}");
        }
    }

    if failures > 0 {
        anyhow::bail!("{failures} dataset(s) failed");
    }

    Ok(())
}

/// Turn a folder of your own photos into a
/// `real-<name>` gate skeleton. Copies (never moves) the images so the repo
/// gate is self-contained, writes the quality-lab case + a provenance README
/// with the blanks to fill in.
fn add_real_dataset(
    datasets_dir: &std::path::Path,
    name: &str,
    source_dir: &std::path::Path,
    threshold_px: f64,
) -> anyhow::Result<std::path::PathBuf> {
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        anyhow::bail!("dataset name must be lowercase ascii/dash: {name}");
    }
    let dir = datasets_dir.join(format!("real-{name}"));
    if dir.exists() {
        anyhow::bail!("dataset dir already exists: {}", dir.display());
    }
    std::fs::create_dir_all(&dir)?;
    let is_image = |p: &std::path::Path| {
        matches!(
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref(),
            Some("jpg") | Some("jpeg") | Some("png") | Some("tif") | Some("tiff")
        )
    };
    let mut inputs: Vec<std::path::PathBuf> = std::fs::read_dir(source_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_image(p))
        .collect();
    inputs.sort();
    if inputs.len() < 2 {
        std::fs::remove_dir(&dir).ok();
        anyhow::bail!("need at least 2 images in {}", source_dir.display());
    }
    for src in &inputs {
        let dst = dir.join(
            src.file_name()
                .ok_or_else(|| anyhow::anyhow!("bad path {}", src.display()))?,
        );
        std::fs::copy(src, &dst)
            .with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
    }
    let case = serde_json::json!({
        "version": 1,
        "tags": ["real-photo"],
        "min_opaque_fraction": 0.01,
        "max_mean_reprojection_px": 10,
        "min_ssim": 0.995,
        "diagnostic_variants": [],
    });
    std::fs::write(
        dir.join("quality_lab.json"),
        serde_json::to_vec_pretty(&case)?,
    )?;
    let names: Vec<String> = inputs
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .collect();
    let readme = format!(
        "# real-{name}

A regression gate made from real photos.

## Provenance (fill in)

- Captured: <date>
- Device/lens: <device>
- Capture class: <handheld parallax | mixed focal | rolling shutter | moving objects | low texture>
- Gate: mean reprojection <= {threshold_px}px (recommended start; tighten once green)

## Images

{}

## Refresh baselines

1. `cargo run -p aurastitch-tests --release -- --dataset real-{name} --max-mean-reprojection {threshold_px} --update-baseline`
2. Re-run without `--update-baseline` — it must pass before committing.
",
        names.iter().map(|n| format!("- {n}")).collect::<Vec<_>>().join("
")
    );
    std::fs::write(dir.join("README.md"), readme)?;
    Ok(dir)
}

/// Post-update verification for the intentional `--update-baseline`
/// regeneration workflow: after writing a new image baseline, re-run the same
/// SSIM comparison against the file we just wrote and report the result, so
/// the overwrite stays visible/verifiable instead of exiting silently.
fn verify_written_image_baseline(
    ds_name: &str,
    what: &str,
    out_img: &image::DynamicImage,
    baseline_path: &std::path::Path,
    min_ssim: f64,
) -> anyhow::Result<()> {
    let bytes = std::fs::read(baseline_path)
        .map_err(|e| anyhow::anyhow!("re-read fresh baseline {}: {e}", baseline_path.display()))?;
    let baseline = image::load_from_memory(&bytes)
        .map_err(|e| anyhow::anyhow!("fresh baseline decode {}: {e}", baseline_path.display()))?;
    let score = ssim::ssim(out_img, &baseline)?;
    if score < min_ssim {
        anyhow::bail!(
            "fresh baseline {}/{what} self-verify SSIM {:.4} below threshold {:.4} ({})",
            ds_name,
            score,
            min_ssim,
            baseline_path.display()
        );
    }
    println!(
        "update-baseline verify: {ds_name}/{what} ssim {score:.4} >= {min_ssim:.4} (baseline replaced)"
    );
    Ok(())
}

/// JSON counterpart: parse the freshly written baseline back and check the
/// round-trip matches what was serialized (integrity check; no thresholds).
fn verify_written_json_baseline<T: serde::Serialize>(
    ds_name: &str,
    what: &str,
    expected: &T,
    baseline_path: &std::path::Path,
) -> anyhow::Result<()> {
    let bytes = std::fs::read(baseline_path)
        .map_err(|e| anyhow::anyhow!("re-read fresh baseline {}: {e}", baseline_path.display()))?;
    let parsed: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| anyhow::anyhow!("fresh baseline decode {}: {e}", baseline_path.display()))?;
    let expected_value = serde_json::to_value(expected).map_err(|e| {
        anyhow::anyhow!(
            "re-serialize fresh baseline {}: {e}",
            baseline_path.display()
        )
    })?;
    anyhow::ensure!(
        parsed == expected_value,
        "fresh baseline {ds_name}/{what} does not round-trip ({})",
        baseline_path.display()
    );
    println!("update-baseline verify: {ds_name}/{what} json round-trip OK (baseline replaced)");
    Ok(())
}

fn print_baselines_replaced_banner(ds_name: &str) {
    println!("==============================================================");
    println!(
        "BASELINES REPLACED for '{ds_name}' — rerun the suite (without \
--update-baseline) to verify"
    );
    println!("==============================================================");
}

fn run_dataset(args: &Args, name: &str) -> anyhow::Result<()> {
    let ds = datasets::load_dataset(name)?;
    tracing::info!("running dataset {} ({} inputs)", ds.name, ds.inputs.len());

    match ds.pipeline {
        datasets::DatasetPipeline::MockPreview => run_dataset_mock(args, &ds),
        datasets::DatasetPipeline::FinalQualityRender => run_dataset_final_quality(args, &ds),
        datasets::DatasetPipeline::CalibrationFit => {
            calibration::run_calibration_fit_dataset(args, &ds)
        }
        datasets::DatasetPipeline::ProjectPreview => run_dataset_project_preview(args, &ds),
        datasets::DatasetPipeline::PlanarMosaic => run_dataset_planar_mosaic(args, &ds),
        datasets::DatasetPipeline::AlignmentAssistantPack => {
            run_dataset_alignment_assistant(args, &ds)
        }
        datasets::DatasetPipeline::SequencePack => run_dataset_sequence_pack(args, &ds),
        datasets::DatasetPipeline::RealPhotoStitch => quality_lab::run_real_photo(args, &ds),
        datasets::DatasetPipeline::FisheyeSolve => {
            fisheye_solve::run_fisheye_solve_dataset(args, &ds)
        }
        datasets::DatasetPipeline::DualFisheyeSplit => {
            dual_fisheye_dataset::run_dual_fisheye_dataset(args, &ds)
        }
        datasets::DatasetPipeline::OutOfCoreRender => {
            out_of_core::run_out_of_core_dataset(args, &ds)
        }
        datasets::DatasetPipeline::SeamConstraints => run_dataset_seam_constraints(args, &ds),
    }
}

/// The fisheye dataset's solve gate config (written together with the
/// fixture so thresholds live next to the fixture they gate).
fn write_fisheye_solve_config(dir: &std::path::Path) -> anyhow::Result<()> {
    let cfg = serde_json::json!({
        "version": 1,
        "fisheye": { "format": "circular", "fov_deg": 180.0 },
        "detector": "orb_rust",
        "min_control_points": 8,
        "max_mean_reprojection_px": 1.0,
        "expected_yaw_span_deg": 28.0,
        "yaw_span_tol_deg": 1.5,
        "baseline_tol": { "mean_abs": 0.05, "yaw_span_abs": 0.25 }
    });
    std::fs::write(dir.join("fisheye.json"), serde_json::to_vec_pretty(&cfg)?)?;
    // Document the solve gate in the dataset README (append; the generic
    // writer already explained regeneration).
    let readme_path = dir.join("README.md");
    let mut readme = std::fs::read_to_string(&readme_path).unwrap_or_default();
    readme.push_str(
        "\n## Solve gate\n\n\
`fisheye.json` drives the `FisheyeSolve` dataset pipeline: real-detector\n\
(orb_rust, compiled into BOTH builds) alignment must produce >= 8 control\n\
points, the project solve THROUGH `LensModelKind::FisheyeEquidistant` must\n\
land mean reprojection < 1.0 px, every solved camera must carry the fisheye\n\
lens, and the solved yaw span must recover the fixture truth (28deg +- 1.5).\n",
    );
    std::fs::write(&readme_path, readme)?;
    Ok(())
}

#[derive(Debug, Clone, serde::Deserialize)]
struct SequencePackConfigV1 {
    version: u32,
    /// Kind label used for documentation/debugging (e.g. "timelapse" or "video").
    #[serde(default)]
    kind: String,
    output_width: u32,
    output_height: u32,
    /// BA backend used for per-frame alignment.
    /// Supported: "in-process"|"noop".
    ba_backend: String,
    /// Per-frame inputs.
    frames: Vec<SequencePackFrameV1>,

    /// Upper bound on allowed drift (max rotation delta in degrees).
    #[serde(default)]
    max_rotation_angle_deg_threshold: Option<f64>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct SequencePackFrameV1 {
    name: String,
    images: Vec<String>,
    /// Horizontal control-point delta applied to image_j in pixels to induce small, deterministic drift.
    #[serde(default)]
    cp_delta_x_px: f64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SequencePackBaselineV1 {
    version: u32,
    frames: Vec<SequencePackFrameBaselineV1>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SequencePackFrameBaselineV1 {
    name: String,
    mean_reprojection_error_px: f64,
    reference_mean_reprojection_error_px: Option<f64>,
    delta_mean_reprojection_error_px: Option<f64>,
    max_rotation_angle_deg: f64,
    max_translation_delta: Option<f64>,
    missing_pairs: u32,
    new_pairs: u32,
}

fn run_dataset_sequence_pack(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    use aurastitch_core::ba_backend::BaBackend;
    use aurastitch_core::render::TiledOutput as _;

    let cfg_path = ds
        .sequence_config
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing sequence.json for {}", ds.name))?;
    let cfg_bytes = std::fs::read(cfg_path)?;
    let cfg: SequencePackConfigV1 = serde_json::from_slice(&cfg_bytes)?;
    if cfg.version != 1 {
        anyhow::bail!(
            "unsupported sequence config version {} (expected 1)",
            cfg.version
        );
    }
    if cfg.frames.len() < 2 {
        anyhow::bail!("sequence dataset {} needs at least 2 frames", ds.name);
    }

    if !cfg.kind.trim().is_empty() {
        tracing::info!("sequence pack kind: {}", cfg.kind.trim());
    }

    let dataset_dir = cfg_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let baseline_dir = ds.baseline.clone();
    let baseline_frames_dir = baseline_dir.join("frames");
    let drift_baseline_path = ds
        .baseline_metrics
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing drift baseline path for {}", ds.name))?;

    let ba_backend = match cfg.ba_backend.trim().to_ascii_lowercase().as_str() {
        "noop" => BaBackend::Noop,
        _ => BaBackend::InProcess,
    };
    let lock_poses = matches!(ba_backend, BaBackend::Noop);

    // Build a deterministic reference alignment lock from the first frame.
    let cache_dir = args
        .artifacts_dir
        .join("cache")
        .join("sequence")
        .join(&ds.name);
    std::fs::create_dir_all(&cache_dir)?;
    let mut pipe = aurastitch_pipeline::Pipeline::new(cache_dir);
    pipe.set_gpu_enabled(false);
    pipe.set_metrics_enabled(false);

    let ref_frame = &cfg.frames[0];
    let reference_project_path = args
        .artifacts_dir
        .join("sequence")
        .join(&ds.name)
        .join(format!("{}.reference.project.json", ref_frame.name));
    datasets::ensure_parent(&reference_project_path)?;

    let reference_project = build_sequence_frame_project(
        dataset_dir,
        cfg.output_width,
        cfg.output_height,
        ref_frame,
        None,
        false,
    )?;
    reference_project.save_json(&reference_project_path)?;

    let reference_artifacts = pipe.compute_alignment_artifacts(
        &reference_project_path,
        &reference_project,
        BaBackend::InProcess,
    )?;
    let lock = alignment_lock_from_alignment_artifacts(&reference_artifacts);

    // Run frames.
    let mut frame_baselines: Vec<SequencePackFrameBaselineV1> = Vec::new();
    for f in &cfg.frames {
        let proj_path = args
            .artifacts_dir
            .join("sequence")
            .join(&ds.name)
            .join(format!("{}.project.json", f.name));
        datasets::ensure_parent(&proj_path)?;

        let proj = build_sequence_frame_project(
            dataset_dir,
            cfg.output_width,
            cfg.output_height,
            f,
            Some(lock.clone()),
            lock_poses,
        )?;
        proj.save_json(&proj_path)?;

        // Render final output.
        let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
        let _ = pipe.render_final_to_output(&proj_path, &proj, ba_backend.clone(), &mut out)?;
        let rgba = out
            .read_to_vec_rgba8()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let (w, h) = out.dimensions().unwrap_or((0, 0));
        let img = image::RgbaImage::from_raw(w, h, rgba)
            .ok_or_else(|| anyhow::anyhow!("failed to materialize output image"))?;
        let out_img = image::DynamicImage::ImageRgba8(img);

        // Drift report from alignment artifacts.
        let align = pipe.compute_alignment_artifacts(&proj_path, &proj, ba_backend.clone())?;
        let drift = aurastitch_pipeline::sequence::compute_sequence_drift_report(
            &lock,
            &align.obs_schema,
            &align.ba,
            None,
        )?;

        if let Some(max_rot) = cfg.max_rotation_angle_deg_threshold {
            if drift.max_rotation_angle_deg > max_rot {
                anyhow::bail!(
                    "sequence drift exceeded threshold on {}: {:.6}deg > {:.6}deg",
                    f.name,
                    drift.max_rotation_angle_deg,
                    max_rot
                );
            }
        }

        let frame_base = SequencePackFrameBaselineV1 {
            name: f.name.clone(),
            mean_reprojection_error_px: drift.mean_reprojection_error_px,
            reference_mean_reprojection_error_px: drift.reference_mean_reprojection_error_px,
            delta_mean_reprojection_error_px: drift.delta_mean_reprojection_error_px,
            max_rotation_angle_deg: drift.max_rotation_angle_deg,
            max_translation_delta: drift.max_translation_delta,
            missing_pairs: drift.pairs.missing_pairs,
            new_pairs: drift.pairs.new_pairs,
        };
        frame_baselines.push(frame_base);

        let baseline_img_path = baseline_frames_dir.join(format!("{}.ppm", f.name));

        if args.update_baseline {
            datasets::ensure_parent(&baseline_img_path)?;
            out_img.save(&baseline_img_path)?;
            verify_written_image_baseline(
                &ds.name,
                &format!("frame/{}", f.name),
                &out_img,
                &baseline_img_path,
                args.min_ssim,
            )?;
        } else {
            let baseline_bytes = std::fs::read(&baseline_img_path).map_err(|e| {
                anyhow::anyhow!("baseline missing {}: {e}", baseline_img_path.display())
            })?;
            let baseline_img = image::load_from_memory(&baseline_bytes)
                .map_err(|e| anyhow::anyhow!("baseline decode: {e}"))?;
            let score = ssim::ssim(&out_img, &baseline_img)?;
            if score < args.min_ssim {
                let diff = ssim::diff_image(&out_img, &baseline_img)?;
                let diff_path = args
                    .artifacts_dir
                    .join("diff")
                    .join(format!("{}.{}.diff.png", ds.name, f.name));
                datasets::ensure_parent(&diff_path)?;
                diff.save(&diff_path)?;
                anyhow::bail!(
                    "SSIM {:.4} below threshold {:.4} for {} (diff at {})",
                    score,
                    args.min_ssim,
                    f.name,
                    diff_path.display()
                );
            }
        }
    }

    let baseline = SequencePackBaselineV1 {
        version: 1,
        frames: frame_baselines,
    };

    if args.update_baseline {
        datasets::ensure_parent(drift_baseline_path)?;
        std::fs::write(drift_baseline_path, serde_json::to_vec_pretty(&baseline)?)?;
        verify_written_json_baseline(&ds.name, "drift", &baseline, drift_baseline_path)?;
        print_baselines_replaced_banner(&ds.name);
        return Ok(());
    }

    let expected_bytes = std::fs::read(drift_baseline_path).map_err(|e| {
        anyhow::anyhow!(
            "baseline drift missing {}: {e}",
            drift_baseline_path.display()
        )
    })?;
    let expected: SequencePackBaselineV1 = serde_json::from_slice(&expected_bytes)?;
    anyhow::ensure!(
        expected.version == 1,
        "unexpected drift baseline version {}",
        expected.version
    );
    anyhow::ensure!(
        expected.frames.len() == baseline.frames.len(),
        "drift baseline frame count mismatch: expected {} got {}",
        expected.frames.len(),
        baseline.frames.len()
    );

    for (a, b) in expected.frames.iter().zip(baseline.frames.iter()) {
        anyhow::ensure!(a.name == b.name, "frame name mismatch");
        let tol = 1e-6f64.max(a.mean_reprojection_error_px.abs() * 1e-6);
        if (a.mean_reprojection_error_px - b.mean_reprojection_error_px).abs() > tol {
            anyhow::bail!(
                "mean reprojection mismatch for {}: expected {:.9} got {:.9}",
                a.name,
                a.mean_reprojection_error_px,
                b.mean_reprojection_error_px
            );
        }
        let tol_rot = 1e-6f64.max(a.max_rotation_angle_deg.abs() * 1e-6);
        if (a.max_rotation_angle_deg - b.max_rotation_angle_deg).abs() > tol_rot {
            anyhow::bail!(
                "max rotation mismatch for {}: expected {:.9} got {:.9}",
                a.name,
                a.max_rotation_angle_deg,
                b.max_rotation_angle_deg
            );
        }
        if a.missing_pairs != b.missing_pairs || a.new_pairs != b.new_pairs {
            anyhow::bail!(
                "pair delta mismatch for {}: expected missing={} new={} got missing={} new={}",
                a.name,
                a.missing_pairs,
                a.new_pairs,
                b.missing_pairs,
                b.new_pairs
            );
        }

        // Optional float fields should be stable, but allow tiny numeric variance
        // across platforms/parallelism.
        match (a.max_translation_delta, b.max_translation_delta) {
            (None, None) => {}
            (Some(e), Some(g)) => {
                let tol = 1e-6f64.max(e.abs() * 1e-6);
                if (e - g).abs() > tol {
                    anyhow::bail!(
                        "max translation mismatch for {}: expected {:.9} got {:.9}",
                        a.name,
                        e,
                        g
                    );
                }
            }
            _ => anyhow::bail!("max translation presence mismatch for {}", a.name),
        }
        match (
            a.reference_mean_reprojection_error_px,
            b.reference_mean_reprojection_error_px,
        ) {
            (None, None) => {}
            (Some(e), Some(g)) => {
                let tol = 1e-6f64.max(e.abs() * 1e-6);
                if (e - g).abs() > tol {
                    anyhow::bail!(
                        "reference reprojection mismatch for {}: expected {:.9} got {:.9}",
                        a.name,
                        e,
                        g
                    );
                }
            }
            _ => anyhow::bail!("reference reprojection presence mismatch for {}", a.name),
        }
        match (
            a.delta_mean_reprojection_error_px,
            b.delta_mean_reprojection_error_px,
        ) {
            (None, None) => {}
            (Some(e), Some(g)) => {
                let tol = 1e-6f64.max(e.abs() * 1e-6);
                if (e - g).abs() > tol {
                    anyhow::bail!(
                        "delta reprojection mismatch for {}: expected {:.9} got {:.9}",
                        a.name,
                        e,
                        g
                    );
                }
            }
            _ => anyhow::bail!("delta reprojection presence mismatch for {}", a.name),
        }
    }

    Ok(())
}

fn build_sequence_frame_project(
    dataset_dir: &std::path::Path,
    output_width: u32,
    output_height: u32,
    frame: &SequencePackFrameV1,
    lock: Option<aurastitch_project::SequenceAlignmentLockV1>,
    lock_poses: bool,
) -> anyhow::Result<aurastitch_project::AuraProjectV1> {
    use anyhow::Context as _;
    use image::GenericImageView as _;
    anyhow::ensure!(
        frame.images.len() >= 2,
        "frame {} needs at least 2 images",
        frame.name
    );

    // Load the first image to pick reasonable control point coordinates.
    let first_path = dataset_dir.join(&frame.images[0]);
    let bytes =
        std::fs::read(&first_path).with_context(|| format!("read {}", first_path.display()))?;
    let img0 = image::load_from_memory(&bytes)
        .with_context(|| format!("decode {}", first_path.display()))?;
    let (iw, ih) = img0.dimensions();

    // Deterministic control point grid.
    let cols = 4u32;
    let rows = 3u32;
    let mx = (iw / 8).max(1);
    let my = (ih / 8).max(1);

    let mut cps: Vec<aurastitch_core::control_points::ControlPoint> = Vec::new();
    let mut cp_id = 0u32;
    for ry in 0..rows {
        for cx in 0..cols {
            let x = if cols <= 1 {
                (iw / 2) as f64
            } else {
                let t = (cx as f64) / ((cols - 1) as f64);
                (mx as f64) + t * ((iw.saturating_sub(mx * 2)) as f64)
            };
            let y = if rows <= 1 {
                (ih / 2) as f64
            } else {
                let t = (ry as f64) / ((rows - 1) as f64);
                (my as f64) + t * ((ih.saturating_sub(my * 2)) as f64)
            };
            cps.push(aurastitch_core::control_points::ControlPoint {
                id: Some(format!("cp_{cp_id}")),
                image_i: 0,
                image_j: 1,
                point_i: [x, y],
                point_j: [x + frame.cp_delta_x_px, y],
                enabled: Some(true),
                weight: Some(1.0),
            });
            cp_id = cp_id.saturating_add(1);
        }
    }

    let images: Vec<aurastitch_project::ProjectImageV1> = frame
        .images
        .iter()
        .enumerate()
        .map(|(i, rel)| aurastitch_project::ProjectImageV1 {
            id: i as u32,
            image: aurastitch_project::ImageRef {
                path: dataset_dir.join(rel),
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
        })
        .collect();

    let mut proj = aurastitch_project::fixture_project(images);
    proj.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: cps,
        },
    ));
    proj.output.format = "png".to_string();
    proj.editor.output_width = output_width;
    proj.editor.output_height = output_height;
    proj.editor.projection = aurastitch_core::Projection::Spherical;

    if let Some(lock) = lock {
        proj.sequence = Some(aurastitch_project::SequenceSettingsV1 {
            enabled: true,
            lock: aurastitch_project::SequenceLockPolicyV1 {
                lock_poses,
                lock_lens: true,
                lock_distortion: true,
                lock_principal_point: true,
                lock_shift: true,
                lock_viewpoint: true,
                lock_rolling_shutter: true,
            },
            alignment_lock: Some(lock),
        });
    }

    proj.validate_basic()?;
    Ok(proj)
}

fn alignment_lock_from_alignment_artifacts(
    artifacts: &aurastitch_pipeline::AlignmentArtifacts,
) -> aurastitch_project::SequenceAlignmentLockV1 {
    let pairs =
        aurastitch_pipeline::sequence::connected_pairs_from_observations(&artifacts.obs_schema);
    let cameras = artifacts
        .ba
        .cameras
        .iter()
        .map(|c| aurastitch_project::SequenceCameraSeedV1 {
            rotation: c.rotation,
            translation: c.translation,
            focal_length_px: Some(c.focal_length_px),
            lens: c.lens,
            ca: c.ca,
        })
        .collect::<Vec<_>>();
    aurastitch_project::SequenceAlignmentLockV1 {
        version: 1,
        created_at: None,
        cameras,
        connected_pairs: pairs.into_iter().collect(),
        reference_mean_reprojection_error_px: Some(artifacts.ba.mean_reprojection_error),
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct AlignmentAssistantDatasetConfigV1 {
    version: u32,
    #[serde(default = "default_alignment_preset")]
    alignment_preset: String,
    #[serde(default)]
    sensitivity_preset: String,
    #[serde(default)]
    exclude_from_mask_red: bool,
    #[serde(default = "default_mask_red_threshold")]
    mask_red_threshold: u8,
    #[serde(default)]
    exclusion_rects: BTreeMap<u32, Vec<AlignmentAssistantRectV1>>,
    #[serde(default)]
    masks: BTreeMap<u32, GeneratedMaskV1>,
    inputs: Vec<GeneratedImageV1>,
    #[serde(default)]
    compare_against_default: bool,
    expect: AlignmentAssistantExpectV1,
}

fn default_alignment_preset() -> String {
    "fast".to_string()
}

fn default_mask_red_threshold() -> u8 {
    128
}

#[derive(Debug, Clone, serde::Deserialize)]
struct AlignmentAssistantRectV1 {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum GeneratedImageKindV1 {
    Solid,
    VerticalStep,
    HorizontalStep,
    Checker,
    HashNoise,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct GeneratedImageV1 {
    kind: GeneratedImageKindV1,
    w: u32,
    h: u32,
    #[serde(default)]
    a: u8,
    #[serde(default)]
    b: u8,
    #[serde(default)]
    x: u32,
    #[serde(default)]
    y: u32,
    #[serde(default = "default_checker_cell")]
    cell: u32,
}

fn default_checker_cell() -> u32 {
    16
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum GeneratedMaskKindV1 {
    Empty,
    RedRect,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct GeneratedMaskV1 {
    kind: GeneratedMaskKindV1,
    w: u32,
    h: u32,
    #[serde(default)]
    x: u32,
    #[serde(default)]
    y: u32,
    #[serde(default)]
    rect_w: u32,
    #[serde(default)]
    rect_h: u32,
    #[serde(default)]
    value: u8,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct AlignmentAssistantExpectV1 {
    success: bool,
    #[serde(default)]
    min_control_points: u32,
    #[serde(default)]
    max_control_points: Option<u32>,
    #[serde(default)]
    missing_pairs: Vec<[u32; 2]>,
    #[serde(default)]
    require_improves_over_default: bool,
}

fn matching_sensitivity_from_str(s: &str) -> aurastitch_core::alignment::MatchingSensitivityPreset {
    match s.trim().to_ascii_lowercase().as_str() {
        "dark_low_texture" | "dark" | "night" => {
            aurastitch_core::alignment::MatchingSensitivityPreset::DarkLowTexture
        }
        _ => aurastitch_core::alignment::MatchingSensitivityPreset::Default,
    }
}

fn alignment_cfg_from_str(s: &str) -> aurastitch_core::alignment::AlignmentPipelineConfig {
    match s.trim().to_ascii_lowercase().as_str() {
        "fast" => aurastitch_core::alignment::AlignmentPipelineConfig::fast(),
        "accurate" => aurastitch_core::alignment::AlignmentPipelineConfig::accurate(),
        _ => aurastitch_core::alignment::AlignmentPipelineConfig::default(),
    }
}

fn generate_image(spec: &GeneratedImageV1) -> image::DynamicImage {
    let w = spec.w.max(1);
    let h = spec.h.max(1);
    let mut g = image::GrayImage::new(w, h);
    match spec.kind {
        GeneratedImageKindV1::Solid => {
            for y in 0..h {
                for x in 0..w {
                    g.put_pixel(x, y, image::Luma([spec.a]));
                }
            }
        }
        GeneratedImageKindV1::VerticalStep => {
            let edge_x = spec.x.min(w);
            for y in 0..h {
                for x in 0..w {
                    let v = if x < edge_x { spec.a } else { spec.b };
                    g.put_pixel(x, y, image::Luma([v]));
                }
            }
        }
        GeneratedImageKindV1::HorizontalStep => {
            let edge_y = spec.y.min(h);
            for y in 0..h {
                for x in 0..w {
                    let v = if y < edge_y { spec.a } else { spec.b };
                    g.put_pixel(x, y, image::Luma([v]));
                }
            }
        }
        GeneratedImageKindV1::Checker => {
            let cell = spec.cell.max(1);
            for y in 0..h {
                for x in 0..w {
                    let cx = (x / cell) % 2;
                    let cy = (y / cell) % 2;
                    let v = if (cx ^ cy) == 0 { spec.a } else { spec.b };
                    g.put_pixel(x, y, image::Luma([v]));
                }
            }
        }
        GeneratedImageKindV1::HashNoise => {
            let lo = spec.a.min(spec.b);
            let hi = spec.a.max(spec.b);
            let span = (hi as u32)
                .saturating_sub(lo as u32)
                .saturating_add(1)
                .max(1);
            for y in 0..h {
                for x in 0..w {
                    // Deterministic integer hash; good enough for a synthetic fixture.
                    let mut v = x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663);
                    v ^= v >> 13;
                    v = v.wrapping_mul(1274126177);
                    v ^= v >> 16;
                    let pix = lo.wrapping_add((v % span) as u8);
                    g.put_pixel(x, y, image::Luma([pix]));
                }
            }
        }
    }
    image::DynamicImage::ImageLuma8(g)
}

fn generate_mask(spec: &GeneratedMaskV1) -> aurastitch_core::render::MaskImage {
    let w = spec.w.max(1);
    let h = spec.h.max(1);
    let mut m = aurastitch_core::render::MaskImage::new_empty(w, h);
    match spec.kind {
        GeneratedMaskKindV1::Empty => {}
        GeneratedMaskKindV1::RedRect => {
            let x0 = spec.x.min(w);
            let y0 = spec.y.min(h);
            let x1 = (x0.saturating_add(spec.rect_w)).min(w);
            let y1 = (y0.saturating_add(spec.rect_h)).min(h);
            for y in y0..y1 {
                for x in x0..x1 {
                    let idx = ((y as usize) * (w as usize) + (x as usize)) * 3;
                    m.values[idx] = spec.value;
                }
            }
        }
    }
    m
}

fn run_dataset_alignment_assistant(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    use aurastitch_core::alignment::AlignmentPipeline;

    let dataset_dir = datasets::datasets_dir().join(&ds.name);
    let cfg_path = dataset_dir.join("assistant.json");
    let bytes = std::fs::read(&cfg_path)
        .map_err(|e| anyhow::anyhow!("missing assistant config {}: {e}", cfg_path.display()))?;
    let cfg: AlignmentAssistantDatasetConfigV1 = serde_json::from_slice(&bytes)
        .map_err(|e| anyhow::anyhow!("assistant config parse {}: {e}", cfg_path.display()))?;
    if cfg.version != 1 {
        anyhow::bail!(
            "unsupported assistant config version {} (expected 1)",
            cfg.version
        );
    }
    if cfg.inputs.len() < 2 {
        anyhow::bail!(
            "assistant dataset {} needs at least 2 generated inputs",
            ds.name
        );
    }

    let images: Vec<image::DynamicImage> = cfg.inputs.iter().map(generate_image).collect();
    let mut masks: BTreeMap<u32, aurastitch_core::render::MaskImage> = BTreeMap::new();
    for (&id, ms) in &cfg.masks {
        masks.insert(id, generate_mask(ms));
    }
    let mut rects: BTreeMap<u32, Vec<aurastitch_core::alignment::features::ExclusionRect>> =
        BTreeMap::new();
    for (&id, rs) in &cfg.exclusion_rects {
        rects.insert(
            id,
            rs.iter()
                .map(|r| aurastitch_core::alignment::features::ExclusionRect {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                })
                .collect(),
        );
    }

    let mut preset_cfg = alignment_cfg_from_str(&cfg.alignment_preset);
    preset_cfg.sensitivity_preset = matching_sensitivity_from_str(&cfg.sensitivity_preset);
    preset_cfg.assistant.missing_pairs_cap = 50;
    preset_cfg.cp_exclusion.exclude_from_mask_red = cfg.exclude_from_mask_red;
    preset_cfg.cp_exclusion.mask_red_threshold = cfg.mask_red_threshold;
    preset_cfg.generate_debug_artifacts = false;

    let pipe = AlignmentPipeline::new(preset_cfg);
    let res = pipe.align_images_with_masks(&images, None, Some(&masks), Some(&rects))?;

    // Write artifacts for debugging.
    let out_dir = args
        .artifacts_dir
        .join("alignment_assistant")
        .join(&ds.name);
    std::fs::create_dir_all(&out_dir)?;

    if let Some(rep) = res.report.control_point_assistant.as_ref() {
        std::fs::write(
            out_dir.join("assistant_report.json"),
            serde_json::to_vec_pretty(rep)?,
        )?;
    }

    #[derive(serde::Serialize)]
    struct PairRow {
        i: u32,
        j: u32,
        valid: bool,
        reason: Option<String>,
        keypoints_i: u32,
        keypoints_j: u32,
        raw_matches: u32,
        inliers: u32,
        inlier_ratio: f32,
        mean_residual_px: f32,
    }
    #[derive(serde::Serialize)]
    struct MatchGraphDebugV1 {
        version: u32,
        pairs: Vec<PairRow>,
    }
    let mut pairs = Vec::new();
    for mr in &res.match_results {
        let di = res
            .detections
            .get(mr.pair.i as usize)
            .map(|d| d.count() as u32)
            .unwrap_or(0);
        let dj = res
            .detections
            .get(mr.pair.j as usize)
            .map(|d| d.count() as u32)
            .unwrap_or(0);
        pairs.push(PairRow {
            i: mr.pair.i,
            j: mr.pair.j,
            valid: mr.is_valid(),
            reason: mr.rejection_reason.clone(),
            keypoints_i: di,
            keypoints_j: dj,
            raw_matches: mr.num_raw_matches,
            inliers: mr.num_inliers,
            inlier_ratio: mr.inlier_ratio,
            mean_residual_px: mr.residuals.mean_px,
        });
    }
    std::fs::write(
        out_dir.join("match_graph.json"),
        serde_json::to_vec_pretty(&MatchGraphDebugV1 { version: 1, pairs })?,
    )?;

    #[derive(serde::Serialize)]
    struct ResidualHistogramV1 {
        version: u32,
        bucket_px: f32,
        max_px: f32,
        counts: Vec<u32>,
    }
    let bucket_px = 0.5f32;
    let max_px = 10.0f32;
    let buckets = ((max_px / bucket_px).ceil() as usize).max(1);
    let mut counts = vec![0u32; buckets];
    for mr in &res.match_results {
        for km in &mr.inlier_matches {
            let e = km.reprojection_error_px;
            if !e.is_finite() || e < 0.0 {
                continue;
            }
            let idx = ((e / bucket_px).floor() as usize).min(counts.len() - 1);
            counts[idx] = counts[idx].saturating_add(1);
        }
    }
    std::fs::write(
        out_dir.join("residual_histogram.json"),
        serde_json::to_vec_pretty(&ResidualHistogramV1 {
            version: 1,
            bucket_px,
            max_px,
            counts,
        })?,
    )?;

    // Assertions.
    let cp_count = res.control_points.len() as u32;
    if cfg.expect.success {
        if !res.success {
            anyhow::bail!(
                "expected success but pipeline reported failure (artifacts at {})",
                out_dir.display()
            );
        }
        if cp_count < cfg.expect.min_control_points {
            anyhow::bail!(
                "expected at least {} control points, got {} (artifacts at {})",
                cfg.expect.min_control_points,
                cp_count,
                out_dir.display()
            );
        }
    } else {
        if cp_count > 0 {
            anyhow::bail!(
                "expected no control points, got {} (artifacts at {})",
                cp_count,
                out_dir.display()
            );
        }
    }
    if let Some(max_cp) = cfg.expect.max_control_points {
        if cp_count > max_cp {
            anyhow::bail!(
                "expected at most {} control points, got {} (artifacts at {})",
                max_cp,
                cp_count,
                out_dir.display()
            );
        }
    }

    let missing_pairs: Vec<[u32; 2]> = res
        .report
        .control_point_assistant
        .as_ref()
        .map(|r| {
            r.missing_pairs
                .iter()
                .map(|p| [p.image_i, p.image_j])
                .collect()
        })
        .unwrap_or_default();
    if missing_pairs != cfg.expect.missing_pairs {
        anyhow::bail!(
            "missing_pairs mismatch: expected {:?} got {:?} (artifacts at {})",
            cfg.expect.missing_pairs,
            missing_pairs,
            out_dir.display()
        );
    }

    if cfg.compare_against_default || cfg.expect.require_improves_over_default {
        let mut def_cfg = alignment_cfg_from_str(&cfg.alignment_preset);
        def_cfg.sensitivity_preset = aurastitch_core::alignment::MatchingSensitivityPreset::Default;
        def_cfg.assistant.missing_pairs_cap = 50;
        def_cfg.cp_exclusion.exclude_from_mask_red = cfg.exclude_from_mask_red;
        def_cfg.cp_exclusion.mask_red_threshold = cfg.mask_red_threshold;
        def_cfg.generate_debug_artifacts = false;
        let def_pipe = AlignmentPipeline::new(def_cfg);
        let def_res =
            def_pipe.align_images_with_masks(&images, None, Some(&masks), Some(&rects))?;
        let def_cp = def_res.control_points.len() as u32;
        let def_rep = def_res
            .report
            .control_point_assistant
            .clone()
            .unwrap_or_else(|| {
                aurastitch_core::alignment::assistant::ControlPointAssistantReportV1 {
                    version: 1,
                    total_pairs_considered: 0,
                    missing_pairs_cap: 0,
                    missing_pairs: Vec::new(),
                }
            });
        std::fs::write(
            out_dir.join("default_assistant_report.json"),
            serde_json::to_vec_pretty(&def_rep)?,
        )?;

        if cfg.expect.require_improves_over_default && cp_count <= def_cp {
            anyhow::bail!(
                "expected preset to improve over default (cp {} vs {}), but did not (artifacts at {})",
                cp_count,
                def_cp,
                out_dir.display()
            );
        }
    }

    Ok(())
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct PlanarMosaicSolutionBaselineV1 {
    version: u32,
    model: String,
    reference_image_id: u32,
    canvas_from_image: Vec<[f64; 9]>,
    bounds: aurastitch_core::mosaic::PlanarBounds,
}

fn run_dataset_planar_mosaic(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    use aurastitch_core::render::TiledOutput as _;

    let project_path = ds
        .project_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing project_path for {}", ds.name))?;
    let proj = aurastitch_project::AuraProjectV1::load_json(project_path)?;

    if proj.stitch_mode != aurastitch_core::types::StitchMode::PlanarMosaic {
        anyhow::bail!(
            "dataset {} project.stitch_mode must be planar_mosaic",
            ds.name
        );
    }

    // Load inputs.
    let mut images = Vec::new();
    for p in &ds.inputs {
        let bytes = std::fs::read(p)?;
        images.push(image::load_from_memory(&bytes)?);
    }
    let image_sizes: Vec<(u32, u32)> = images.iter().map(|im| (im.width(), im.height())).collect();

    // Build correspondences from manual control points (required for these fixtures).
    let cps = proj.control_points.as_ref().ok_or_else(|| {
        anyhow::anyhow!("planar mosaic dataset {} missing control_points", ds.name)
    })?;
    type ControlPointsByPair = BTreeMap<(u32, u32), Vec<([f64; 2], [f64; 2])>>;
    let mut by_pair = ControlPointsByPair::new();
    match cps {
        aurastitch_core::control_points::ControlPoints::V1(v1) => {
            for cp in &v1.points {
                if cp.enabled.unwrap_or(true) {
                    by_pair
                        .entry((cp.image_i, cp.image_j))
                        .or_default()
                        .push((cp.point_i, cp.point_j));
                }
            }
        }
        other => {
            anyhow::bail!(
                "planar mosaic dataset {} expects control_points V1 (got {:?})",
                ds.name,
                other
            );
        }
    }
    let pairs: Vec<aurastitch_core::mosaic::PairCorrespondencesV1> = by_pair
        .into_iter()
        .filter(|(_k, pts)| !pts.is_empty())
        .map(|((i, j), pts)| aurastitch_core::mosaic::PairCorrespondencesV1 { i, j, points: pts })
        .collect();

    let model = proj.planar.transform_model;
    // Manual CP fixtures should not require large inlier counts.
    let ransac = aurastitch_core::mosaic::PlanarRansacConfigV1 {
        min_inliers: match model {
            aurastitch_core::types::PlanarTransformModel::Affine => 3,
            aurastitch_core::types::PlanarTransformModel::Homography => 4,
        },
        ..Default::default()
    };
    let pair_xforms =
        aurastitch_core::mosaic::estimate_planar_pair_transforms(model, &pairs, ransac);
    let ref_id = proj.planar.reference_image_id.unwrap_or(0);
    let sol = aurastitch_core::mosaic::solve_planar_mosaic_v1(&image_sizes, ref_id, &pair_xforms)?;

    let baseline_solution_path = ds
        .baseline_metrics
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing baseline_metrics for {}", ds.name))?;
    let sol_baseline = PlanarMosaicSolutionBaselineV1 {
        version: 1,
        model: proj.planar.transform_model.as_str().to_string(),
        reference_image_id: sol.reference_image_id,
        canvas_from_image: sol.canvas_from_image.clone(),
        bounds: sol.bounds,
    };

    // Run pipeline final render (RGBA8) so this exercises the same path as the app.
    let cache_dir = args
        .artifacts_dir
        .join("cache")
        .join("planar_mosaic")
        .join(&ds.name);
    std::fs::create_dir_all(&cache_dir)?;
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_metrics, _cameras, _exposure, _seam, _stats, run_report) = pipeline
        .render_final_to_output(
            project_path,
            &proj,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut out,
        )?;

    // Write report artifact.
    datasets::ensure_parent(&args.artifacts_dir)?;
    let report_path = args
        .artifacts_dir
        .join("reports")
        .join(format!("{}.planar.run_report.json", ds.name));
    datasets::ensure_parent(&report_path)?;
    std::fs::write(&report_path, serde_json::to_vec_pretty(&run_report)?)?;

    let rgba = out
        .read_to_vec_rgba8()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let (w, h) = out.dimensions().unwrap();
    let img = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| anyhow::anyhow!("failed to materialize output image"))?;
    let out_img = image::DynamicImage::ImageRgba8(img);

    if args.update_baseline {
        datasets::ensure_parent(&ds.baseline)?;
        out_img.save(&ds.baseline)?;
        datasets::ensure_parent(baseline_solution_path)?;
        std::fs::write(
            baseline_solution_path,
            serde_json::to_vec_pretty(&sol_baseline)?,
        )?;
        verify_written_image_baseline(&ds.name, "image", &out_img, &ds.baseline, args.min_ssim)?;
        verify_written_json_baseline(&ds.name, "solution", &sol_baseline, baseline_solution_path)?;
        tracing::info!(
            "updated planar mosaic baselines {} and {}",
            ds.baseline.display(),
            baseline_solution_path.display()
        );
        print_baselines_replaced_banner(&ds.name);
        return Ok(());
    }

    // Compare image with SSIM.
    let baseline_bytes = std::fs::read(&ds.baseline)
        .map_err(|e| anyhow::anyhow!("baseline missing {}: {e}", ds.baseline.display()))?;
    let baseline_img = image::load_from_memory(&baseline_bytes)
        .map_err(|e| anyhow::anyhow!("baseline decode: {e}"))?;
    let score = ssim::ssim(&out_img, &baseline_img)?;
    tracing::info!("ssim({}) = {:.4}", ds.name, score);
    if score < args.min_ssim {
        let diff = ssim::diff_image(&out_img, &baseline_img)?;
        let diff_path = args
            .artifacts_dir
            .join("diff")
            .join(format!("{}.diff.png", ds.name));
        datasets::ensure_parent(&diff_path)?;
        diff.save(&diff_path)?;
        anyhow::bail!(
            "SSIM {:.4} below threshold {:.4} (diff at {})",
            score,
            args.min_ssim,
            diff_path.display()
        );
    }

    // Compare solution baseline.
    let expected_bytes = std::fs::read(baseline_solution_path).map_err(|e| {
        anyhow::anyhow!(
            "baseline solution missing {}: {e}",
            baseline_solution_path.display()
        )
    })?;
    let expected: PlanarMosaicSolutionBaselineV1 = serde_json::from_slice(&expected_bytes)?;
    if expected.reference_image_id != sol.reference_image_id {
        anyhow::bail!(
            "reference_image_id mismatch: expected {} got {}",
            expected.reference_image_id,
            sol.reference_image_id
        );
    }
    if expected.canvas_from_image.len() != sol.canvas_from_image.len() {
        anyhow::bail!(
            "canvas_from_image length mismatch: expected {} got {}",
            expected.canvas_from_image.len(),
            sol.canvas_from_image.len()
        );
    }
    // Compare the warp matrices themselves: a changed transform must fail even
    // when the matrix count matches. Epsilon-compared so cross-platform float
    // noise stays tolerated.
    for (i, (a, b)) in expected
        .canvas_from_image
        .iter()
        .zip(sol.canvas_from_image.iter())
        .enumerate()
    {
        const MAT_TOL: f64 = 1e-6;
        for (ai, bi) in a.iter().zip(b.iter()) {
            if (ai - bi).abs() > MAT_TOL {
                anyhow::bail!(
                    "canvas_from_image[{i}] mismatch: expected {ai:.9} got {bi:.9} (tol={MAT_TOL})"
                );
            }
        }
    }
    Ok(())
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct ProjectPreviewAlignmentBaselineV1 {
    version: u32,
    mean_reprojection_error_px: f64,
    ba_backend: String,
    rig_present: bool,
    cameras: usize,
    observations: usize,
}

fn run_dataset_project_preview(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    let project_path = ds
        .project_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing project_path for {}", ds.name))?;
    let proj = aurastitch_project::AuraProjectV1::load_json(project_path)?;

    let cache_dir = args
        .artifacts_dir
        .join("cache")
        .join("project_preview")
        .join(&ds.name);
    std::fs::create_dir_all(&cache_dir)?;
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);

    let align = pipeline.compute_alignment_artifacts(
        project_path,
        &proj,
        aurastitch_core::ba_backend::BaBackend::InProcess,
    )?;
    let preview = pipeline.stitch_preview(
        project_path,
        &proj,
        aurastitch_core::ba_backend::BaBackend::InProcess,
    )?;

    let out_img = image::load_from_memory(&preview.preview_png)?;

    // Write artifacts.
    datasets::ensure_parent(&args.artifacts_dir)?;
    let report_path = args
        .artifacts_dir
        .join("reports")
        .join(format!("{}.preview.run_report.json", ds.name));
    datasets::ensure_parent(&report_path)?;
    std::fs::write(
        &report_path,
        serde_json::to_vec_pretty(&preview.run_report)?,
    )?;

    let baseline_metrics_path = ds
        .baseline_metrics
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing baseline_metrics path for {}", ds.name))?;

    let baseline_metrics = ProjectPreviewAlignmentBaselineV1 {
        version: 1,
        mean_reprojection_error_px: align.ba.mean_reprojection_error,
        ba_backend: "in-process".to_string(),
        rig_present: align.obs_schema.rig.is_some(),
        cameras: align.ba.cameras.len(),
        observations: align.obs_schema.observations.len(),
    };

    if !baseline_metrics.mean_reprojection_error_px.is_finite() {
        anyhow::bail!(
            "mean reprojection is not finite ({})",
            baseline_metrics.mean_reprojection_error_px
        );
    }

    if args.update_baseline {
        datasets::ensure_parent(&ds.baseline)?;
        out_img.save(&ds.baseline)?;
        datasets::ensure_parent(baseline_metrics_path)?;
        std::fs::write(
            baseline_metrics_path,
            serde_json::to_vec_pretty(&baseline_metrics)?,
        )?;
        verify_written_image_baseline(&ds.name, "image", &out_img, &ds.baseline, args.min_ssim)?;
        verify_written_json_baseline(
            &ds.name,
            "alignment",
            &baseline_metrics,
            baseline_metrics_path,
        )?;
        tracing::info!(
            "updated project preview baselines {} and {}",
            ds.baseline.display(),
            baseline_metrics_path.display()
        );
        print_baselines_replaced_banner(&ds.name);
        return Ok(());
    }

    // Compare preview image.
    let baseline_bytes = std::fs::read(&ds.baseline)
        .map_err(|e| anyhow::anyhow!("baseline missing {}: {e}", ds.baseline.display()))?;
    let baseline_img = image::load_from_memory(&baseline_bytes)
        .map_err(|e| anyhow::anyhow!("baseline decode: {e}"))?;
    let score = ssim::ssim(&out_img, &baseline_img)?;
    tracing::info!("ssim({}) = {:.4}", ds.name, score);
    if score < args.min_ssim {
        let diff = ssim::diff_image(&out_img, &baseline_img)?;
        let diff_path = args
            .artifacts_dir
            .join("diff")
            .join(format!("{}.diff.png", ds.name));
        datasets::ensure_parent(&diff_path)?;
        diff.save(&diff_path)?;
        anyhow::bail!(
            "SSIM {:.4} below threshold {:.4} (diff at {})",
            score,
            args.min_ssim,
            diff_path.display()
        );
    }

    // Compare alignment metrics.
    let baseline_bytes = std::fs::read(baseline_metrics_path).map_err(|e| {
        anyhow::anyhow!(
            "baseline metrics missing {}: {e}",
            baseline_metrics_path.display()
        )
    })?;
    let expected: ProjectPreviewAlignmentBaselineV1 = serde_json::from_slice(&baseline_bytes)?;
    let tol = 1e-3f64.max(expected.mean_reprojection_error_px.abs() * 1e-3);
    if (expected.mean_reprojection_error_px - baseline_metrics.mean_reprojection_error_px).abs()
        > tol
    {
        anyhow::bail!(
            "mean reprojection mismatch: expected {:.6} got {:.6} (tol={:.6})",
            expected.mean_reprojection_error_px,
            baseline_metrics.mean_reprojection_error_px,
            tol
        );
    }
    if expected.rig_present != baseline_metrics.rig_present {
        anyhow::bail!(
            "rig_present mismatch: expected {} got {}",
            expected.rig_present,
            baseline_metrics.rig_present
        );
    }
    if expected.cameras != baseline_metrics.cameras {
        anyhow::bail!(
            "camera count mismatch: expected {} got {}",
            expected.cameras,
            baseline_metrics.cameras
        );
    }
    if expected.observations != baseline_metrics.observations {
        anyhow::bail!(
            "observation count mismatch: expected {} got {}",
            expected.observations,
            baseline_metrics.observations
        );
    }
    Ok(())
}

/// SEAM_EDITING E3: a project with committed hard seam constraints must (a)
/// render baseline-stable, (b) respect every pin in the solved seam map
/// through the render path, and (c) leave the camera solution untouched.
fn run_dataset_seam_constraints(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    let project_path = ds
        .project_path
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing project_path for {}", ds.name))?;
    let proj = aurastitch_project::AuraProjectV1::load_json(project_path)?;
    if proj.seam_constraints.is_none() {
        anyhow::bail!("seam constraints dataset {} has no constraints", ds.name);
    }
    if proj.photometric.seam != "on" {
        anyhow::bail!(
            "seam constraints dataset {} must set photometric.seam=on",
            ds.name
        );
    }

    let cache_dir = args
        .artifacts_dir
        .join("cache")
        .join("seam_constraints")
        .join(&ds.name);
    std::fs::create_dir_all(&cache_dir)?;
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);

    let align = pipeline.compute_alignment_artifacts(
        project_path,
        &proj,
        aurastitch_core::ba_backend::BaBackend::InProcess,
    )?;
    let preview = pipeline.stitch_preview(
        project_path,
        &proj,
        aurastitch_core::ba_backend::BaBackend::InProcess,
    )?;

    let out_img = image::load_from_memory(&preview.preview_png)?;
    let seam = preview
        .seam
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("seam must be on for {}", ds.name))?;

    // Pin gate: materialize the authored constraints at the solve resolution
    // (the exact helper the pipeline uses) and check every pin against the
    // solved labels, sampled proportionally like the overlays.
    let project_dir = project_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let (out_w, out_h) = proj.editor.output_size();
    let field = aurastitch_project::load_seam_constraints_field(project_dir, &proj, out_w, out_h)?
        .ok_or_else(|| anyhow::anyhow!("constraint sidecar missing for {}", ds.name))?;
    let (sw, sh) = seam.dimensions();
    let mut pins_checked = 0usize;
    for y in 0..field.height {
        for x in 0..field.width {
            let v = field.pins[(y as usize) * (field.width as usize) + (x as usize)];
            if v == 0 {
                continue;
            }
            let label = seam.label_at((x * sw) / field.width, (y * sh) / field.height);
            if label != v - 1 {
                anyhow::bail!(
                    "pin violated at ({x},{y}): constraint pins image {} but seam label is {label}",
                    v - 1
                );
            }
            pins_checked += 1;
        }
    }
    if pins_checked == 0 {
        anyhow::bail!("pin gate checked no pixels — constraint field is empty");
    }
    tracing::info!(
        "pin gate: {pins_checked} constrained pixels respected in {}",
        ds.name
    );

    // Write artifacts.
    datasets::ensure_parent(&args.artifacts_dir)?;
    let report_path = args
        .artifacts_dir
        .join("reports")
        .join(format!("{}.preview.run_report.json", ds.name));
    datasets::ensure_parent(&report_path)?;
    std::fs::write(
        &report_path,
        serde_json::to_vec_pretty(&preview.run_report)?,
    )?;

    let baseline_metrics_path = ds
        .baseline_metrics
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing baseline_metrics path for {}", ds.name))?;
    let baseline_metrics = ProjectPreviewAlignmentBaselineV1 {
        version: 1,
        mean_reprojection_error_px: align.ba.mean_reprojection_error,
        ba_backend: "in-process".to_string(),
        rig_present: align.obs_schema.rig.is_some(),
        cameras: align.ba.cameras.len(),
        observations: align.obs_schema.observations.len(),
    };
    if !baseline_metrics.mean_reprojection_error_px.is_finite() {
        anyhow::bail!(
            "mean reprojection is not finite ({})",
            baseline_metrics.mean_reprojection_error_px
        );
    }

    if args.update_baseline {
        datasets::ensure_parent(&ds.baseline)?;
        out_img.save(&ds.baseline)?;
        datasets::ensure_parent(baseline_metrics_path)?;
        std::fs::write(
            baseline_metrics_path,
            serde_json::to_vec_pretty(&baseline_metrics)?,
        )?;
        verify_written_image_baseline(&ds.name, "image", &out_img, &ds.baseline, args.min_ssim)?;
        verify_written_json_baseline(
            &ds.name,
            "alignment",
            &baseline_metrics,
            baseline_metrics_path,
        )?;
        tracing::info!(
            "updated seam-constraints baselines {} and {}",
            ds.baseline.display(),
            baseline_metrics_path.display()
        );
        print_baselines_replaced_banner(&ds.name);
        return Ok(());
    }

    // Compare preview image.
    let baseline_bytes = std::fs::read(&ds.baseline)
        .map_err(|e| anyhow::anyhow!("baseline missing {}: {e}", ds.baseline.display()))?;
    let baseline_img = image::load_from_memory(&baseline_bytes)
        .map_err(|e| anyhow::anyhow!("baseline decode: {e}"))?;
    let score = ssim::ssim(&out_img, &baseline_img)?;
    tracing::info!("ssim({}) = {:.4}", ds.name, score);
    if score < args.min_ssim {
        let diff = ssim::diff_image(&out_img, &baseline_img)?;
        let diff_path = args
            .artifacts_dir
            .join("diff")
            .join(format!("{}.diff.png", ds.name));
        datasets::ensure_parent(&diff_path)?;
        diff.save(&diff_path)?;
        anyhow::bail!(
            "SSIM {:.4} below threshold {:.4} (diff at {})",
            score,
            args.min_ssim,
            diff_path.display()
        );
    }

    // Compare alignment metrics (constraint edits must not disturb the solve).
    let baseline_bytes = std::fs::read(baseline_metrics_path).map_err(|e| {
        anyhow::anyhow!(
            "baseline metrics missing {}: {e}",
            baseline_metrics_path.display()
        )
    })?;
    let expected: ProjectPreviewAlignmentBaselineV1 = serde_json::from_slice(&baseline_bytes)?;
    let tol = 1e-3f64.max(expected.mean_reprojection_error_px.abs() * 1e-3);
    if (expected.mean_reprojection_error_px - baseline_metrics.mean_reprojection_error_px).abs()
        > tol
    {
        anyhow::bail!(
            "mean reprojection mismatch: expected {:.6} got {:.6} (tol={:.6})",
            expected.mean_reprojection_error_px,
            baseline_metrics.mean_reprojection_error_px,
            tol
        );
    }
    if expected.cameras != baseline_metrics.cameras
        || expected.observations != baseline_metrics.observations
        || expected.rig_present != baseline_metrics.rig_present
    {
        anyhow::bail!(
            "alignment shape mismatch: expected cameras={} observations={} rig={} got cameras={} observations={} rig={}",
            expected.cameras,
            expected.observations,
            expected.rig_present,
            baseline_metrics.cameras,
            baseline_metrics.observations,
            baseline_metrics.rig_present
        );
    }
    Ok(())
}

fn run_dataset_mock(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    let params = aurastitch_core::StitchParams {
        feature_detector: aurastitch_core::FeatureDetector::Akaze,
        confidence_threshold: 0.8,
        projection: aurastitch_core::Projection::Spherical,
        blend_strength: 5.0,
        force: args.force,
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
    };

    let result = aurastitch_core::stitch_images_mock_only(&ds.inputs, params)?;

    datasets::ensure_parent(&args.artifacts_dir)?;
    let metrics_path = args
        .artifacts_dir
        .join("metrics")
        .join(format!("{}.metrics.json", ds.name));
    datasets::ensure_parent(&metrics_path)?;
    std::fs::write(
        &metrics_path,
        serde_json::to_string_pretty(&result.metrics)?,
    )?;

    let max_mean_px = args
        .max_mean_reprojection
        .unwrap_or(DEFAULT_MAX_MEAN_REPROJECTION_PX);
    if result.metrics.reprojection.mean_px > max_mean_px {
        anyhow::bail!(
            "mean reprojection {:.3}px exceeds max {:.3}px",
            result.metrics.reprojection.mean_px,
            max_mean_px
        );
    }

    if args.update_baseline {
        datasets::ensure_parent(&ds.baseline)?;
        result.preview_image.save(&ds.baseline)?;
        verify_written_image_baseline(
            &ds.name,
            "image",
            &result.preview_image,
            &ds.baseline,
            args.min_ssim,
        )?;
        tracing::info!("updated baseline {}", ds.baseline.display());
        print_baselines_replaced_banner(&ds.name);
        return Ok(());
    }

    let baseline_bytes = std::fs::read(&ds.baseline)
        .map_err(|e| anyhow::anyhow!("baseline missing {}: {e}", ds.baseline.display()))?;
    let baseline = image::load_from_memory(&baseline_bytes)
        .map_err(|e| anyhow::anyhow!("baseline decode: {e}"))?;

    let score = ssim::ssim(&result.preview_image, &baseline)?;
    tracing::info!("ssim({}) = {:.4}", ds.name, score);
    if score < args.min_ssim {
        let diff = ssim::diff_image(&result.preview_image, &baseline)?;
        let diff_path = args
            .artifacts_dir
            .join("diff")
            .join(format!("{}.diff.png", ds.name));
        datasets::ensure_parent(&diff_path)?;
        diff.save(&diff_path)?;
        anyhow::bail!(
            "SSIM {:.4} below threshold {:.4} (diff at {})",
            score,
            args.min_ssim,
            diff_path.display()
        );
    }

    Ok(())
}

#[derive(Debug, Clone, serde::Deserialize)]
struct FinalQualityDatasetConfig {
    final_width: u32,
    final_height: u32,
    cameras: Vec<aurastitch_core::types::CameraPose>,
    #[serde(default)]
    projection: String,
    #[serde(default)]
    masks: BTreeMap<u32, String>,
    #[serde(default)]
    mask_behavior: String,
    #[serde(default)]
    exposure_comp: String,
    #[serde(default)]
    exposure_mode: String,
    #[serde(default)]
    exposure_reference_id: Option<u32>,
    #[serde(default)]
    exposure_gain: BTreeMap<u32, [f32; 3]>,
    #[serde(default)]
    vignetting_strength: Option<f32>,
    #[serde(default)]
    seam: String,
    #[serde(default)]
    blend: String,
    multiband_levels: Option<u32>,
    #[serde(default)]
    feather_radius: u16,
    #[serde(default)]
    seam_mincut_band: u32,
    #[serde(default)]
    seam_mode: String,
    #[serde(default)]
    seam_precision: i32,
    #[serde(default)]
    zero_overlap: bool,
    #[serde(default)]
    require_coarse_coverage: bool,
    #[serde(default)]
    exposure_fusion: bool,
    tile_size: Option<u32>,
    #[serde(default)]
    pub hdr_workflow: String,
    pub tm_exposure: Option<f32>,
    pub tm_gamma: Option<f32>,
    /// Bracket exposure values for the HDR workflows. Must match the image
    /// count when `hdr_expect` is set; ascending order is enforced there.
    #[serde(default)]
    pub exposure_values: Option<Vec<f32>>,
    /// HDR recovery/fusion gate.
    #[serde(default)]
    pub hdr_expect: Option<HdrExpectConfig>,
    /// Patch-content gate.
    #[serde(default)]
    pub patch_expect: Option<PatchExpectConfig>,
    #[serde(default)]
    pub patches: Vec<aurastitch_core::patch::Patch>,

    #[serde(default)]
    pub smart_mask_eval: Option<SmartMaskEvalConfig>,
}

/// HDR gate: the merged radiance must recover the reference bracket over
/// unsaturated reference pixels, and exposure fusion must produce a sane
/// LDR image.
#[derive(Debug, Clone, serde::Deserialize)]
struct HdrExpectConfig {
    /// Index of the EV=1.0 bracket used as the recovery reference.
    reference_bracket: usize,
    /// Max mean relative error of the merged radiance vs the reference
    /// bracket (linear-light decode), over unsaturated reference pixels.
    #[serde(default = "default_hdr_max_rel_err")]
    max_mean_rel_err: f64,
    /// Also run a `hdr::exposure_fusion` smoke render.
    #[serde(default)]
    fusion_smoke: bool,
    #[serde(default = "default_fusion_mean_min")]
    fusion_mean_min: f64,
    #[serde(default = "default_fusion_mean_max")]
    fusion_mean_max: f64,
}

fn default_hdr_max_rel_err() -> f64 {
    0.10
}
fn default_fusion_mean_min() -> f64 {
    1.0
}
fn default_fusion_mean_max() -> f64 {
    254.0
}

/// Patch gate: a patch-free control render must be byte-identical outside
/// the patch regions, the regions must change, and the patched pixels must
/// carry the expected content (mean color within a per-channel distance of
/// the marker).
#[derive(Debug, Clone, serde::Deserialize)]
struct PatchExpectConfig {
    #[serde(default = "default_true")]
    exact_outside: bool,
    /// Expected patched-region mean color (sRGB 8-bit).
    marker_rgb: [u8; 3],
    /// Max per-channel |mean - marker| over the patch regions.
    marker_max_mean_channel_dist: f64,
    /// Min fraction of region pixels that must differ from the control.
    #[serde(default = "default_min_changed_fraction")]
    min_changed_fraction: f64,
}

fn default_true() -> bool {
    true
}
fn default_min_changed_fraction() -> f64 {
    0.9
}

#[derive(Debug, Clone, serde::Deserialize)]
struct SmartMaskEvalConfig {
    /// Deghost parameters used for evaluation and for heuristic mask suggestions.
    ///
    /// Note: `enabled` is forced on for evaluation.
    #[serde(default)]
    deghost: Option<aurastitch_core::deghost::DeghostParams>,
    /// Threshold for selecting ghosty pano pixels when generating suggestions.
    #[serde(default)]
    suggest_ghost_threshold: Option<f32>,
    /// Deviation threshold ratio used when generating suggestions.
    #[serde(default)]
    suggest_dev_ratio: Option<f32>,

    /// If true (default), the dataset run fails when suggestions don't reduce ghost metrics.
    #[serde(default)]
    require_improvement: Option<bool>,
    /// If true (default), the dataset run fails when no non-empty suggestion masks are produced.
    #[serde(default)]
    require_nonempty: Option<bool>,
}

#[derive(Debug, serde::Serialize)]
struct SmartMaskEvalMetrics {
    ghost_mean_before: f64,
    ghost_mean_after: f64,
    ghost_p95_before: f64,
    ghost_p95_after: f64,
    suggested_masks_nonempty: u32,
}

#[derive(Debug, serde::Serialize)]
struct FinalQualityRunMetrics<'a> {
    pipeline: &'a str,
    dataset: &'a str,
    final_width: u32,
    final_height: u32,
    projection: &'a str,
    exposure_comp: &'a str,
    exposure_mode: &'a str,
    seam: &'a str,
    blend: &'a str,
    multiband_levels: Option<u32>,
    feather_radius: u16,
    seam_mincut_band: u32,
    exposure_fusion: bool,
    tile_size: u32,
    ssim: Option<f64>,
    smart_mask: Option<SmartMaskEvalMetrics>,
}

fn seam_preview(seam: &aurastitch_core::seam::SeamMap) -> image::DynamicImage {
    let (w, h) = seam.dimensions();
    let max_dim = 512u32;
    let scale = (w.max(h) as f64 / max_dim as f64).ceil().max(1.0) as u32;
    let pw = (w / scale).max(1);
    let ph = (h / scale).max(1);
    let mut img = image::RgbImage::new(pw, ph);
    for y in 0..ph {
        for x in 0..pw {
            let sx = (x * scale).min(w - 1);
            let sy = (y * scale).min(h - 1);
            let lab = seam.label_at(sx, sy);
            let (r, g, b) = if lab == u16::MAX {
                (0u8, 0u8, 0u8)
            } else {
                let mut v = (lab as u32).wrapping_mul(2654435761);
                v ^= v >> 16;
                (
                    (v & 0xFF) as u8,
                    ((v >> 8) & 0xFF) as u8,
                    ((v >> 16) & 0xFF) as u8,
                )
            };
            img.put_pixel(x, y, image::Rgb([r, g, b]));
        }
    }
    image::DynamicImage::ImageRgb8(img)
}

/// HDR recovery gate: the merged radiance must reproduce the
/// EV=1.0 reference bracket over pixels the reference does not clip. The
/// fixture brackets are linear-light exposure shifts, so the merge model
/// (radiance = decode(v) / ev) is exact up to 8-bit requantization —
/// a broken merge (wrong EV order, missing bracket, decode drift) shows up
/// as a large mean relative error.
fn assert_hdr_recovery(
    expect: &HdrExpectConfig,
    brackets: &[image::DynamicImage],
    radiance: &image::ImageBuffer<image::Rgb<f32>, Vec<f32>>,
) -> anyhow::Result<()> {
    use aurastitch_core::color::transfer::srgb_u8_to_linear_f32;
    let ref_img = brackets
        .get(expect.reference_bracket)
        .ok_or_else(|| anyhow::anyhow!("hdr_expect: reference bracket out of range"))?
        .to_rgb8();
    anyhow::ensure!(
        radiance.dimensions() == ref_img.dimensions(),
        "hdr_expect: radiance dims {:?} != reference bracket dims {:?}",
        radiance.dimensions(),
        ref_img.dimensions()
    );
    let mut rel_sum = 0.0f64;
    let mut counted = 0u64;
    for (x, y, p) in ref_img.enumerate_pixels() {
        // Pixels the reference bracket clips are exactly why the darker
        // brackets exist — they are excluded from the recovery check.
        if p.0.iter().any(|&c| c >= 250) {
            continue;
        }
        let merged = radiance.get_pixel(x, y);
        for ch in 0..3 {
            let expected = f64::from(srgb_u8_to_linear_f32(p.0[ch]));
            let got = f64::from(merged.0[ch]);
            rel_sum += (got - expected).abs() / expected.max(0.01);
            counted += 1;
        }
    }
    anyhow::ensure!(
        counted > 0,
        "hdr_expect: reference bracket has no unsaturated pixels"
    );
    let mean_rel = rel_sum / f64::from(counted as u32);
    anyhow::ensure!(
        mean_rel <= expect.max_mean_rel_err,
        "hdr recovery mean rel err {mean_rel:.4} > {} (merge must reproduce the \
EV=1.0 bracket over unsaturated pixels — check bracket order/values)",
        expect.max_mean_rel_err
    );
    tracing::info!("hdr recovery mean rel err {mean_rel:.4} over {counted} channel samples");
    Ok(())
}

/// HDR fusion smoke gate: `hdr::exposure_fusion` runs over the brackets and
/// produces a non-degenerate LDR mean-luminance band.
fn assert_hdr_fusion_smoke(
    expect: &HdrExpectConfig,
    brackets: &[image::DynamicImage],
) -> anyhow::Result<()> {
    let fused = aurastitch_core::hdr::exposure_fusion(brackets, 1.0, 1.0, 1.0)?;
    let mut sum = 0.0f64;
    let mut n = 0u64;
    for p in fused.to_rgb8().pixels() {
        sum += (f64::from(p.0[0]) + f64::from(p.0[1]) + f64::from(p.0[2])) / 3.0;
        n += 1;
    }
    let mean = if n == 0 { 0.0 } else { sum / n as f64 };
    anyhow::ensure!(
        mean >= expect.fusion_mean_min && mean <= expect.fusion_mean_max,
        "hdr fusion smoke mean luminance {mean:.2} outside [{}, {}]",
        expect.fusion_mean_min,
        expect.fusion_mean_max
    );
    tracing::info!("hdr fusion smoke mean luminance {mean:.2}");
    Ok(())
}

fn run_dataset_final_quality(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    use aurastitch_core::photometric::exposure::ExposureCompensator as _;
    use aurastitch_core::seam::SeamFinder as _;

    let cfg_path = ds
        .final_quality_config
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("missing final_quality.json for {}", ds.name))?;
    let cfg_bytes = std::fs::read(cfg_path)?;
    let cfg: FinalQualityDatasetConfig = serde_json::from_slice(&cfg_bytes)?;

    let projection = {
        let raw = cfg.projection.trim().to_ascii_lowercase();
        let mut key = String::with_capacity(raw.len());
        let mut prev_dash = false;
        for ch in raw.chars() {
            let mapped = match ch {
                '_' | ' ' => '-',
                _ => ch,
            };
            if mapped == '-' {
                if prev_dash {
                    continue;
                }
                prev_dash = true;
                key.push('-');
            } else {
                prev_dash = false;
                key.push(mapped);
            }
        }
        let key = key.trim_matches('-');
        match key {
            "spherical" | "equirectangular" => aurastitch_core::Projection::Spherical,
            "cylindrical" => aurastitch_core::Projection::Cylindrical,
            "mercator" => aurastitch_core::Projection::Mercator,
            "transverse-equirectangular" => aurastitch_core::Projection::TransverseEquirectangular,
            "transverse-cylindrical" => aurastitch_core::Projection::TransverseCylindrical,
            "transverse-mercator" => aurastitch_core::Projection::TransverseMercator,
            "rectilinear" | "rect" | "plane" => aurastitch_core::Projection::Rectilinear,
            "circular-fisheye" | "circular" => aurastitch_core::Projection::CircularFisheye,
            "fullframe-fisheye" | "fullframe" | "full-frame-fisheye" => {
                aurastitch_core::Projection::FullframeFisheye
            }
            "vedutismo" => aurastitch_core::Projection::Vedutismo,
            "transverse-vedutismo" => aurastitch_core::Projection::TransverseVedutismo,
            "stereographic" => aurastitch_core::Projection::Stereographic,
            "stereographic-down" | "stereographic-down-facing" | "stereographic-downfacing" => {
                aurastitch_core::Projection::StereographicDown
            }
            other => {
                anyhow::bail!(
                    "unknown projection '{other}' in final-quality dataset config (a typo must not silently render a different geometry)"
                )
            }
        }
    };

    let mut images = Vec::new();
    for p in &ds.inputs {
        let bytes = std::fs::read(p)?;
        images.push(image::load_from_memory(&bytes)?);
    }

    let dataset_dir = cfg_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut masks = BTreeMap::new();
    for (idx, rel) in cfg.masks.iter() {
        let p = dataset_dir.join(rel);
        let bytes =
            std::fs::read(&p).map_err(|e| anyhow::anyhow!("read mask {}: {e}", p.display()))?;
        let img = image::load_from_memory(&bytes)
            .map_err(|e| anyhow::anyhow!("decode mask {}: {e}", p.display()))?;
        masks.insert(
            *idx,
            aurastitch_core::render::MaskImage::from_image_rgb(&img),
        );
    }

    let exposure_comp = match cfg.exposure_comp.as_str() {
        "off" => aurastitch_core::photometric::exposure::ExposureCompStrength::Off,
        "strong" => aurastitch_core::photometric::exposure::ExposureCompStrength::Strong,
        _ => aurastitch_core::photometric::exposure::ExposureCompStrength::On,
    };
    let exposure_mode = match cfg.exposure_mode.as_str() {
        "rgb" => aurastitch_core::photometric::exposure::ExposureMode::Rgb,
        _ => aurastitch_core::photometric::exposure::ExposureMode::Scalar,
    };
    let seam = match cfg.seam.as_str() {
        "off" => aurastitch_core::final_render_quality::SeamEnable::Off,
        _ => aurastitch_core::final_render_quality::SeamEnable::On,
    };
    let blend = match cfg.blend.as_str() {
        "feather" | "linear" => aurastitch_core::final_render_quality::BlendMode::Feather,
        // The dataset harness never renders gradient blending (not part of
        // any dataset); keep the tiled/stress path explicit about it.
        "gradient" => anyhow::bail!("blend=gradient is not supported by the tiled dataset harness"),
        _ => aurastitch_core::final_render_quality::BlendMode::Multiband,
    };
    let tile_size = cfg.tile_size.unwrap_or(64);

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

    let mask_behavior = match cfg.mask_behavior.as_str() {
        "seam_only" => aurastitch_core::final_render_quality::MaskBehavior::SeamOnly,
        _ => aurastitch_core::final_render_quality::MaskBehavior::Transparent,
    };

    let hdr_workflow = match cfg.hdr_workflow.as_str() {
        "merge" => aurastitch_core::hdr::HdrWorkflow::MergeToHdr,
        "fusion" => aurastitch_core::hdr::HdrWorkflow::ExposureFusion,
        _ => aurastitch_core::hdr::HdrWorkflow::None,
    };

    // If HDR merge is requested, we need to handle brackets.
    // For simplicity in these tests, we'll assume all images are part of one bracket if hdr_workflow is set.
    let (images, masks) = if hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None {
        let exposure_values: Vec<f32> = cfg.exposure_values.clone().unwrap_or_else(|| {
            if images.len() == 2 {
                vec![1.0, 4.0] // Legacy mock default
            } else {
                vec![1.0; images.len()]
            }
        });

        // Bracket sanity: the config must declare one EV per
        // bracket, strictly ascending (exposure ORDER is part of the gate).
        if cfg.hdr_expect.is_some() {
            anyhow::ensure!(
                exposure_values.len() == images.len(),
                "hdr_expect: exposure_values count {} != bracket count {}",
                exposure_values.len(),
                images.len()
            );
            anyhow::ensure!(
                exposure_values.windows(2).all(|w| w[0] < w[1]),
                "hdr_expect: exposure values must be strictly ascending, got {exposure_values:?}"
            );
        }

        let merged = match hdr_workflow {
            aurastitch_core::hdr::HdrWorkflow::MergeToHdr => {
                let radiance = aurastitch_core::hdr::merge_to_radiance(&images, &exposure_values)?;
                if let Some(expect) = cfg.hdr_expect.as_ref() {
                    assert_hdr_recovery(expect, &images, &radiance)?;
                }
                image::DynamicImage::ImageRgb32F(radiance)
            }
            aurastitch_core::hdr::HdrWorkflow::ExposureFusion => {
                aurastitch_core::hdr::exposure_fusion(&images, 1.0, 1.0, 1.0)?
            }
            _ => images
                .first()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("HDR dataset has no images to merge"))?,
        };

        // Exposure-fusion smoke render for HDR datasets: the
        // fusion pipeline must run over the same brackets and land in a
        // sane LDR band regardless of which workflow the render uses.
        if let Some(expect) = cfg.hdr_expect.as_ref().filter(|e| e.fusion_smoke) {
            assert_hdr_fusion_smoke(expect, &images)?;
        }

        // Remap masks: union of all.
        let mut merged_mask: Option<aurastitch_core::render::MaskImage> = None;
        for mask in masks.values() {
            if let Some(mm) = &mut merged_mask {
                for (m_val, &v) in mm.values.iter_mut().zip(mask.values.iter()) {
                    *m_val = (*m_val).max(v);
                }
            } else {
                merged_mask = Some(mask.clone());
            }
        }

        let mut new_masks = BTreeMap::new();
        if let Some(m) = merged_mask {
            new_masks.insert(0, m);
        }

        (vec![merged], new_masks)
    } else {
        (images, masks)
    };

    let cameras = if hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None {
        vec![cfg
            .cameras
            .first()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("HDR dataset config has an empty cameras array"))?]
    } else {
        cfg.cameras.clone()
    };

    let phase = aurastitch_core::final_render_quality::QualityRenderParams {
        render_threads:
            aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: masks.clone(),
        mask_behavior,
        tile_size,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam,
        seam_mode: match cfg.seam_mode.as_str() {
            "" | "simple" => aurastitch_core::final_render_quality::SeamMode::Simple,
            "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
            other => anyhow::bail!("unknown dataset seam mode {other}"),
        },
        seam_params: aurastitch_core::seam::SeamParams {
            mincut_band: cfg.seam_mincut_band,
            precision_log2: cfg.seam_precision,
            ..Default::default()
        },
        priorities: None,
        blend_priorities: None,
        blend,
        multiband_levels: cfg.multiband_levels,
        feather_radius: cfg.feather_radius,
        exposure_fusion: cfg.exposure_fusion,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: cfg.zero_overlap,
        color_policy: aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            "srgb",
            "srgb",
        ),
        view_transform: aurastitch_core::color::ViewTransform::None,
        localwarp: None,
        hole_fill: aurastitch_core::fill::HoleFillParams::default(),
        // Synthetic uniform lens group so `vignetting_strength` actually
        // affects pixels (a cos^4-ish falloff scaled by the strength).
        vignetting: cfg.vignetting_strength.map(|s| {
            let mut by_lens_group = BTreeMap::new();
            by_lens_group.insert(
                "lg0".to_string(),
                aurastitch_core::photometric::vignetting::VignettingParams {
                    enabled: true,
                    terms: 2,
                    b1: -0.35,
                    b2: -0.15,
                    b3: 0.0,
                    strength: s,
                    ..Default::default()
                },
            );
            aurastitch_core::photometric::vignetting::VignettingResult {
                by_lens_group,
                image_lens_group_ids: vec!["lg0".to_string(); images.len()],
                warnings: Vec::new(),
            }
        }),
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: cfg.patches.clone(),
        tonemap: if hdr_workflow == aurastitch_core::hdr::HdrWorkflow::MergeToHdr {
            Some(aurastitch_core::hdr::ToneMapParams {
                exposure: cfg.tm_exposure.unwrap_or(0.0),
                gamma: cfg.tm_gamma.unwrap_or(2.2),
                ..Default::default()
            })
        } else {
            None
        },
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    };

    let exposure = if matches!(
        exposure_comp,
        aurastitch_core::photometric::exposure::ExposureCompStrength::Off
    ) {
        None
    } else {
        let exp_ctx = aurastitch_core::photometric::exposure::ExposureContext {
            excluded_images: None,
            images: &images,
            cameras: &cameras,
            masks: &masks,
            projection: editor.projection,
            params: &aurastitch_core::photometric::exposure::ExposureCompParams {
                strength: exposure_comp,
                mode: exposure_mode,
                reference_image_idx: cfg.exposure_reference_id,
                saturation_threshold: 0.999,
                per_image_gains: {
                    let mut m = BTreeMap::new();
                    for (idx, gain) in &cfg.exposure_gain {
                        m.insert(
                            *idx,
                            aurastitch_core::photometric::exposure::ImageGain {
                                gain_rgb: *gain,
                                enabled: true,
                                group_id: None,
                            },
                        );
                    }
                    m
                },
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

    let gains = exposure
        .as_ref()
        .map(|e| e.gains.clone())
        .unwrap_or_else(|| {
            vec![aurastitch_core::photometric::exposure::ImageGain::default(); images.len()]
        });

    let smart_mask_metrics: Option<SmartMaskEvalMetrics> =
        if let Some(eval) = cfg.smart_mask_eval.as_ref() {
            fn ghost_stats(bias: &aurastitch_core::deghost::DeghostBias) -> (f64, f64) {
                let mut vals: Vec<f64> = Vec::with_capacity(bias.ghost.len());
                for (g, pref) in bias.ghost.iter().zip(bias.preferred_label.iter()) {
                    if *pref == u16::MAX {
                        continue;
                    }
                    vals.push((*g as f64).clamp(0.0, 1.0));
                }
                if vals.is_empty() {
                    return (0.0, 0.0);
                }
                let mean = vals.iter().copied().sum::<f64>() / (vals.len() as f64);
                vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let p95_idx = ((vals.len() - 1) as f64 * 0.95).round() as usize;
                let p95 = *vals.get(p95_idx.min(vals.len() - 1)).unwrap_or(&0.0);
                (mean, p95)
            }

            let mut params =
                eval.deghost
                    .clone()
                    .unwrap_or_else(|| aurastitch_core::deghost::DeghostParams {
                        enabled: true,
                        ghost_res: 0.5,
                        smooth_radius: 0,
                        threshold: 0.05,
                        texture_grad_min: 0.0,
                        ..Default::default()
                    });
            params.enabled = true;

            let bias0 = aurastitch_core::deghost::compute_deghost_bias(
                &images, &cameras, &editor, &masks, &gains, None, &params, "z",
            )?
            .unwrap_or_else(|| aurastitch_core::deghost::DeghostBias {
                out_w: editor.output_width,
                out_h: editor.output_height,
                w: 1,
                h: 1,
                ghost: vec![0.0],
                preferred_label: vec![u16::MAX],
                capture_pass: None,
                dev: vec![vec![0.0; 1]; images.len()],
                params,
            });

            let (mean0, p950) = ghost_stats(&bias0);
            let suggested = aurastitch_core::deghost::suggest_exclude_masks_from_bias(
                &images,
                &cameras,
                &editor,
                None,
                &bias0,
                eval.suggest_ghost_threshold.unwrap_or(0.7),
                eval.suggest_dev_ratio.unwrap_or(0.5),
            )?;

            let mut suggested_nonempty = 0u32;
            let mut merged_masks = masks.clone();
            for (id, sm) in &suggested {
                if sm.values.iter().any(|v| *v != 0) {
                    suggested_nonempty += 1;
                    if let Some(cur) = merged_masks.get_mut(id) {
                        if cur.width == sm.width
                            && cur.height == sm.height
                            && cur.values.len() == sm.values.len()
                        {
                            for (a, b) in cur.values.iter_mut().zip(sm.values.iter()) {
                                *a = (*a).max(*b);
                            }
                        }
                    } else {
                        merged_masks.insert(*id, sm.clone());
                    }
                }
            }

            let bias1 = aurastitch_core::deghost::compute_deghost_bias(
                &images,
                &cameras,
                &editor,
                &merged_masks,
                &gains,
                None,
                &bias0.params,
                "z",
            )?
            .unwrap_or(bias0);

            let (mean1, p951) = ghost_stats(&bias1);
            Some(SmartMaskEvalMetrics {
                ghost_mean_before: mean0,
                ghost_mean_after: mean1,
                ghost_p95_before: p950,
                ghost_p95_after: p951,
                suggested_masks_nonempty: suggested_nonempty,
            })
        } else {
            None
        };

    let seam_map = if matches!(
        phase.seam,
        aurastitch_core::final_render_quality::SeamEnable::On
    ) {
        let seam_ctx = aurastitch_core::seam::SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &editor,
            viewpoint_plane_axis: &phase.viewpoint_plane_axis,
            parallax: Some(&phase.parallax),
            masks: &masks,
            gains: &gains,
            priorities: None,
            seam_params: Some(phase.seam_params),
            localwarp: None,
            deghost: None,
            input_decode: phase.color_policy.input_decode,
            constraints: None,
        };
        Some(match phase.seam_mode {
            aurastitch_core::final_render_quality::SeamMode::Simple => {
                aurastitch_core::seam::simple::SimpleSeamFinder.compute_seam(&seam_ctx)?
            }
            aurastitch_core::final_render_quality::SeamMode::GraphCut => {
                aurastitch_core::seam::optimum::OptimumSeamFinder.compute_seam(&seam_ctx)?
            }
        })
    } else {
        None
    };

    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    aurastitch_core::final_render_quality::render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &masks,
        &phase,
        &mut out,
        exposure.as_ref(),
        seam_map.as_ref(),
        None,
    )?;
    let pano = image::DynamicImage::ImageRgba8(out.into_image_rgba8()?);
    if cfg.require_coarse_coverage {
        anyhow::ensure!(
            cfg.seam_precision < 0 && cfg.seam_mode == "graphcut" && cfg.zero_overlap,
            "coarse coverage gate requires coarse graph-cut with zero overlap"
        );
        let seam = seam_map
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing seam"))?;
        let block = 1u32 << cfg.seam_precision.saturating_neg().clamp(0, 16) as u32;
        anyhow::ensure!(
            cfg.final_width.is_multiple_of(block) && cfg.final_height.is_multiple_of(block),
            "fixture dimensions must divide into coarse blocks"
        );
        let mut repaired = 0;
        for y in 0..cfg.final_height {
            for x in 0..cfg.final_width {
                if seam.label_at(x, y) != seam.label_at(x / block * block, y / block * block) {
                    repaired += 1;
                }
            }
        }
        anyhow::ensure!(
            repaired > 0,
            "fixture did not exercise full-resolution ownership repair"
        );
        let no_masks = BTreeMap::new();
        let unmasked_ctx = aurastitch_core::seam::SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &editor,
            viewpoint_plane_axis: &phase.viewpoint_plane_axis,
            parallax: Some(&phase.parallax),
            masks: &no_masks,
            gains: &gains,
            priorities: None,
            seam_params: Some(phase.seam_params),
            localwarp: None,
            deghost: None,
            input_decode: phase.color_policy.input_decode,
            constraints: None,
        };
        let unmasked =
            aurastitch_core::seam::optimum::OptimumSeamFinder.compute_seam(&unmasked_ctx)?;
        let mut mask_changes = 0;
        for y in 0..cfg.final_height {
            for x in 0..cfg.final_width {
                if seam.label_at(x, y) != unmasked.label_at(x, y) {
                    mask_changes += 1;
                }
            }
        }
        anyhow::ensure!(mask_changes > 0, "fixture mask did not affect ownership");
        let mut reference_phase = phase.clone();
        reference_phase.seam = aurastitch_core::final_render_quality::SeamEnable::Off;
        reference_phase.zero_overlap = false;
        let mut reference_out = aurastitch_core::render::InMemoryTiledOutput::default();
        aurastitch_core::final_render_quality::render_quality_to_output(
            &images,
            &cameras,
            &editor,
            &masks,
            &reference_phase,
            &mut reference_out,
            exposure.as_ref(),
            None,
            None,
        )?;
        let reference = reference_out.into_image_rgba8()?;
        let mut coarse_labels = Vec::with_capacity((cfg.final_width * cfg.final_height) as usize);
        for y in 0..cfg.final_height {
            for x in 0..cfg.final_width {
                coarse_labels.push(seam.label_at(x / block * block, y / block * block));
            }
        }
        let unvalidated = aurastitch_core::seam::SeamMap::LabelMap {
            width: cfg.final_width,
            height: cfg.final_height,
            labels: coarse_labels,
        };
        let mut unvalidated_out = aurastitch_core::render::InMemoryTiledOutput::default();
        aurastitch_core::final_render_quality::render_quality_to_output(
            &images,
            &cameras,
            &editor,
            &masks,
            &phase,
            &mut unvalidated_out,
            exposure.as_ref(),
            Some(&unvalidated),
            None,
        )?;
        let unvalidated = unvalidated_out.into_image_rgba8()?;
        let unvalidated_holes = reference
            .pixels()
            .zip(unvalidated.pixels())
            .filter(|(r, p)| r.0[3] > 0 && p.0[3] == 0)
            .count();
        anyhow::ensure!(
            unvalidated_holes > 0,
            "fixture cannot expose unvalidated coarse ownership"
        );
        let result = pano.to_rgba8();
        let covered = reference.pixels().filter(|p| p.0[3] > 0).count();
        let holes = reference
            .pixels()
            .zip(result.pixels())
            .filter(|(r, p)| r.0[3] > 0 && p.0[3] == 0)
            .count();
        anyhow::ensure!(
            covered > 1000,
            "coverage fixture is vacuous: {covered} pixels"
        );
        anyhow::ensure!(
            holes == 0,
            "coarse seam lost coverage at {holes} eligible pixels"
        );
        println!("coarse coverage: {covered} reference pixels, {repaired} within-block label differences, {mask_changes} mask-affected labels, {unvalidated_holes} unvalidated holes, {holes} holes");
    }

    // Patch-content gate: patches apply AFTER blending, so a
    // patch-free control render must be byte-identical outside the patch
    // regions, the regions must change, and the patched pixels must carry
    // the expected content (mean color near the marker).
    if let Some(expect) = cfg.patch_expect.as_ref() {
        let mut control_phase = phase.clone();
        control_phase.patches = Vec::new();
        let mut control_out = aurastitch_core::render::InMemoryTiledOutput::default();
        aurastitch_core::final_render_quality::render_quality_to_output(
            &images,
            &cameras,
            &editor,
            &masks,
            &control_phase,
            &mut control_out,
            exposure.as_ref(),
            seam_map.as_ref(),
            None,
        )?;
        let control = image::DynamicImage::ImageRgba8(control_out.into_image_rgba8()?);
        let regions: Vec<aurastitch_core::panorama::CropRect> = phase
            .patches
            .iter()
            .filter(|p| p.enabled)
            .map(|p| p.region)
            .collect();
        anyhow::ensure!(
            !regions.is_empty(),
            "patch_expect requires at least one enabled patch"
        );
        let inside = |x: u32, y: u32| {
            regions
                .iter()
                .any(|r| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height)
        };
        let pano_rgba = pano.to_rgba8();
        let control_rgba = control.to_rgba8();
        anyhow::ensure!(
            pano_rgba.dimensions() == control_rgba.dimensions(),
            "patch_expect: control dims {:?} != patched dims {:?}",
            control_rgba.dimensions(),
            pano_rgba.dimensions()
        );
        let (mut outside_diffs, mut region_total, mut region_changed) = (0u64, 0u64, 0u64);
        let mut region_mean = [0.0f64; 3];
        for (x, y, p) in pano_rgba.enumerate_pixels() {
            let q = control_rgba.get_pixel(x, y);
            if inside(x, y) {
                region_total += 1;
                if p != q {
                    region_changed += 1;
                }
                for (ch, sum) in region_mean.iter_mut().enumerate() {
                    *sum += f64::from(p.0[ch]);
                }
            } else if expect.exact_outside && p != q {
                outside_diffs += 1;
            }
        }
        anyhow::ensure!(
            outside_diffs == 0,
            "patch_expect: {outside_diffs} pixels outside the patch regions differ from the \
patch-free control (patch content leaked)"
        );
        anyhow::ensure!(
            region_total > 0,
            "patch_expect: patch regions cover no output pixels"
        );
        let changed_fraction = region_changed as f64 / region_total as f64;
        anyhow::ensure!(
            changed_fraction >= expect.min_changed_fraction,
            "patch_expect: only {:.1}% of region pixels changed vs control (min {:.1}%)",
            changed_fraction * 100.0,
            expect.min_changed_fraction * 100.0
        );
        for (ch, mean) in region_mean.iter_mut().enumerate() {
            *mean /= region_total as f64;
            let dist = (*mean - f64::from(expect.marker_rgb[ch])).abs();
            anyhow::ensure!(
                dist <= expect.marker_max_mean_channel_dist,
                "patch_expect: region mean channel {ch} = {:.1} is {dist:.1} from marker {} \
(max {}), patched pixels do not carry the patch content",
                mean,
                expect.marker_rgb[ch],
                expect.marker_max_mean_channel_dist
            );
        }
        tracing::info!(
            "patch_expect: {} region pixels, {:.1}% changed, mean ({:.0},{:.0},{:.0})",
            region_total,
            changed_fraction * 100.0,
            region_mean[0],
            region_mean[1],
            region_mean[2]
        );
    }

    datasets::ensure_parent(&args.artifacts_dir)?;
    // Always write the rendered output for debugging/regression triage.
    let render_path = args
        .artifacts_dir
        .join("render")
        .join(format!("{}.render.png", ds.name));
    datasets::ensure_parent(&render_path)?;
    pano.save(&render_path)?;

    let metrics_path = args
        .artifacts_dir
        .join("metrics")
        .join(format!("{}.metrics.json", ds.name));
    datasets::ensure_parent(&metrics_path)?;

    let mut run_metrics = FinalQualityRunMetrics {
        pipeline: "final-quality",
        dataset: &ds.name,
        final_width: cfg.final_width,
        final_height: cfg.final_height,
        projection: projection.as_str(),
        exposure_comp: &cfg.exposure_comp,
        exposure_mode: &cfg.exposure_mode,
        seam: &cfg.seam,
        blend: &cfg.blend,
        multiband_levels: cfg.multiband_levels,
        feather_radius: cfg.feather_radius,
        seam_mincut_band: cfg.seam_mincut_band,
        exposure_fusion: cfg.exposure_fusion,
        tile_size,
        ssim: None,
        smart_mask: smart_mask_metrics,
    };

    // Smart-mask regression gate: suggestions should help on curated fixtures.
    if !args.update_baseline {
        if let (Some(eval), Some(sm)) = (
            cfg.smart_mask_eval.as_ref(),
            run_metrics.smart_mask.as_ref(),
        ) {
            let require_improvement = eval.require_improvement.unwrap_or(true);
            let require_nonempty = eval.require_nonempty.unwrap_or(true);
            if require_nonempty && sm.suggested_masks_nonempty == 0 {
                anyhow::bail!("smart-mask eval produced no non-empty suggestion masks");
            }
            if require_improvement && sm.ghost_mean_after > sm.ghost_mean_before + 1e-6 {
                anyhow::bail!(
                    "smart-mask eval regressed ghost mean: before={} after={} (p95 before={} after={})",
                    sm.ghost_mean_before,
                    sm.ghost_mean_after,
                    sm.ghost_p95_before,
                    sm.ghost_p95_after
                );
            }
        }
    }

    if args.update_baseline {
        datasets::ensure_parent(&ds.baseline)?;
        pano.save_with_format(&ds.baseline, image::ImageFormat::Pnm)?;
        std::fs::write(&metrics_path, serde_json::to_string_pretty(&run_metrics)?)?;
        verify_written_image_baseline(&ds.name, "image", &pano, &ds.baseline, args.min_ssim)?;
        verify_written_json_baseline(&ds.name, "metrics", &run_metrics, &metrics_path)?;
        println!("UPDATED BASELINE: {}", ds.baseline.display());
        tracing::info!("updated baseline {}", ds.baseline.display());
        print_baselines_replaced_banner(&ds.name);
        return Ok(());
    }

    let baseline_bytes = std::fs::read(&ds.baseline)
        .map_err(|e| anyhow::anyhow!("baseline missing {}: {e}", ds.baseline.display()))?;
    let baseline = image::load_from_memory(&baseline_bytes)
        .map_err(|e| anyhow::anyhow!("baseline decode: {e}"))?;

    let score = ssim::ssim(&pano, &baseline)?;
    run_metrics.ssim = Some(score);
    std::fs::write(&metrics_path, serde_json::to_string_pretty(&run_metrics)?)?;

    tracing::info!("ssim({}) = {:.4}", ds.name, score);
    if score < args.min_ssim {
        let diff = ssim::diff_image(&pano, &baseline)?;
        let diff_path = args
            .artifacts_dir
            .join("diff")
            .join(format!("{}.diff.png", ds.name));
        datasets::ensure_parent(&diff_path)?;
        diff.save(&diff_path)?;

        if let Some(exp) = &exposure {
            let gains_path = args
                .artifacts_dir
                .join("gains")
                .join(format!("{}.gains.json", ds.name));
            datasets::ensure_parent(&gains_path)?;
            std::fs::write(&gains_path, serde_json::to_string_pretty(exp)?)?;
        }

        if let Some(seam) = &seam_map {
            let seam_path = args
                .artifacts_dir
                .join("seam")
                .join(format!("{}.seam.png", ds.name));
            datasets::ensure_parent(&seam_path)?;
            seam_preview(seam).save(&seam_path)?;
        }

        anyhow::bail!(
            "SSIM {:.4} below threshold {:.4} (diff at {})",
            score,
            args.min_ssim,
            diff_path.display()
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_artifacts_dir(test_name: &str) -> (std::path::PathBuf, Option<tempfile::TempDir>) {
        let keep = std::env::var("AURASTITCH_KEEP_TEST_ARTIFACTS")
            .is_ok_and(|v| v == "1" || v == "true")
            || std::env::var("AURASTITCH_TEST_ARTIFACTS_DIR").is_ok();
        if keep {
            let base = std::env::var("AURASTITCH_TEST_ARTIFACTS_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::path::PathBuf::from("target/aurastitch-tests-artifacts"));
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let dir = base.join(format!("{}-pid{}-{}", test_name, std::process::id(), stamp));
            std::fs::create_dir_all(&dir).unwrap();
            (dir, None)
        } else {
            let tmp = tempfile::tempdir().unwrap();
            (tmp.path().join("artifacts"), Some(tmp))
        }
    }

    fn dataset_tests_enabled() -> bool {
        std::env::var("AURASTITCH_RUN_DATASETS")
            .ok()
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
    }

    #[test]
    fn add_real_dataset_copies_images_and_writes_case() {
        let src = tempfile::tempdir().unwrap();
        for name in ["a.jpg", "b.jpg"] {
            image::DynamicImage::new_rgb8(8, 6)
                .save(src.path().join(name))
                .unwrap();
        }
        std::fs::write(src.path().join("notes.txt"), b"not an image").unwrap();
        let datasets_tmp = tempfile::tempdir().unwrap();
        let dir = add_real_dataset(datasets_tmp.path(), "probe-set", src.path(), 10.0).unwrap();
        assert!(dir.join("a.jpg").is_file());
        assert!(dir.join("b.jpg").is_file());
        assert!(!dir.join("notes.txt").exists());
        let case: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("quality_lab.json")).unwrap()).unwrap();
        assert_eq!(case["version"], 1);
        assert!(dir.join("README.md").is_file());
        // Duplicate name refuses to overwrite.
        assert!(add_real_dataset(datasets_tmp.path(), "probe-set", src.path(), 10.0).is_err());
    }

    #[test]
    #[cfg(feature = "mock")]
    fn all_baseline_datasets_match_ssim_threshold() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        assert!(!names.is_empty());

        for name in names {
            let ds = datasets::load_dataset(&name).unwrap();
            if ds.pipeline != datasets::DatasetPipeline::MockPreview {
                continue;
            }
            let params = aurastitch_core::StitchParams {
                feature_detector: aurastitch_core::FeatureDetector::Akaze,
                confidence_threshold: 0.8,
                projection: aurastitch_core::Projection::Spherical,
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
            };
            let result = aurastitch_core::stitch_images_mock_only(&ds.inputs, params).unwrap();
            assert!(result.metrics.reprojection.mean_px <= 1.0);
            assert!(result.metrics.reprojection.median_px <= 1.0);
            assert!(result.metrics.timings.total_ms >= result.metrics.timings.exif_ms);
            assert!(result.metrics.timings.total_ms >= result.metrics.timings.decode_ms);
            assert!(result.metrics.timings.total_ms >= result.metrics.timings.stitch_ms);

            let baseline_bytes = std::fs::read(&ds.baseline).unwrap();
            let baseline = image::load_from_memory(&baseline_bytes).unwrap();

            let score = ssim::ssim(&result.preview_image, &baseline).unwrap();
            assert!(
                score >= 0.999,
                "dataset={name} ssim={score:.4} baseline={}",
                ds.baseline.display()
            );

            assert_eq!(result.metrics.input_images, ds.inputs.len());
            assert_eq!(result.metrics.lens.len(), ds.inputs.len());
            assert_eq!(result.metrics.exif.len(), ds.inputs.len());
            assert!(
                result
                    .metrics
                    .warnings
                    .iter()
                    .any(|w| w.contains("missing EXIF")),
                "dataset={name} warnings={:?}",
                result.metrics.warnings
            );
        }
    }

    #[test]
    #[cfg(feature = "mock")]
    fn alignment_assistant_pack_runs() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let aa: Vec<String> = names
            .into_iter()
            .filter(|n| n.starts_with("alignment-assistant-"))
            .collect();
        assert!(!aa.is_empty());

        let (artifacts_dir, _tmp) = test_artifacts_dir("alignment_assistant_pack_runs");
        let args = Args {
            dataset: None,
            update_baseline: false,
            min_ssim: 0.0,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };

        for name in aa {
            let ds = datasets::load_dataset(&name).unwrap();
            assert_eq!(
                ds.pipeline,
                datasets::DatasetPipeline::AlignmentAssistantPack
            );
            run_dataset_alignment_assistant(&args, &ds).unwrap();
        }
    }

    #[test]
    #[cfg(feature = "mock")]
    fn final_quality_datasets_match_ssim_threshold() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let final_quality: Vec<String> = names
            .into_iter()
            .filter(|n| n.starts_with("final-quality-"))
            .collect();
        assert!(!final_quality.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("final_quality_datasets_match_ssim_threshold");
        let update_baseline =
            std::env::var("AURASTITCH_UPDATE_BASELINE").is_ok_and(|v| v == "1" || v == "true");
        let args = Args {
            dataset: None,
            update_baseline,
            min_ssim: 0.995,
            max_mean_reprojection: Some(1.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };

        for name in final_quality {
            let ds = datasets::load_dataset(&name).unwrap();
            run_dataset_final_quality(&args, &ds).unwrap();
        }
    }

    // NOTE: planar/mosaic fixtures are executed as part of dataset suites.

    #[test]
    #[cfg(feature = "mock")]
    fn calibration_datasets_match_metric_baselines() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let calibration: Vec<String> = names
            .into_iter()
            .filter(|n| n.starts_with("calibration-"))
            .collect();
        assert!(!calibration.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("calibration_datasets_match_metric_baselines");
        let args = Args {
            dataset: None,
            update_baseline: false,
            min_ssim: 0.0,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };

        for name in calibration {
            let ds = datasets::load_dataset(&name).unwrap();
            assert_eq!(ds.pipeline, datasets::DatasetPipeline::CalibrationFit);
            run_dataset(&args, &name).unwrap();
        }
    }

    #[test]
    #[cfg(feature = "mock")]
    fn project_preview_datasets_match_ssim_threshold() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let project_preview: Vec<String> = names
            .into_iter()
            .filter(|n| n.starts_with("rig-preview-"))
            .collect();
        assert!(!project_preview.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("project_preview_datasets_match_ssim_threshold");
        let update_baseline =
            std::env::var("AURASTITCH_UPDATE_BASELINE").is_ok_and(|v| v == "1" || v == "true");
        let args = Args {
            dataset: None,
            update_baseline,
            min_ssim: 0.995,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };

        for name in project_preview {
            let ds = datasets::load_dataset(&name).unwrap();
            assert_eq!(ds.pipeline, datasets::DatasetPipeline::ProjectPreview);
            run_dataset_project_preview(&args, &ds).unwrap();
        }
    }

    /// SEAM_EDITING E3: the seam-constraints golden datasets render
    /// baseline-stable and every committed pin is respected through the
    /// render path (see datasets/seam-constraints-2/README.md).
    #[test]
    #[cfg(feature = "mock")]
    fn seam_constraints_datasets_match_baseline_and_respect_pins() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let seam: Vec<String> = names
            .into_iter()
            .filter(|n| n.starts_with("seam-constraints-"))
            .collect();
        assert!(!seam.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("seam_constraints_datasets_match_baseline_and_respect_pins");
        let update_baseline =
            std::env::var("AURASTITCH_UPDATE_BASELINE").is_ok_and(|v| v == "1" || v == "true");
        let args = Args {
            dataset: None,
            update_baseline,
            min_ssim: 0.995,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };

        for name in seam {
            let ds = datasets::load_dataset(&name).unwrap();
            assert_eq!(ds.pipeline, datasets::DatasetPipeline::SeamConstraints);
            run_dataset_seam_constraints(&args, &ds).unwrap();
        }
    }

    #[test]
    #[cfg(feature = "mock")]
    fn sequence_pack_datasets_match_pixel_and_drift_baselines() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let seq: Vec<String> = names
            .into_iter()
            .filter(|n| n.starts_with("sequence-"))
            .collect();
        assert!(!seq.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("sequence_pack_datasets_match_pixel_and_drift_baselines");
        let update_baseline =
            std::env::var("AURASTITCH_UPDATE_BASELINE").is_ok_and(|v| v == "1" || v == "true");
        let args = Args {
            dataset: None,
            update_baseline,
            min_ssim: 0.999,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };

        for name in seq {
            let ds = datasets::load_dataset(&name).unwrap();
            assert_eq!(ds.pipeline, datasets::DatasetPipeline::SequencePack);
            run_dataset_sequence_pack(&args, &ds).unwrap();
        }
    }

    /// The synthetic-photo (real-detector) datasets — including the
    /// multi-row fixture — run under the dataset env gate against the single
    /// canonical baselines (`panorama.png`).
    #[test]
    #[cfg(feature = "mock")]
    fn synthetic_photo_datasets_match_baselines() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let synthetic: Vec<String> = names
            .into_iter()
            .filter(|n| n.starts_with("synthetic-photo-"))
            .filter(|n| {
                datasets::load_dataset(n)
                    .is_ok_and(|d| d.pipeline == datasets::DatasetPipeline::RealPhotoStitch)
            })
            .collect();
        assert!(!synthetic.is_empty());

        let (artifacts_dir, _tmp) = test_artifacts_dir("synthetic_photo_datasets_match_baselines");
        let args = Args {
            dataset: None,
            update_baseline: false,
            min_ssim: 0.995,
            max_mean_reprojection: Some(10.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };
        for name in synthetic {
            let ds = datasets::load_dataset(&name).unwrap();
            assert_eq!(ds.pipeline, datasets::DatasetPipeline::RealPhotoStitch);
            quality_lab::run_real_photo(&args, &ds).unwrap();
        }
    }

    /// Fisheye/ultra-wide gate: sub-pixel solve through the
    /// equidistant model over the committed fixture.
    #[test]
    #[cfg(feature = "mock")]
    fn fisheye_solve_datasets_match_metric_baselines() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let fisheye: Vec<String> = names
            .into_iter()
            .filter(|n| {
                datasets::load_dataset(n)
                    .is_ok_and(|d| d.pipeline == datasets::DatasetPipeline::FisheyeSolve)
            })
            .collect();
        assert!(!fisheye.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("fisheye_solve_datasets_match_metric_baselines");
        let args = Args {
            dataset: None,
            update_baseline: false,
            min_ssim: 0.0,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };
        for name in fisheye {
            run_dataset(&args, &name).unwrap();
        }
    }

    /// Dual-fisheye gate: byte-exact split + masks + conventions.
    #[test]
    #[cfg(feature = "mock")]
    fn dual_fisheye_datasets_match_split_baselines() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let dual: Vec<String> = names
            .into_iter()
            .filter(|n| {
                datasets::load_dataset(n)
                    .is_ok_and(|d| d.pipeline == datasets::DatasetPipeline::DualFisheyeSplit)
            })
            .collect();
        assert!(!dual.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("dual_fisheye_datasets_match_split_baselines");
        let args = Args {
            dataset: None,
            update_baseline: false,
            min_ssim: 0.0,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };
        for name in dual {
            run_dataset(&args, &name).unwrap();
        }
    }

    /// Huge/out-of-core gate: byte-identical output across the
    /// in-memory and disk-backed tiled-output paths.
    #[test]
    #[cfg(feature = "mock")]
    fn out_of_core_datasets_match_spill_baselines() {
        if !dataset_tests_enabled() {
            return;
        }
        let names = datasets::list_datasets().unwrap();
        let ooc: Vec<String> = names
            .into_iter()
            .filter(|n| {
                datasets::load_dataset(n)
                    .is_ok_and(|d| d.pipeline == datasets::DatasetPipeline::OutOfCoreRender)
            })
            .collect();
        assert!(!ooc.is_empty());

        let (artifacts_dir, _tmp) =
            test_artifacts_dir("out_of_core_datasets_match_spill_baselines");
        let args = Args {
            dataset: None,
            update_baseline: false,
            min_ssim: 0.995,
            max_mean_reprojection: Some(999.0),
            artifacts_dir,
            force: true,
            generate_synthetic_photo: None,
            add_real_dataset: None,
            dataset_dir: None,
            threshold: 10.0,
        };
        for name in ooc {
            run_dataset(&args, &name).unwrap();
        }
    }
}
