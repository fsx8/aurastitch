//! Renders a panorama straight from its input files, without a project.

use std::{collections::BTreeMap, path::PathBuf};

use image::{DynamicImage, GenericImageView as _};

use crate::{
    bundle_adjuster::{BundleAdjuster as _, ExternalProcessBundleAdjuster, NoopBundleAdjuster},
    metrics::{ReprojectionStats, StitchMetrics, StitchTimings},
    observations::{self, BuildTracksOptions},
    photometric::exposure::{
        CpuExposureCompensator, ExposureCompStrength, ExposureCompensator as _, ExposureContext,
        ExposureResult, ImageGain,
    },
    photometric::vignetting::{estimate_vignetting, VignettingEstimationContext, VignettingResult},
    photometric::white_balance::apply_white_balance_to_gains,
    render::TiledOutput,
    seam::{
        optimum::OptimumSeamFinder, simple::SimpleSeamFinder, SeamContext, SeamFinder as _, SeamMap,
    },
    types::{CameraPose, FeatureDetector, StitchParams},
    Error, StitchOutput,
};

use super::params::{
    effective_seam_enabled, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
};
use super::render_quality_to_output;

#[derive(Debug, Clone)]
pub struct QualityRenderDebug {
    pub exposure: Option<ExposureResult>,
    pub seam: Option<SeamMap>,
    pub vignette_result: Option<VignettingResult>,
    pub vignette_previews: BTreeMap<String, DynamicImage>,
}

fn maybe_downscale(img: DynamicImage, max_dim: Option<u32>) -> DynamicImage {
    let Some(max_dim) = max_dim else {
        return img;
    };
    let (w, h) = img.dimensions();
    if w <= max_dim && h <= max_dim {
        return img;
    }
    img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
}

fn default_initial_focal_px(w: u32, h: u32) -> f64 {
    (w.max(h) as f64).max(1.0) * 0.8
}

fn image_id_map_from_inputs(inputs: &[PathBuf]) -> BTreeMap<String, u32> {
    let mut full: BTreeMap<String, u32> = BTreeMap::new();
    let mut basenames: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for (idx, p) in inputs.iter().enumerate() {
        full.insert(p.display().to_string(), idx as u32);
        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
            basenames
                .entry(name.to_string())
                .or_default()
                .push(idx as u32);
        }
    }
    for (k, v) in basenames {
        if v.len() == 1 {
            full.insert(k, v[0]);
        }
    }
    full
}

/// Full “quality” final render pipeline (runs alignment/BA + photometric + seam/blend + tiled render).
///
/// Historical note: this corresponds to the Phase E implementation slice.
pub fn render_quality_panorama_to_output(
    inputs: &[PathBuf],
    params: StitchParams,
    quality: QualityRenderParams,
    output: &mut dyn TiledOutput,
) -> Result<(StitchMetrics, Vec<CameraPose>, QualityRenderDebug), Error> {
    if inputs.len() < 2 {
        return Err(Error::NotEnoughInputs);
    }

    let total_started = std::time::Instant::now();
    let exif_started = std::time::Instant::now();
    let analysis = crate::exif::analyze_inputs(inputs, params.force, params.allow_fisheye)?;
    let exif_ms = exif_started.elapsed().as_millis() as u64;

    let mut warnings = analysis.warnings;
    let exif = analysis.exif;
    let lens = analysis.lens;

    let decode_started = std::time::Instant::now();
    let mut images = Vec::with_capacity(inputs.len());
    for (idx, input) in inputs.iter().enumerate() {
        let mut img = if quality.color_policy.input_decode
            == crate::color::InputDecodePolicy::AssumeLinear
            && !crate::raw::RawProcessor::is_raw(input)
        {
            crate::input::load_image(input)?
        } else {
            crate::input::load_any_image(input, None, None)?
        };
        img = maybe_downscale(img, params.preview_max_dimension);

        if params.allow_fisheye && lens.get(idx).is_some_and(|h| h.likely_fisheye_or_ultrawide) {
            let fov_diag = exif
                .get(idx)
                .and_then(|s| s.as_ref())
                .and_then(|s| s.fov_diag_deg_35mm)
                .unwrap_or(160.0);
            let output_fov = params.fisheye_output_fov_deg.unwrap_or(90.0);
            img = crate::lens::undistort_fisheye_equidistant_to_rectilinear(
                &img,
                crate::lens::FisheyeEquidistantParams {
                    fov_diag_deg: fov_diag,
                },
                crate::lens::RectilinearParams {
                    fov_horiz_deg: output_fov,
                },
                img.width(),
                img.height(),
            )?;
        }
        images.push(img);
    }
    let decode_ms = decode_started.elapsed().as_millis() as u64;

    let stitch_started = std::time::Instant::now();

    let image_sizes: Vec<(u32, u32)> = images.iter().map(|i| (i.width(), i.height())).collect();
    let initial_cameras: Vec<CameraPose> = image_sizes
        .iter()
        .map(|(w, h)| CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: default_initial_focal_px(*w, *h),
            lens: None,
            ca: None,
            translation: None,
        })
        .collect();

    let mut candidates = observations::BuildTracksResult {
        tracks: Vec::new(),
        rejected: Vec::new(),
    };

    if let Some(cps) = params.control_points.as_ref() {
        if let Err(e) = cps.validate_basic() {
            warnings.push(format!(
                "control points invalid; ignoring for quality render: {e}"
            ));
        } else {
            let image_id_map = image_id_map_from_inputs(inputs);
            let opts = BuildTracksOptions {
                image_id_map: Some(image_id_map),
                ..Default::default()
            };
            candidates = observations::build_manual_tracks_from_control_points(cps, opts);
            if !candidates.rejected.is_empty() {
                warnings.push(format!(
                    "some control point tracks were rejected: {}",
                    candidates.rejected.len()
                ));
            }
        }
    }

    let graph = observations::build_observations_graph(
        image_sizes.clone(),
        initial_cameras.clone(),
        candidates,
    );
    let schema_v1 = graph.to_schema_v1();
    let lens_exif: Vec<Option<crate::exif::ExifSummary>> =
        exif.iter().map(|v| v.as_ref().cloned()).collect();
    let (lens_groups, image_lens_group_ids) = crate::lens::grouping::infer_lens_groups(
        &image_sizes,
        &lens_exif,
        &crate::lens::grouping::LensGroupingOptions::default(),
    );
    let mut cam_with_lens = initial_cameras.clone();
    let mut group_by_id = std::collections::BTreeMap::new();
    for g in &lens_groups {
        group_by_id.insert(g.id.clone(), g.params);
    }
    for (idx, cam) in cam_with_lens.iter_mut().enumerate() {
        if let Some(gid) = image_lens_group_ids.get(idx) {
            if let Some(p) = group_by_id.get(gid).copied() {
                cam.focal_length_px = p.fx.max(1.0);
                cam.lens = Some(p);
            }
        }
    }
    let optimize = crate::observations::schema::OptimizeV1 {
        viewpoint_plane_axis: params.viewpoint_plane_axis.clone(),
        ..Default::default()
    };
    let schema = crate::observations::schema::ObservationsV2 {
        version: 2,
        observations: schema_v1.observations,
        image_sizes: schema_v1.image_sizes,
        initial_cameras: cam_with_lens,
        lens_groups: lens_groups.clone(),
        image_lens_group_ids: image_lens_group_ids.clone(),
        optimize,
        viewpoint_images: vec![],
        rig: None,
    };

    let ba_res = match quality.ba_backend.clone() {
        crate::ba_backend::BaBackend::InProcess => {
            crate::ba::solve_observations_tracks_v2(&schema, crate::ba::BaOptions::default())?
        }
        crate::ba_backend::BaBackend::ExternalProcess { cmd, timeout_ms } => {
            let ba = ExternalProcessBundleAdjuster { cmd, timeout_ms };
            ba.optimize(&schema)?
        }
        crate::ba_backend::BaBackend::Noop => {
            let ba = NoopBundleAdjuster;
            ba.optimize(&schema)?
        }
    };

    let cameras = ba_res.cameras.clone();

    // Exposure compensation.
    let mut debug = QualityRenderDebug {
        exposure: None,
        seam: None,
        vignette_result: None,
        vignette_previews: BTreeMap::new(),
    };

    let mut gains: Vec<ImageGain> = match params.exposure_comp.strength {
        ExposureCompStrength::Off => vec![ImageGain::default(); images.len()],
        _ => {
            let exp_ctx = ExposureContext {
                images: &images,
                cameras: &cameras,
                masks: &quality.masks,
                projection: quality.editor.projection,
                params: &params.exposure_comp,
                image_group_ids: Some(&params.exposure_group_ids),
                sample_grid: 32,
                samples_per_edge: 2000,
                overlap_threshold: 0.01,
                input_decode: quality.color_policy.input_decode,
                viewpoint_plane_axis: quality.viewpoint_plane_axis.clone(),
                // The standalone path has no project-level exclusion set;
                // pipeline-driven renders precompute gains via the pipeline
                // compute_exposure, which honors photometric.excluded_images.
                excluded_images: None,

                sensor_clip_levels: None,

                sensor_clipping: None,
            };
            let res = CpuExposureCompensator.compute_gains(&exp_ctx)?;
            warnings.extend(res.warnings.iter().cloned());
            debug.exposure = Some(res.clone());
            res.gains
        }
    };

    // White balance.
    apply_white_balance_to_gains(
        &params.white_balance,
        &params.per_image_white_balance,
        Some(&params.white_balance_group_ids),
        &mut gains,
    );

    // Vignetting estimation.
    if let Some(ref vig_params) = params.vignetting {
        let vig_ctx = VignettingEstimationContext {
            images: &images,
            cameras: &cameras,
            masks: &quality.masks,
            gains: &gains,
            image_lens_group_ids: image_lens_group_ids.clone(),
            enabled: true,
            terms: vig_params.terms,
            lambda: 0.1,
            samples_per_pair: 2000,
            input_decode: quality.color_policy.input_decode,
            // Same plane axis the render path uses (only translated
            // viewpoint-corrected cameras consult it).
            viewpoint_plane_axis: quality.viewpoint_plane_axis.clone(),
            regularization: vig_params.regularization,
            saturation_threshold: vig_params.saturation_threshold,

            sensor_clip_levels: None,

            sensor_clipping: None,
        };
        match estimate_vignetting(&vig_ctx) {
            Ok(res) => {
                warnings.extend(res.warnings.iter().cloned());
                for (gid, vig_params) in &res.by_lens_group {
                    debug.vignette_previews.insert(
                        gid.clone(),
                        DynamicImage::ImageRgba8(
                            crate::photometric::vignetting::render_vignetting_curve_preview(
                                vig_params,
                            ),
                        ),
                    );
                }
                debug.vignette_result = Some(res);
            }
            Err(e) => {
                warnings.push(format!("vignetting estimation failed: {e}"));
            }
        }
    }

    // Seam finding (optional, but forced if zero_overlap is on) -- shared helper.
    let effective_seam = effective_seam_enabled(quality.zero_overlap, quality.blend, quality.seam);

    let seam_map = match effective_seam {
        SeamEnable::Off => None,
        SeamEnable::On => {
            let seam_ctx = SeamContext {
                images: &images,
                cameras: &cameras,
                editor: &quality.editor,
                viewpoint_plane_axis: &quality.viewpoint_plane_axis,
                parallax: Some(&quality.parallax),
                masks: &quality.masks,
                gains: &gains,
                priorities: quality.priorities.as_deref(),
                seam_params: Some(crate::seam::SeamParams {
                    mask_seam_only: quality.mask_behavior == MaskBehavior::SeamOnly,
                    ..quality.seam_params
                }),
                localwarp: quality.localwarp.as_ref(),
                deghost: None,
                input_decode: quality.color_policy.input_decode,
                // The standalone path has no project context to load the
                // constraint sidecar from; constraints reach renders through
                // the pipeline's precomputed seam (ADR-0032).
                constraints: None,
            };
            let mode = if quality.zero_overlap && quality.seam == SeamEnable::Off {
                SeamMode::Simple
            } else {
                quality.seam_mode
            };
            let seam = match mode {
                SeamMode::Simple => SimpleSeamFinder.compute_seam(&seam_ctx)?,
                SeamMode::GraphCut => OptimumSeamFinder.compute_seam(&seam_ctx)?,
            };
            debug.seam = Some(seam.clone());
            Some(seam)
        }
    };

    render_quality_to_output(
        &images,
        &cameras,
        &quality.editor,
        &quality.masks,
        &quality,
        output,
        debug.exposure.as_ref(),
        seam_map.as_ref(),
        debug.vignette_result.as_ref(),
    )?;

    let stitch_ms = stitch_started.elapsed().as_millis() as u64;
    let total_ms = total_started.elapsed().as_millis() as u64;

    let observation_count: u32 = graph
        .tracks
        .iter()
        .map(|t| t.observations.len() as u32)
        .sum();

    let metrics = StitchMetrics {
        backend: "final-quality".to_string(),
        detector: match params.feature_detector {
            FeatureDetector::Akaze => "akaze".to_string(),
            FeatureDetector::Orb => "orb".to_string(),
            FeatureDetector::Sift => "sift".to_string(),
            FeatureDetector::OrbRust => "orb_rust".to_string(),
        },
        projection: quality.editor.projection.as_str().to_string(),
        input_images: inputs.len(),
        warnings,
        lens,
        exif,
        reprojection: ReprojectionStats {
            mean_px: ba_res.mean_reprojection_error,
            // True per-pair median from the in-process solver; backends that
            // only carry a mean (external/noop) leave the field at the
            // default 0.0 and fall back to the mean here.
            median_px: if ba_res.median_reprojection_error > 0.0 {
                ba_res.median_reprojection_error
            } else {
                ba_res.mean_reprojection_error
            },
            points: observation_count,
        },
        tracks: None,
        optimizer_report: None,
        timings: StitchTimings {
            exif_ms,
            decode_ms,
            stitch_ms,
            total_ms,
        },
    };

    Ok((metrics, cameras, debug))
}

pub fn render_quality_panorama(
    inputs: &[PathBuf],
    params: StitchParams,
    quality: QualityRenderParams,
) -> Result<(StitchOutput, QualityRenderDebug), Error> {
    let mut tiled = crate::render::InMemoryTiledOutput::default();
    let (metrics, cameras, debug) =
        render_quality_panorama_to_output(inputs, params, quality, &mut tiled)?;
    let pano = DynamicImage::ImageRgba8(tiled.into_image_rgba8().map_err(|e| {
        Error::InvalidControlPoints {
            message: format!("final render output invalid: {e}"),
        }
    })?);

    Ok((
        StitchOutput {
            preview_image: pano,
            metrics,
            cameras,
        },
        debug,
    ))
}
