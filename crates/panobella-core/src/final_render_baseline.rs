use std::{collections::BTreeMap, path::PathBuf};

use image::{DynamicImage, GenericImageView as _};

use crate::{
    ba_backend::BaBackend,
    bundle_adjuster::{BundleAdjuster as _, ExternalProcessBundleAdjuster, NoopBundleAdjuster},
    metrics::{ReprojectionStats, StitchMetrics, StitchTimings},
    observations::{self, BuildTracksOptions},
    render::{CpuFeatherRenderer, InMemoryTiledOutput, MaskImage},
    types::{CameraPose, FeatureDetector, StitchParams},
    Error, StitchOutput,
};

#[derive(Debug, Clone)]
pub struct BaselineRenderParams {
    pub ba_backend: BaBackend,
    pub editor: crate::panorama::EditorState,
    pub masks: BTreeMap<u32, MaskImage>,
    pub patches: Vec<crate::patch::Patch>,
    pub tile_size: u32,
}

fn load_image(path: &std::path::Path) -> Result<DynamicImage, Error> {
    crate::input::load_any_image(path, None, None)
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

/// Baseline tiled final render path.
///
/// Historical note: this corresponds to the “Phase D final render” implementation slice.
pub fn render_baseline_panorama(
    inputs: &[PathBuf],
    params: StitchParams,
    baseline: BaselineRenderParams,
) -> Result<StitchOutput, Error> {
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
        let mut img = load_image(input.as_path())?;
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

    let (_out_w, _out_h) = baseline.editor.output_size();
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

    let lens_exif: Vec<Option<crate::exif::ExifSummary>> =
        exif.iter().map(|v| v.as_ref().cloned()).collect();
    let (lens_groups, image_lens_group_ids) = crate::lens::grouping::infer_lens_groups(
        &image_sizes,
        &lens_exif,
        &crate::lens::grouping::LensGroupingOptions::default(),
    );

    let mut candidates = observations::BuildTracksResult {
        tracks: Vec::new(),
        rejected: Vec::new(),
    };

    if let Some(cps) = params.control_points.as_ref() {
        if let Err(e) = cps.validate_basic() {
            warnings.push(format!(
                "control points invalid; ignoring for baseline render: {e}"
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

    let ba_res = match baseline.ba_backend.clone() {
        BaBackend::InProcess => {
            crate::ba::solve_observations_tracks_v2(&schema, crate::ba::BaOptions::default())?
        }
        BaBackend::ExternalProcess { cmd, timeout_ms } => {
            let ba = ExternalProcessBundleAdjuster { cmd, timeout_ms };
            ba.optimize(&schema)?
        }
        BaBackend::Noop => {
            let ba = NoopBundleAdjuster;
            ba.optimize(&schema)?
        }
    };

    let cameras = ba_res.cameras.clone();

    let renderer = CpuFeatherRenderer {
        tile_size: baseline.tile_size.max(1),
        plane_axis: params.viewpoint_plane_axis.clone(),
    };
    let mut tiled = InMemoryTiledOutput::default();
    renderer
        .render_with_editor(
            &images,
            &cameras,
            &baseline.editor,
            &baseline.masks,
            &baseline.patches,
            &mut tiled,
        )
        .map_err(|e| Error::InvalidControlPoints {
            message: format!("final render failed: {e}"),
        })?;
    let pano = DynamicImage::ImageRgba8(tiled.into_image_rgba8().map_err(|e| {
        Error::InvalidControlPoints {
            message: format!("final render output invalid: {e}"),
        }
    })?);

    let stitch_ms = stitch_started.elapsed().as_millis() as u64;
    let total_ms = total_started.elapsed().as_millis() as u64;

    let observation_count: u32 = graph
        .tracks
        .iter()
        .map(|t| t.observations.len() as u32)
        .sum();

    let metrics = StitchMetrics {
        backend: "final-baseline".to_string(),
        detector: match params.feature_detector {
            FeatureDetector::Akaze => "akaze".to_string(),
            FeatureDetector::Orb => "orb".to_string(),
            FeatureDetector::Sift => "sift".to_string(),
            FeatureDetector::OrbRust => "orb_rust".to_string(),
        },
        projection: params.projection.as_str().to_string(),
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

    Ok(StitchOutput {
        preview_image: pano,
        metrics,
        cameras,
    })
}
