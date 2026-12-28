//! End-to-end quality gates for real photographic panorama captures.
//!
//! Unit and synthetic pixel tests intentionally remain small and deterministic.
//! This module complements them with a production-shaped path: automatic
//! alignment, persisted project, in-process bundle adjustment, final render,
//! and review artifacts. Detection uses the pure-Rust ORB (`OrbRust`), the
//! only real detector.

use crate::{datasets, Args};

use anyhow::Context as _;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct QualityLabCaseV1 {
    version: u32,
    /// Searchable classification only; evaluation stays in code/metrics so a
    /// new capture can be added without teaching the runner domain prose.
    #[serde(default)]
    tags: Vec<String>,
    /// Guard against a technically successful but visually empty render.
    #[serde(default = "default_min_opaque_fraction")]
    min_opaque_fraction: f64,
    /// Mean reprojection limit in pixels; `--max-mean-reprojection` overrides it.
    #[serde(default = "default_max_mean_reprojection_px")]
    max_mean_reprojection_px: f64,
    /// SSIM floor against the reviewed end-to-end panorama baseline.
    #[serde(default = "default_min_ssim")]
    min_ssim: f64,
    /// Additional render configurations that generate comparison artifacts
    /// beside the product default. These never replace testing that default.
    #[serde(default)]
    diagnostic_variants: Vec<String>,
    /// Detector-config override for second-opinion gates (ADR-0034): a
    /// materially different FeatureConfig on the same capture must still
    /// converge to the same geometry. Omitted fields keep the pipeline
    /// defaults.
    #[serde(default)]
    feature_config: Option<QualityLabFeatureConfigOverrideV1>,
    /// Optional second-opinion SSIM gate against ANOTHER dataset's canonical
    /// baseline (e.g. the unperturbed keystone capture), evaluated in
    /// addition to this dataset's own `min_ssim` baseline gate. A loose
    /// floor: the perturbed solve must land on the same panorama, not on
    /// byte-identical pixels.
    #[serde(default)]
    ssim_reference: Option<QualityLabSsimReferenceV1>,
    /// Vertical-band strips (see [`QualityLabBandStripV1`]). Empty by
    /// default: only datasets with a pinned flat region opt in.
    #[serde(default)]
    band_strips: Vec<QualityLabBandStripV1>,
    /// Floor on verified pairs. Multi-row captures lose most overlapping
    /// pairs to the blind descriptor race; the overlap-guided expansion
    /// (`alignment::expand`) recovers them, and this gate catches its
    /// regression, which reprojection alone would not show.
    #[serde(default)]
    min_matched_pairs: Option<u32>,
    /// Keep the reviewed baseline, and compare, at most this many pixels on
    /// the long side. Geometry, seams and exposure still show at that size,
    /// and the repository does not have to carry a full panorama. What does
    /// not show, blur and doubled edges a few pixels wide, is held against the
    /// [`NativeDetail`] stored next to it.
    #[serde(default)]
    baseline_max_dim: Option<u32>,
    /// Render with the settings a new capture gets from `stitch` and the
    /// desktop app (optimum seams, automatic deghosting, source white
    /// balance) instead of the bare project defaults.
    #[serde(default)]
    new_capture_settings: bool,
    /// Also store the solved cameras in the project, as `align` does, and
    /// check that a render uses them as they are, and that it no longer does
    /// once a control point has changed.
    #[serde(default)]
    check_solution_reuse: bool,
    /// Floor on the horizontal field of view the framing keeps, in degrees.
    #[serde(default)]
    min_content_hfov_deg: Option<f64>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct QualityLabFeatureConfigOverrideV1 {
    max_dimension: Option<u32>,
    pyramid_levels: Option<u32>,
    scale_factor: Option<f32>,
    target_keypoints: Option<u32>,
    min_response: Option<f32>,
    seed: Option<u64>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct QualityLabSsimReferenceV1 {
    /// Dataset whose canonical baseline (`baseline/real_photo/<name>/
    /// panorama.png`) the rendered panorama is compared against.
    dataset: String,
    /// Loose SSIM floor for that cross-baseline comparison.
    min_ssim: f64,
}

/// Vertical-band regression gate.
///
/// The fullres boat render showed visible vertical exposure bands and edge
/// artifacts. The coverage-convention fix (`blend::mod` docs) and
/// alpha-as-coverage removed the dominant zero-fill pyramid halo mechanism;
/// this gate pins the remaining band level so a regression (reintroduced
/// zero-fill plates, per-tile blend discontinuities, an exposure-crossfade
/// blowup) fails numerically instead of only visually. A strip is a
/// content-flat rectangle of the rendered panorama given as size fractions; the
/// metrics are the ones used for the diagnosis: per-column mean luma over
/// fully-opaque pixels, high-passed with a pinned 151-px moving average
/// (`max_col_band_std` bounds its stddev), plus the largest adjacent-column
/// step of the raw profile (`max_max_col_step`). Thresholds were pinned on the
/// 2026-11-02 fullres boat fullres boat renders: current render, old canonical,
/// and the exposure/levels isolation renders all measure col-band-std <= 1.39
/// and max column step <= 2.61 on the pinned strips.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct QualityLabBandStripV1 {
    name: String,
    /// Strip rect as fractions of the rendered panorama size.
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    /// Fail when the high-passed column-profile stddev exceeds this (8-bit
    /// luma units).
    max_col_band_std: f64,
    /// Fail when the largest absolute adjacent-column mean difference of the
    /// raw profile exceeds this (8-bit luma units).
    max_max_col_step: f64,
}

fn default_min_opaque_fraction() -> f64 {
    0.5
}

fn default_max_mean_reprojection_px() -> f64 {
    crate::DEFAULT_MAX_MEAN_REPROJECTION_PX
}

fn default_min_ssim() -> f64 {
    0.99
}

#[derive(Debug, serde::Serialize)]
struct QualityLabReport<'a> {
    version: u32,
    dataset: &'a str,
    tags: &'a [String],
    input_images: usize,
    input_megapixels: f64,
    matched_pairs: u32,
    control_points: u32,
    inliers: u32,
    mean_reprojection_error_px: f32,
    optimization_converged: bool,
    graph_connected: bool,
    crop_width: u32,
    crop_height: u32,
    base_width: u32,
    base_height: u32,
    rendered_width: u32,
    rendered_height: u32,
    opaque_pixels: u64,
    opaque_fraction: f64,
    non_black_opaque_pixels: u64,
    baseline_ssim: Option<f64>,
    reference_dataset: Option<String>,
    reference_ssim: Option<f64>,
    diagnostic_variants: Vec<DiagnosticRenderReport>,
    band_strips: Vec<BandStripReport>,
    /// Mean SSIM of the render from stored cameras against the panorama.
    solution_reuse_ssim: Option<f64>,
    elapsed_ms: u64,
}

#[derive(Debug, serde::Serialize)]
struct DiagnosticRenderReport {
    name: String,
    /// Mean SSIM against the panorama with the product defaults.
    ssim_to_default: f64,
    opaque_pixels: u64,
    opaque_fraction: f64,
    non_black_opaque_pixels: u64,
}

#[derive(Debug, serde::Serialize)]
struct BandStripReport {
    name: String,
    /// Absolute evaluated rect in the rendered image (for correlating the
    /// report with the saved panorama.png).
    rect: [u32; 4],
    columns: usize,
    col_band_std: f64,
    max_col_step: f64,
    max_col_band_std: f64,
    max_max_col_step: f64,
    passed: bool,
}

#[derive(Debug)]
struct RenderCoverage {
    opaque_pixels: u64,
    opaque_fraction: f64,
    non_black_opaque_pixels: u64,
}

pub(super) fn run_real_photo(args: &Args, ds: &datasets::DatasetPaths) -> anyhow::Result<()> {
    use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig};
    use aurastitch_core::ba_backend::BaBackend;
    use aurastitch_core::render::InMemoryTiledOutput;
    use std::time::Instant;

    let dataset_dir = datasets::datasets_dir().join(&ds.name);
    let case_path = dataset_dir.join("quality_lab.json");
    let case: QualityLabCaseV1 = serde_json::from_slice(
        &std::fs::read(&case_path)
            .with_context(|| format!("read quality-lab case {}", case_path.display()))?,
    )
    .with_context(|| format!("parse quality-lab case {}", case_path.display()))?;
    if case.version != 1 {
        anyhow::bail!(
            "{}: unsupported quality-lab case version {}",
            ds.name,
            case.version
        );
    }
    if !(0.0..=1.0).contains(&case.min_opaque_fraction) {
        anyhow::bail!(
            "{}: min_opaque_fraction must be in [0, 1], got {}",
            ds.name,
            case.min_opaque_fraction
        );
    }
    if !(0.0..=1.0).contains(&case.min_ssim) {
        anyhow::bail!(
            "{}: min_ssim must be in [0, 1], got {}",
            ds.name,
            case.min_ssim
        );
    }
    for strip in &case.band_strips {
        for (label, v) in [
            ("x0", strip.x0),
            ("y0", strip.y0),
            ("x1", strip.x1),
            ("y1", strip.y1),
        ] {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                anyhow::bail!(
                    "{}: band strip {:?} {} must be a finite fraction in [0, 1], got {}",
                    ds.name,
                    strip.name,
                    label,
                    v
                );
            }
        }
        if strip.x1 <= strip.x0 || strip.y1 <= strip.y0 {
            anyhow::bail!(
                "{}: band strip {:?} rect must have x1 > x0 and y1 > y0",
                ds.name,
                strip.name
            );
        }
        if !strip.max_col_band_std.is_finite() || strip.max_col_band_std <= 0.0 {
            anyhow::bail!(
                "{}: band strip {:?} max_col_band_std must be finite and > 0, got {}",
                ds.name,
                strip.name,
                strip.max_col_band_std
            );
        }
        if !strip.max_max_col_step.is_finite() || strip.max_max_col_step <= 0.0 {
            anyhow::bail!(
                "{}: band strip {:?} max_max_col_step must be finite and > 0, got {}",
                ds.name,
                strip.name,
                strip.max_max_col_step
            );
        }
    }

    let artifact_dir = args.artifacts_dir.join("quality_lab").join(&ds.name);
    std::fs::create_dir_all(&artifact_dir)
        .with_context(|| format!("create quality-lab artifacts {}", artifact_dir.display()))?;

    let started = Instant::now();
    let mut config = AlignmentPipelineConfig::default();
    // Use the pure-Rust ORB (the real detector) instead of the deterministic
    // grid fixtures, which cannot match real photographs.
    config.feature_config.detector = aurastitch_core::alignment::FeatureDetector::OrbRust;
    // Second-opinion override: a materially different detector
    // configuration must still converge to the same geometry (see the
    // dataset's quality_lab.json).
    if let Some(ovr) = &case.feature_config {
        if let Some(v) = ovr.max_dimension {
            config.feature_config.max_dimension = v;
        }
        if let Some(v) = ovr.pyramid_levels {
            config.feature_config.pyramid_levels = v;
        }
        if let Some(v) = ovr.scale_factor {
            config.feature_config.scale_factor = v;
        }
        if let Some(v) = ovr.target_keypoints {
            config.feature_config.target_keypoints = v;
        }
        if let Some(v) = ovr.min_response {
            config.feature_config.min_response = v;
        }
        if let Some(v) = ovr.seed {
            config.feature_config.seed = v;
        }
    }
    config.generate_debug_artifacts = true;
    let alignment = AlignmentPipeline::new(config)
        .align_paths(&ds.inputs)
        .map_err(|e| anyhow::anyhow!("real alignment failed for {}: {e}", ds.name))?;
    // Retain evidence even when alignment or a numeric gate fails.
    alignment
        .report
        .save_to_file(&artifact_dir.join("alignment_report.json"))?;
    if let Some(debug) = alignment.debug_artifacts.as_ref() {
        debug.save_to_dir(&artifact_dir.join("alignment_debug"))?;
    }
    let summary = &alignment.report.summary;

    if !alignment.success {
        tracing::error!(
            "{}: alignment summary: {} pairs matched, converged={}, mean_error={:.3}px",
            ds.name,
            summary.num_pairs_matched,
            summary.optimization_converged,
            summary.mean_reprojection_error_px
        );
        for (idx, m) in alignment.match_results.iter().enumerate() {
            tracing::error!(
                "  pair[{idx}] {}-{}: valid={} inliers={}/{}",
                m.pair.i,
                m.pair.j,
                m.is_valid(),
                m.inlier_matches.len(),
                m.num_raw_matches
            );
        }
        for (idx, d) in alignment.detections.iter().enumerate() {
            tracing::error!("  image[{idx}]: {} keypoints", d.keypoints.len());
        }
        anyhow::bail!("{}: alignment reported failure", ds.name);
    }
    if let Some(floor) = case.min_matched_pairs {
        anyhow::ensure!(
            summary.num_pairs_matched >= floor,
            "{}: {} verified pairs, below the {floor}-pair floor -- pair expansion regression",
            ds.name,
            summary.num_pairs_matched
        );
    }
    if summary.num_pairs_matched == 0 {
        anyhow::bail!(
            "{}: no pairs matched; real feature detection/matching likely broke",
            ds.name
        );
    }
    if !summary.optimization_converged {
        anyhow::bail!("{}: bundle adjustment did not converge", ds.name);
    }
    let max_mean_px = args
        .max_mean_reprojection
        .unwrap_or(case.max_mean_reprojection_px);
    if f64::from(summary.mean_reprojection_error_px) > max_mean_px {
        anyhow::bail!(
            "{}: mean reprojection {:.3}px exceeds gate {:.3}px -- BA regression",
            ds.name,
            summary.mean_reprojection_error_px,
            max_mean_px
        );
    }

    let image_sizes: Vec<(u32, u32)> = alignment.detections.iter().map(|d| d.dimensions).collect();
    let optimal =
        aurastitch_core::panorama::compute_optimal_output(&alignment.cameras, &image_sizes)
            .ok_or_else(|| anyhow::anyhow!("{}: compute_optimal_output returned None", ds.name))?;
    if optimal.crop.width == 0
        || optimal.crop.height == 0
        || optimal.crop.width as f64 / optimal.base_width as f64 >= 0.999
        || optimal.crop.height as f64 / optimal.base_height as f64 >= 0.999
    {
        anyhow::bail!(
            "{}: degenerate framing crop {}x{} on base {}x{}",
            ds.name,
            optimal.crop.width,
            optimal.crop.height,
            optimal.base_width,
            optimal.base_height
        );
    }

    if let Some(floor) = case.min_content_hfov_deg {
        anyhow::ensure!(
            optimal.hfov_deg >= floor,
            "{}: the framing keeps {:.1} degrees, below the {floor}-degree floor -- frames are cut off",
            ds.name,
            optimal.hfov_deg
        );
    }

    let project_path = artifact_dir.join("aligned.aurastitch.json");
    let mut project = project_from_alignment(&ds.inputs, &alignment.control_points)?;
    optimal.apply_to(&mut project.editor);
    if case.new_capture_settings {
        project.photometric = aurastitch_project::PhotometricSettingsV1::for_new_capture();
    }
    project.save_json(&project_path)?;

    let mut pipeline = aurastitch_pipeline::Pipeline::new(artifact_dir.join(".aurastitch-cache"));
    pipeline.set_gpu_enabled(false);
    let mut output = InMemoryTiledOutput::default();
    let _render = pipeline
        .render_final_to_output(&project_path, &project, BaBackend::InProcess, &mut output)
        .with_context(|| format!("render quality-lab panorama {}", ds.name))?;
    let rendered = output
        .into_image_rgba8()
        .map_err(|e| anyhow::anyhow!("materialize rendered panorama: {e}"))?;
    rendered.save(artifact_dir.join("panorama.png"))?;

    let mut diagnostic_render_reports = Vec::with_capacity(case.diagnostic_variants.len());
    for variant in &case.diagnostic_variants {
        let mut diagnostic_project = project.clone();
        match variant.as_str() {
            "feather" => {
                diagnostic_project.photometric.blend = "feather".to_string();
                diagnostic_project.photometric.seam = "on".to_string();
            }
            "feather_no_seam" => {
                diagnostic_project.photometric.blend = "feather".to_string();
                diagnostic_project.photometric.seam = "off".to_string();
            }
            "multiband_no_seam" => {
                diagnostic_project.photometric.seam = "off".to_string();
            }
            "graphcut_multiband" => {
                diagnostic_project.photometric.seam = "on".to_string();
                diagnostic_project.photometric.seam_mode = "graphcut".to_string();
                diagnostic_project.photometric.blend = "multiband".to_string();
            }
            other => anyhow::bail!(
                "{}: unknown quality-lab diagnostic variant {other:?}",
                ds.name
            ),
        }
        let mut diagnostic_output = InMemoryTiledOutput::default();
        pipeline
            .render_final_to_output(
                &project_path,
                &diagnostic_project,
                BaBackend::InProcess,
                &mut diagnostic_output,
            )
            .with_context(|| format!("render {variant} diagnostic for {}", ds.name))?;
        let diagnostic = diagnostic_output
            .into_image_rgba8()
            .map_err(|e| anyhow::anyhow!("materialize {variant} diagnostic: {e}"))?;
        let coverage = render_coverage(&diagnostic);
        diagnostic.save(artifact_dir.join(format!("panorama.{variant}.png")))?;
        // Another blend or seam moves details in the overlaps. It shows the
        // same picture on the same area.
        let ssim_to_default = same_picture(&rendered, &diagnostic)
            .with_context(|| format!("{}: variant {variant}", ds.name))?;
        diagnostic_render_reports.push(DiagnosticRenderReport {
            name: variant.clone(),
            ssim_to_default,
            opaque_pixels: coverage.opaque_pixels,
            opaque_fraction: coverage.opaque_fraction,
            non_black_opaque_pixels: coverage.non_black_opaque_pixels,
        });
    }

    let solution_reuse_ssim = if case.check_solution_reuse {
        let score = check_solution_reuse(&artifact_dir, &project, &alignment.cameras, &rendered)
            .with_context(|| format!("{}: stored camera solution", ds.name))?;
        Some(score)
    } else {
        None
    };

    let coverage = render_coverage(&rendered);
    if coverage.opaque_fraction < case.min_opaque_fraction || coverage.non_black_opaque_pixels == 0
    {
        anyhow::bail!(
            "{}: rendered panorama is empty or nearly empty (opaque {:.3}%, non-black opaque pixels {})",
            ds.name,
            coverage.opaque_fraction * 100.0,
            coverage.non_black_opaque_pixels
        );
    }

    // Vertical-band gate: the pinned flat-region strips must stay at
    // the measured band level. A failure means the blend no longer meets the
    // audit's quality bar; the rendered panorama is saved above for review.
    let mut band_reports = Vec::with_capacity(case.band_strips.len());
    for strip in &case.band_strips {
        let report = band_strip_metrics(&rendered, strip)?;
        if !report.passed {
            anyhow::bail!(
                "{}: band strip {:?} exceeded the vertical-band gate (col_band_std {:.3} > {:.3} or max_col_step {:.3} > {:.3}); review {}/panorama.png",
                ds.name,
                strip.name,
                report.col_band_std,
                report.max_col_band_std,
                report.max_col_step,
                report.max_max_col_step,
                artifact_dir.display()
            );
        }
        band_reports.push(report);
    }

    let rendered_dynamic = image::DynamicImage::ImageRgba8(rendered.clone());
    let comparable = match case.baseline_max_dim {
        Some(dim) if rendered.width().max(rendered.height()) > dim => {
            rendered_dynamic.resize(dim, dim, image::imageops::FilterType::Triangle)
        }
        _ => rendered_dynamic.clone(),
    };
    let reduced = comparable.width() != rendered.width();
    let native_detail_path = ds.baseline.with_file_name("native_detail.json");
    if reduced && !args.update_baseline {
        let bytes = std::fs::read(&native_detail_path)
            .with_context(|| format!("read {}", native_detail_path.display()))?;
        serde_json::from_slice::<NativeDetail>(&bytes)?
            .check(&rendered)
            .with_context(|| format!("{}: full-size panorama", ds.name))?;
    }
    let baseline_ssim = if args.update_baseline {
        datasets::ensure_parent(&ds.baseline)?;
        comparable.save(&ds.baseline)?;
        if reduced {
            let detail = NativeDetail::measure(&rendered);
            std::fs::write(&native_detail_path, serde_json::to_vec(&detail)?)?;
        }
        tracing::info!(
            "updated quality-lab baseline for {} at {}",
            ds.name,
            ds.baseline.display()
        );
        None
    } else {
        let baseline = image::open(&ds.baseline).with_context(|| {
            format!(
                "open quality-lab baseline {} (run with --update-baseline after reviewing the render)",
                ds.baseline.display()
            )
        })?;
        let score = crate::ssim::ssim(&comparable, &baseline)?;
        let threshold = case.min_ssim.max(args.min_ssim);
        if score < threshold {
            let diff = crate::ssim::diff_image(&comparable, &baseline)?;
            diff.save(artifact_dir.join("panorama.diff.png"))?;
            anyhow::bail!(
                "{}: panorama SSIM {:.5} is below {:.5}; review {}",
                ds.name,
                score,
                threshold,
                artifact_dir.join("panorama.diff.png").display()
            );
        }
        Some(score)
    };

    // Second-opinion cross-baseline gate: compare against the
    // named dataset's canonical baseline at the case's loose floor. Skipped
    // during --update-baseline (the reference itself is not being updated).
    let reference_ssim = match &case.ssim_reference {
        None => None,
        Some(reference) if args.update_baseline => {
            tracing::info!(
                "skipping ssim reference {} while updating the {} baseline",
                reference.dataset,
                ds.name
            );
            None
        }
        Some(reference) => {
            let path = datasets::baseline_dir()
                .join("real_photo")
                .join(&reference.dataset)
                .join("panorama.png");
            let baseline = image::open(&path).with_context(|| {
                format!(
                    "open ssim-reference baseline {} (dataset {})",
                    path.display(),
                    reference.dataset
                )
            })?;
            let score = cross_reference_ssim(&rendered_dynamic, &baseline)?;
            if score < reference.min_ssim {
                anyhow::bail!(
                    "{}: perturbed-solve panorama mean SSIM {:.5} vs {} baseline is below the loose second-opinion floor {:.5}; the detector perturbation did not converge to the same geometry",
                    ds.name,
                    score,
                    reference.dataset,
                    reference.min_ssim
                );
            }
            Some(score)
        }
    };

    let input_megapixels = image_sizes
        .iter()
        .map(|(w, h)| u64::from(*w) * u64::from(*h))
        .sum::<u64>() as f64
        / 1_000_000.0;
    let report = QualityLabReport {
        version: 1,
        dataset: &ds.name,
        tags: &case.tags,
        input_images: ds.inputs.len(),
        input_megapixels,
        matched_pairs: summary.num_pairs_matched,
        control_points: summary.num_control_points,
        inliers: summary.num_inliers,
        mean_reprojection_error_px: summary.mean_reprojection_error_px,
        optimization_converged: summary.optimization_converged,
        graph_connected: summary.graph_connected,
        crop_width: optimal.crop.width,
        crop_height: optimal.crop.height,
        base_width: optimal.base_width,
        base_height: optimal.base_height,
        rendered_width: rendered.width(),
        rendered_height: rendered.height(),
        opaque_pixels: coverage.opaque_pixels,
        opaque_fraction: coverage.opaque_fraction,
        non_black_opaque_pixels: coverage.non_black_opaque_pixels,
        baseline_ssim,
        reference_dataset: case.ssim_reference.as_ref().map(|r| r.dataset.clone()),
        reference_ssim,
        diagnostic_variants: diagnostic_render_reports,
        band_strips: band_reports,
        solution_reuse_ssim,
        elapsed_ms: started.elapsed().as_millis() as u64,
    };
    std::fs::write(
        artifact_dir.join("quality_report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    tracing::info!(
        "quality-lab {}: {} images, {:.2}MP, reprojection {:.3}px, output {}x{}, opaque {:.1}%, {}ms",
        ds.name,
        report.input_images,
        report.input_megapixels,
        report.mean_reprojection_error_px,
        report.rendered_width,
        report.rendered_height,
        report.opaque_fraction * 100.0,
        report.elapsed_ms,
    );
    Ok(())
}

/// Mean-tile SSIM of two renders from different camera solves.
///
/// Deliberately NOT the strict [`crate::ssim::ssim`] gate: the reference
/// render comes from a different camera solve, so its auto-framing crop can
/// differ by a few pixels (dimension bail) and localized tiles legitimately
/// shift (min-tile defect check). Both images are center-cropped to their
/// intersection and only the mean tile SSIM is compared, at the case's
/// loose floor.
fn cross_reference_ssim(a: &image::DynamicImage, b: &image::DynamicImage) -> anyhow::Result<f64> {
    let (aw, ah) = (a.width(), a.height());
    let (bw, bh) = (b.width(), b.height());
    let w = aw.min(bw);
    let h = ah.min(bh);
    if w == 0 || h == 0 {
        anyhow::bail!("cross-reference ssim: empty intersection {aw}x{ah} vs {bw}x{bh}");
    }
    const DOWNSCALE: u32 = 8;
    let a_cropped = a.crop_imm((aw - w) / 2, (ah - h) / 2, w, h);
    let b_cropped = b.crop_imm((bw - w) / 2, (bh - h) / 2, w, h);
    // Downscale before comparing: two different-but-correct camera solves
    // displace content by a few pixels, which raw 16px-tile SSIM punishes
    // harder than genuine geometry divergence. At 1/8 the micro-shifts wash
    // out while a wrong-geometry panorama (the ADR-0009 failure shape)
    // still craters. Deterministic: Triangle filter on identical inputs.
    let (aw2, ah2) = (
        a_cropped.width() / DOWNSCALE,
        a_cropped.height() / DOWNSCALE,
    );
    let (bw2, bh2) = (
        b_cropped.width() / DOWNSCALE,
        b_cropped.height() / DOWNSCALE,
    );
    if aw2 < 16 || ah2 < 16 || bw2 < 16 || bh2 < 16 {
        anyhow::bail!(
            "cross-reference ssim: downscaled intersection too small ({aw2}x{ah2} vs {bw2}x{bh2})"
        );
    }
    let a_down = a_cropped.resize_exact(aw2, ah2, image::imageops::FilterType::Triangle);
    let b_down = b_cropped.resize_exact(bw2, bh2, image::imageops::FilterType::Triangle);
    let (mean, _min) = crate::ssim::ssim_tiled_stats(&a_down, &b_down)?;
    Ok(mean)
}

/// How much fine detail the full-size panorama has in each block of about
/// [`DETAIL_BLOCK`] pixels: the mean luma step between neighboring pixels.
/// Blur lowers it and misplaced frames change it, while both vanish in a
/// baseline image reduced to a few megapixels.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct NativeDetail {
    width: u32,
    height: u32,
    columns: u32,
    rows: u32,
    /// Row by row; 0 where less than half of the block is covered.
    blocks: Vec<f64>,
}

const DETAIL_BLOCK: u32 = 256;
/// Largest relative change of the mean over all blocks.
const MAX_DETAIL_CHANGE: f64 = 0.03;
/// Largest relative change of one block.
const MAX_BLOCK_DETAIL_CHANGE: f64 = 0.2;
/// Largest relative change of the width or height: a slightly different
/// solve frames the panorama a few pixels larger or smaller.
const MAX_SIZE_CHANGE: f64 = 0.005;
/// Blocks with less detail than this (clear sky) hold only noise and rounding.
const MIN_BLOCK_DETAIL: f64 = 1.0;

impl NativeDetail {
    fn measure(image: &image::RgbaImage) -> Self {
        let (width, height) = image.dimensions();
        Self::on_grid(
            image,
            width.div_ceil(DETAIL_BLOCK),
            height.div_ceil(DETAIL_BLOCK),
        )
    }

    fn on_grid(image: &image::RgbaImage, columns: u32, rows: u32) -> Self {
        let (width, height) = image.dimensions();
        let luma = |x: u32, y: u32| {
            let p = image.get_pixel(x, y).0;
            (p[3] == 255).then(|| {
                0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
            })
        };
        let mut blocks = Vec::new();
        for row in 0..rows {
            let y0 = row * (height - 1) / rows;
            let y1 = (row + 1) * (height - 1) / rows;
            for column in 0..columns {
                let x0 = column * (width - 1) / columns;
                let x1 = (column + 1) * (width - 1) / columns;
                let (mut sum, mut n) = (0.0f64, 0u32);
                for y in y0..y1 {
                    for x in x0..x1 {
                        if let (Some(here), Some(right), Some(below)) =
                            (luma(x, y), luma(x + 1, y), luma(x, y + 1))
                        {
                            sum += (right - here).abs() + (below - here).abs();
                            n += 1;
                        }
                    }
                }
                let covered = n > 0 && n * 2 >= (x1 - x0) * (y1 - y0);
                let mean = if covered { sum / f64::from(2 * n) } else { 0.0 };
                blocks.push((mean * 1000.0).round() / 1000.0);
            }
        }
        Self {
            width,
            height,
            columns,
            rows,
            blocks,
        }
    }

    /// Compares `image` with this baseline.
    fn check(&self, image: &image::RgbaImage) -> anyhow::Result<()> {
        let (width, height) = image.dimensions();
        let same_size =
            |a: u32, b: u32| (f64::from(a) / f64::from(b) - 1.0).abs() <= MAX_SIZE_CHANGE;
        anyhow::ensure!(
            same_size(width, self.width) && same_size(height, self.height),
            "is {width}x{height}, the baseline {}x{}",
            self.width,
            self.height
        );
        let now = Self::on_grid(image, self.columns, self.rows);
        let sum = |d: &Self| d.blocks.iter().sum::<f64>();
        let change = sum(&now) / sum(self).max(1e-9) - 1.0;
        let columns = self.columns as usize;
        let (worst, block_change) = now
            .blocks
            .iter()
            .zip(&self.blocks)
            .map(|(a, b)| a.max(MIN_BLOCK_DETAIL) / b.max(MIN_BLOCK_DETAIL) - 1.0)
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap_or((0, 0.0));
        let (x, y) = (worst % columns, worst / columns);
        tracing::info!(
            "full-size detail: {:+.2}% overall, {:+.2}% in block ({x}, {y})",
            change * 100.0,
            block_change * 100.0
        );
        anyhow::ensure!(
            change.abs() <= MAX_DETAIL_CHANGE,
            "fine detail changed by {:+.1}% (allowed {:.0}%)",
            change * 100.0,
            MAX_DETAIL_CHANGE * 100.0
        );
        anyhow::ensure!(
            block_change.abs() <= MAX_BLOCK_DETAIL_CHANGE,
            "fine detail changed by {:+.1}% in the {DETAIL_BLOCK} px block ({x}, {y}) (allowed {:.0}%)",
            block_change * 100.0,
            MAX_BLOCK_DETAIL_CHANGE * 100.0
        );
        Ok(())
    }
}

/// Checks that a render with another blend or seam covers the same area as the
/// panorama and shows the same picture, and returns the mean SSIM.
fn same_picture(panorama: &image::RgbaImage, other: &image::RgbaImage) -> anyhow::Result<f64> {
    /// Measured on `real-boat`: 0.927 (feather) and up.
    const MIN_SSIM: f64 = 0.85;
    same_coverage(panorama, other, 0.002)?;
    let (mean, _min) = crate::ssim::ssim_tiled_stats(
        &image::DynamicImage::ImageRgba8(panorama.clone()),
        &image::DynamicImage::ImageRgba8(other.clone()),
    )?;
    anyhow::ensure!(
        mean >= MIN_SSIM,
        "mean SSIM {mean:.4} against the panorama is below {MIN_SSIM}"
    );
    Ok(mean)
}

fn same_coverage(
    panorama: &image::RgbaImage,
    other: &image::RgbaImage,
    tolerance: f64,
) -> anyhow::Result<()> {
    let (a, b) = (render_coverage(panorama), render_coverage(other));
    anyhow::ensure!(
        (a.opaque_fraction - b.opaque_fraction).abs() <= tolerance,
        "covers {:.2}% of the canvas, the panorama {:.2}%",
        b.opaque_fraction * 100.0,
        a.opaque_fraction * 100.0
    );
    Ok(())
}

/// Stores `cameras` in the project the way `align` does and renders it again.
fn check_solution_reuse(
    artifact_dir: &std::path::Path,
    project: &aurastitch_project::AuraProjectV1,
    cameras: &[aurastitch_core::types::CameraPose],
    rendered: &image::RgbaImage,
) -> anyhow::Result<f64> {
    use aurastitch_core::ba_backend::BaBackend;

    let mut project = project.clone();
    // Content hashes first: the fingerprint of the solution covers them.
    for img in &mut project.images {
        let meta = std::fs::metadata(&img.image.path)?;
        let mtime = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| aurastitch_project::image_mtime_key(&d))?;
        let hash = aurastitch_project::compute_image_hash_v2(&img.image.path)?;
        aurastitch_project::record_image_hash_v2(
            &mut img.image,
            hash,
            Some(mtime),
            Some(meta.len()),
        );
    }
    project.camera_solution =
        aurastitch_project::build_camera_solution(&project, cameras, "align", 0.0);
    anyhow::ensure!(project.camera_solution.is_some(), "nothing was stored");
    let project_path = artifact_dir.join("solved.aurastitch.json");
    project.save_json(&project_path)?;
    // Read back what was saved, as a later export does.
    let project = aurastitch_project::AuraProjectV1::load_json(&project_path)?;

    // A cache of its own: the first render has left a solve in the other one.
    let mut pipeline =
        aurastitch_pipeline::Pipeline::new(artifact_dir.join(".aurastitch-cache-solved"));
    pipeline.set_gpu_enabled(false);
    let mut output = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_metrics, used, ..) = pipeline.render_final_to_output(
        &project_path,
        &project,
        BaBackend::InProcess,
        &mut output,
    )?;
    anyhow::ensure!(
        cameras_equal(&used, cameras),
        "the render solved the cameras again"
    );
    let reused = output
        .into_image_rgba8()
        .map_err(|e| anyhow::anyhow!("materialize the render: {e}"))?;
    reused.save(artifact_dir.join("panorama.solved.png"))?;
    // The panorama comes from a second solve of the same control points, which
    // ends close by but not on the same cameras (measured on `real-boat`: 0.8%
    // more of the canvas covered, SSIM 0.980).
    const MIN_SSIM: f64 = 0.9;
    same_coverage(rendered, &reused, 0.02)?;
    let score = cross_reference_ssim(
        &image::DynamicImage::ImageRgba8(rendered.clone()),
        &image::DynamicImage::ImageRgba8(reused),
    )?;
    anyhow::ensure!(
        score >= MIN_SSIM,
        "SSIM {score:.4} against the panorama is below {MIN_SSIM}"
    );

    let mut edited = project;
    match &mut edited.control_points {
        Some(aurastitch_core::control_points::ControlPoints::V1(points)) => {
            points.points[0].enabled = Some(false);
        }
        other => anyhow::bail!("unexpected control points {other:?}"),
    }
    let artifacts =
        pipeline.compute_alignment_artifacts(&project_path, &edited, BaBackend::InProcess)?;
    anyhow::ensure!(
        !cameras_equal(&artifacts.cameras, cameras),
        "the stored cameras outlived an edit of the control points"
    );
    Ok(score)
}

fn cameras_equal(
    a: &[aurastitch_core::types::CameraPose],
    b: &[aurastitch_core::types::CameraPose],
) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            let rotation = a.rotation.iter().flatten().zip(b.rotation.iter().flatten());
            (a.focal_length_px - b.focal_length_px).abs() < 1e-9 * b.focal_length_px
                && rotation.into_iter().all(|(a, b)| (a - b).abs() < 1e-12)
        })
}

fn render_coverage(image: &image::RgbaImage) -> RenderCoverage {
    let mut opaque_pixels = 0u64;
    let mut non_black_opaque_pixels = 0u64;
    for pixel in image.pixels() {
        if pixel.0[3] != 0 {
            opaque_pixels += 1;
            if pixel.0[..3].iter().any(|&channel| channel != 0) {
                non_black_opaque_pixels += 1;
            }
        }
    }
    let rendered_pixels = u64::from(image.width()) * u64::from(image.height());
    RenderCoverage {
        opaque_pixels,
        opaque_fraction: opaque_pixels as f64 / rendered_pixels.max(1) as f64,
        non_black_opaque_pixels,
    }
}

/// Pinned width of the moving-average window used to high-pass the column
/// profile in [`band_strip_metrics`]. Chosen during the diagnosis to sit
/// above the seam-crossfade scale (~30 px) and below the image-footprint
/// scale (~1800 px) so per-image bands survive the filter while cloud/haze
/// gradients do not.
const BAND_HIGHPASS_WINDOW_PX: usize = 151;

/// Evaluate one band strip (see [`QualityLabBandStripV1`]).
///
/// The profile is the per-column mean luma over fully-opaque pixels; columns
/// with < 50% opaque rows are dropped, and only the longest contiguous run
/// of valid columns is measured (a strip that drifted half off the covered
/// footprint must fail loudly below rather than measure the transparent
/// margin). Deterministic: no RNG, fixed window, f64 accumulation.
fn band_strip_metrics(
    rendered: &image::RgbaImage,
    strip: &QualityLabBandStripV1,
) -> anyhow::Result<BandStripReport> {
    let (w, h) = (rendered.width(), rendered.height());
    let x0 = ((strip.x0 * w as f64).round() as u32).min(w.saturating_sub(1));
    let x1 = ((strip.x1 * w as f64).round() as u32).min(w);
    let y0 = ((strip.y0 * h as f64).round() as u32).min(h.saturating_sub(1));
    let y1 = ((strip.y1 * h as f64).round() as u32).min(h);
    let cols = (x1 - x0) as usize;
    let rows = (y1 - y0) as usize;
    if cols < 64 || rows < 16 {
        anyhow::bail!(
            "band strip {:?}: evaluated rect {}x{} too small on the {}x{} render (strip drifted off the canvas?)",
            strip.name,
            cols,
            rows,
            w,
            h
        );
    }

    let mut col = vec![f64::NAN; cols];
    for (cx, mean) in col.iter_mut().enumerate() {
        let mut sum = 0.0f64;
        let mut n = 0u32;
        for cy in 0..rows {
            let p = rendered.get_pixel(x0 + cx as u32, y0 + cy as u32);
            if p.0[3] == 255 {
                let (r, g, b) = (p.0[0] as f64, p.0[1] as f64, p.0[2] as f64);
                sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
                n += 1;
            }
        }
        if n as f64 >= 0.5 * rows as f64 {
            *mean = sum / f64::from(n);
        }
    }

    // Longest contiguous run of valid columns.
    let (mut best_start, mut best_len) = (0usize, 0usize);
    let mut cur_start: Option<usize> = None;
    for (i, v) in col.iter().enumerate() {
        if v.is_finite() {
            let s = *cur_start.get_or_insert(i);
            if i - s + 1 > best_len {
                best_len = i - s + 1;
                best_start = s;
            }
        } else {
            cur_start = None;
        }
    }
    if best_len < 64 {
        anyhow::bail!(
            "band strip {:?}: only {} contiguous fully-covered columns of {} (strip drifted off the rendered footprint)",
            strip.name,
            best_len,
            cols
        );
    }
    let profile: Vec<f64> = col[best_start..best_start + best_len].to_vec();

    // Moving-average high-pass with edge-replicated padding and a constant
    // window — the exact arithmetic used to pin the thresholds (a truncated
    // window at the strip edges would shift the pinned values).
    let win = BAND_HIGHPASS_WINDOW_PX.min(profile.len().max(1));
    let half = win / 2;
    let mut padded = Vec::with_capacity(profile.len() + 2 * half);
    padded.extend(std::iter::repeat_n(profile[0], half));
    padded.extend_from_slice(&profile);
    padded.extend(std::iter::repeat_n(*profile.last().unwrap_or(&0.0), half));
    let mut hp = vec![0.0f64; profile.len()];
    for (i, v) in hp.iter_mut().enumerate() {
        let mean = padded[i..i + win].iter().sum::<f64>() / win as f64;
        *v = profile[i] - mean;
    }
    let hp_mean = hp.iter().sum::<f64>() / hp.len() as f64;
    let hp_std = (hp
        .iter()
        .map(|v| (v - hp_mean) * (v - hp_mean))
        .sum::<f64>()
        / hp.len() as f64)
        .sqrt();
    let max_step = profile
        .windows(2)
        .map(|wv| (wv[1] - wv[0]).abs())
        .fold(0.0f64, f64::max);

    let passed = hp_std <= strip.max_col_band_std && max_step <= strip.max_max_col_step;
    Ok(BandStripReport {
        name: strip.name.clone(),
        rect: [x0, y0, x1, y1],
        columns: best_len,
        col_band_std: hp_std,
        max_col_step: max_step,
        max_col_band_std: strip.max_col_band_std,
        max_max_col_step: strip.max_max_col_step,
        passed,
    })
}

fn project_from_alignment(
    inputs: &[std::path::PathBuf],
    matches: &[aurastitch_core::alignment::matching::ControlPointMatch],
) -> anyhow::Result<aurastitch_project::AuraProjectV1> {
    use aurastitch_core::control_points::{ControlPoint, ControlPoints, ControlPointsV1};
    use aurastitch_project::{ImageRef, ProjectImageV1};

    let images = inputs
        .iter()
        .enumerate()
        .map(|(index, path)| ProjectImageV1 {
            id: index as u32,
            image: ImageRef {
                path: std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()),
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
        })
        .collect();
    let points = matches
        .iter()
        .enumerate()
        .map(|(index, m)| ControlPoint {
            id: Some(format!("quality_lab_{index}")),
            image_i: m.image_i,
            image_j: m.image_j,
            point_i: [m.x_i as f64, m.y_i as f64],
            point_j: [m.x_j as f64, m.y_j as f64],
            enabled: Some(true),
            weight: Some(1.0),
        })
        .collect();

    let mut proj = aurastitch_project::fixture_project(images);
    proj.control_points = Some(ControlPoints::V1(ControlPointsV1 { version: 1, points }));
    proj.editor.projection = aurastitch_core::Projection::Spherical;
    Ok(proj)
}

#[cfg(test)]
mod band_strip_tests {
    use super::*;

    fn solid(w: u32, h: u32, gray: u8) -> image::RgbaImage {
        image::RgbaImage::from_pixel(w, h, image::Rgba([gray, gray, gray, 255]))
    }

    fn strip(max_std: f64, max_step: f64) -> QualityLabBandStripV1 {
        QualityLabBandStripV1 {
            name: "test".to_string(),
            x0: 0.0,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
            max_col_band_std: max_std,
            max_max_col_step: max_step,
        }
    }

    #[test]
    fn flat_strip_measures_zero_band() {
        let img = solid(400, 60, 128);
        let r = band_strip_metrics(&img, &strip(1.0, 1.0)).unwrap();
        assert_eq!(r.columns, 400);
        assert_eq!(r.rect, [0, 0, 400, 60]);
        assert_eq!(r.col_band_std, 0.0);
        assert_eq!(r.max_col_step, 0.0);
        assert!(r.passed);
    }

    #[test]
    fn injected_column_step_is_detected() {
        // +50 luma on the right half: the raw adjacent-column step is
        // exactly 50, and the wide step survives the 151-px high-pass.
        let mut img = solid(400, 60, 128);
        for x in 200..400 {
            for y in 0..60 {
                img.put_pixel(x, y, image::Rgba([178, 178, 178, 255]));
            }
        }
        let r = band_strip_metrics(&img, &strip(1.0, 1.0)).unwrap();
        assert!((r.max_col_step - 50.0).abs() < 1e-9);
        assert!(r.col_band_std > 1.0, "std was {}", r.col_band_std);
        assert!(!r.passed);
    }

    #[test]
    fn transparent_margin_is_dropped() {
        // Left half fully transparent: only the right half is a valid
        // contiguous run, and the flat right half still passes.
        let mut img = solid(400, 60, 128);
        for x in 0..200 {
            for y in 0..60 {
                img.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
            }
        }
        let r = band_strip_metrics(&img, &strip(1.0, 1.0)).unwrap();
        assert_eq!(r.columns, 200);
        assert_eq!(r.col_band_std, 0.0);
        assert!(r.passed);
    }

    #[test]
    fn strip_drifted_off_footprint_bails() {
        let mut img = solid(400, 60, 128);
        // < 50% opaque in every column of the strip rect: unusable.
        for y in 25..60 {
            for x in 0..400 {
                img.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
            }
        }
        let err = band_strip_metrics(&img, &strip(1.0, 1.0)).unwrap_err();
        assert!(
            err.to_string().contains("drifted"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn thin_bright_line_moves_max_step() {
        // A 1-px vertical line: raw adjacent step = full amplitude even
        // though the high-pass spreads it. max_col_step must catch it.
        let mut img = solid(400, 60, 128);
        for y in 0..60 {
            img.put_pixel(300, y, image::Rgba([228, 228, 228, 255]));
        }
        let r = band_strip_metrics(&img, &strip(50.0, 50.0)).unwrap();
        assert!(
            (r.max_col_step - 100.0).abs() < 1e-9,
            "step was {}",
            r.max_col_step
        );
        assert!(!r.passed);
    }

    // ---- Synthetic invariants ----
    // Three residual signatures, pinned as metric-level invariants on
    // controlled synthetic images so the strip checks keep discriminating
    // them after any blend-operator change:
    //   (a) the tile-step signature (small steps at a fixed column period),
    //   (b) the scalar-gain crossfade signature (a smooth ramp between two
    //       plate levels ~3 LSB apart over the crossfade width),
    //   (c) the smooth low-frequency band signature (period ~2x the
    //       high-pass window: colHPstd must catch what maxstep cannot).

    /// (a) Tile-step signature: 2-code steps at 256-px column multiples —
    /// the per-tile reconstruction discontinuity shape — must FAIL a
    /// 1.0-step threshold via max_col_step alone (the steps are too narrow
    /// to move colHPstd) and PASS with the pinned production headroom
    /// (2.5/5.0).
    #[test]
    fn tile_step_signature_is_caught_by_max_col_step() {
        let mut img = solid(1024, 60, 128);
        for x in (256..1024).step_by(256) {
            for y in 0..60 {
                let p = img.get_pixel_mut(x, y);
                *p = image::Rgba([p.0[0] + 2, p.0[1] + 2, p.0[2] + 2, 255]);
            }
        }
        let r = band_strip_metrics(&img, &strip(1.0, 1.0)).unwrap();
        assert!(
            (r.max_col_step - 2.0).abs() < 1e-9,
            "step was {}",
            r.max_col_step
        );
        assert!(
            !r.passed,
            "the tile-step signature must fail the tight gate"
        );
        let relaxed = band_strip_metrics(&img, &strip(2.5, 5.0)).unwrap();
        assert!(
            relaxed.passed,
            "the signature must stay under the pinned production thresholds"
        );
    }

    /// (b) Scalar-gain crossfade signature: a linear ramp spanning ~3 LSB
    /// over a 100-px crossfade (what a per-image gain offset produces through
    /// the multiband blender — measured <= 0.3 LSB deviation from the ideal
    /// ramp in the P4 decomposition) must PASS comfortably: the per-column
    /// slope is ~0.03 LSB and the 151-px high-pass absorbs the ramp.
    #[test]
    fn smooth_gain_crossfade_signature_passes() {
        let mut img = solid(400, 60, 128);
        for x in 150..250 {
            let v = 128.0 + 3.0 * (x - 150) as f64 / 100.0;
            let b = v.round() as u8;
            for y in 0..60 {
                img.put_pixel(x, y, image::Rgba([b, b, b, 255]));
            }
        }
        for x in 250..400 {
            for y in 0..60 {
                img.put_pixel(x, y, image::Rgba([131, 131, 131, 255]));
            }
        }
        let r = band_strip_metrics(&img, &strip(2.5, 5.0)).unwrap();
        assert!(
            r.max_col_step <= 1.5,
            "a smooth crossfade must not register as a step: {}",
            r.max_col_step
        );
        assert!(
            r.passed,
            "the crossfade signature must pass the production thresholds: {r:?}"
        );
    }

    /// (c) Smooth band signature: a ~240-px-period, 8-LSB-peak sinusoidal
    /// band (the residual per-image gain structure the 1-3 LSB horizon bands
    /// show) barely moves max_col_step (the slope is ~0.06 LSB/column) but
    /// the 151-px high-pass must surface it in col_band_std — this is why
    /// the gate carries BOTH metrics.
    #[test]
    fn smooth_periodic_band_is_caught_by_col_band_std_not_max_step() {
        let mut img = solid(1024, 60, 128);
        for x in 0..1024 {
            let v = 128.0 + 8.0 * (2.0 * std::f64::consts::PI * x as f64 / 240.0).sin();
            let b = v.round() as u8;
            for y in 0..60 {
                img.put_pixel(x, y, image::Rgba([b, b, b, 255]));
            }
        }
        let r = band_strip_metrics(&img, &strip(2.5, 5.0)).unwrap();
        assert!(
            r.max_col_step <= 1.5,
            "a smooth band must not register as more than u8 rounding noise: {}",
            r.max_col_step
        );
        assert!(
            r.col_band_std > 2.5,
            "the high-pass must catch the smooth band: {}",
            r.col_band_std
        );
        assert!(
            !r.passed,
            "the band signature must fail the production gate"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(width: u32, height: u32) -> image::RgbaImage {
        image::RgbaImage::from_fn(width, height, |x, y| {
            let h = (x * 7919 + y * 104_729).wrapping_mul(0x9E37_79B9);
            let v = (h >> 24) as u8;
            image::Rgba([v, v, v, 255])
        })
    }

    #[test]
    fn native_detail_shows_blur_and_accepts_a_few_pixels_in_size() {
        let picture = noise(1200, 600);
        let baseline = NativeDetail::measure(&picture);
        baseline.check(&picture).unwrap();
        baseline.check(&noise(1203, 599)).unwrap();
        assert!(baseline.check(&noise(1220, 600)).is_err());

        let blurred = image::imageops::blur(&picture, 0.4);
        let e = baseline.check(&blurred).unwrap_err().to_string();
        assert!(e.contains("fine detail changed"), "{e}");

        // Only a corner of the picture.
        let blurred = image::imageops::blur(&picture, 0.8);
        let mut corner = picture.clone();
        for y in 0..200 {
            for x in 0..200 {
                corner.put_pixel(x, y, *blurred.get_pixel(x, y));
            }
        }
        let e = baseline.check(&corner).unwrap_err().to_string();
        assert!(e.contains("fine detail changed"), "{e}");
    }
}
