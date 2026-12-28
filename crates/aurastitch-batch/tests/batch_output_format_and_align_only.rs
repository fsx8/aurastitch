//! Integration tests for the standalone batch runner's output artifacts:
//!
//! - `BatchJob.format` wiring (png default, jpeg, tiff16) through
//!   `aurastitch_batch::output::write_panorama_rgba8`, mirroring
//!   `aurastitch-batch run`'s pipeline render path.
//! - Align-only mode (`aurastitch_batch::output::write_aligned_project`):
//!   solved projects without a rendered panorama.

use std::path::{Path, PathBuf};

use aurastitch_core::render::TiledOutput as _;
use image::GenericImageView as _;

// Keep in sync with crates/aurastitch-batch/tests/queue_engine_integration.rs:
// a minimal two-image project with an explicit control point that renders at
// 64x32.
fn write_tiny_project(project_dir: &Path, color: [u8; 4]) -> PathBuf {
    std::fs::create_dir_all(project_dir).unwrap();
    let img = image::RgbaImage::from_pixel(32, 16, image::Rgba(color));
    img.save(project_dir.join("a.png")).unwrap();
    img.save(project_dir.join("b.png")).unwrap();

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("a.png"),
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
            },
            aurastitch_project::ProjectImageV1 {
                id: 1,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("b.png"),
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
            },
        ],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: std::collections::BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: None,
                    image_i: 0,
                    image_j: 1,
                    point_i: [16.0, 8.0],
                    point_j: [16.0, 8.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        )),
        masks: std::collections::BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        color_management: Default::default(),
        output: aurastitch_project::OutputSettingsV1 {
            format: "tiff16".to_string(),
            ldr_profile: None,
            hdr_profile: None,
            colorspace: "srgb".to_string(),
            input_assume: "srgb".to_string(),
            stereo_layout: "separate".to_string(),
            dither: Default::default(),

            blend_planes: false,
            hdr_blend_planes: false,
        },
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    let path = project_dir.join("project.json");
    project.save_json(&path).unwrap();
    path
}

fn job(
    project_path: PathBuf,
    output_dir: PathBuf,
    format: Option<&str>,
) -> aurastitch_batch::BatchJob {
    aurastitch_batch::BatchJob {
        id: String::new(),
        name: String::new(),
        project_path,
        output_dir,
        template_path: None,
        inputs: Vec::new(),
        output_name: None,
        format: format.map(str::to_string),
        run_align_before: None,
        delete_project_after: None,
    }
}

/// Mirrors `aurastitch-batch run`'s PipelineJobRunner: pipeline render into a
/// tiled output, then `write_panorama_rgba8` with the job's resolved format.
#[derive(Clone)]
struct FormatRunner {
    cache_dir: PathBuf,
}

impl aurastitch_batch::JobRunner for FormatRunner {
    fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
        let format = aurastitch_batch::output::resolve_job_output_format(job.format.as_deref())?;
        let project = aurastitch_project::AuraProjectV1::load_json(&job.project_path)?;
        project.validate_basic()?;

        std::fs::create_dir_all(&job.output_dir)?;
        let stem = job
            .project_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("project");
        let out_path = job
            .output_dir
            .join(format!("{stem}.{}", format.extension()));
        let out_raw = job.output_dir.join(format!("{stem}.rgba8"));

        let mut pipeline = aurastitch_pipeline::Pipeline::new(self.cache_dir.clone());
        let mut out = aurastitch_core::render::MemmapTiledOutput::new(out_raw);
        let (_metrics, _cameras, _exposure, _seam, _stats, _run_report) = pipeline
            .render_final_to_output(
                &job.project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
                &mut out,
            )?;
        out.flush().ok();
        let (w, h) = out
            .dimensions()
            .ok_or_else(|| anyhow::anyhow!("missing output dimensions"))?;
        let rgba = out.read_to_vec_rgba8()?;
        aurastitch_batch::output::write_panorama_rgba8(&out_path, format, w, h, &rgba, 92)?;
        Ok(())
    }
}

#[test]
fn batch_runner_writes_jpeg_tiff16_and_default_png_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();

    let p_jpeg = write_tiny_project(&dir.path().join("src_jpeg"), [255, 0, 0, 255]);
    let p_tiff16 = write_tiny_project(&dir.path().join("src_tiff16"), [0, 255, 0, 255]);
    let p_png = write_tiny_project(&dir.path().join("src_png"), [0, 0, 255, 255]);

    let out_root = dir.path().join("out");
    let jobs = vec![
        job(p_jpeg, out_root.join("j_jpeg"), Some("jpeg")),
        job(p_tiff16, out_root.join("j_tiff16"), Some("tiff16")),
        // Legacy lists carry no format: the historical PNG behavior.
        job(p_png, out_root.join("j_png"), None),
    ];
    let state_path = dir.path().join("batch_state.json");
    let state0 = aurastitch_batch::BatchState::new(jobs);

    let mut runner = FormatRunner {
        cache_dir: cache_dir.clone(),
    };
    let state = aurastitch_batch::run_batch(&state_path, state0, &mut runner, 1).unwrap();
    assert!(
        state.is_done(),
        "all jobs must succeed: {:?}",
        state
            .jobs
            .iter()
            .map(|j| (j.job.id.clone(), j.status, j.last_error.clone()))
            .collect::<Vec<_>>()
    );

    // JPEG: canonical .jpg extension, decodes as 8-bit at full canvas size.
    let jpeg_path = out_root.join("j_jpeg").join("project.jpg");
    assert!(jpeg_path.is_file(), "jpeg output missing");
    let jpeg = image::open(&jpeg_path).unwrap();
    assert_eq!(jpeg.dimensions(), (64, 32));
    assert_eq!(jpeg.color(), image::ColorType::Rgb8);

    // TIFF16: canonical .tif extension, decodes as 16-bit RGB.
    let tiff_path = out_root.join("j_tiff16").join("project.tif");
    assert!(tiff_path.is_file(), "tiff16 output missing");
    let tiff = image::open(&tiff_path).unwrap();
    assert_eq!(tiff.dimensions(), (64, 32));
    assert_eq!(tiff.color(), image::ColorType::Rgb16);

    // Default (format=None) stays PNG, the historical behavior.
    let png_path = out_root.join("j_png").join("project.png");
    assert!(png_path.is_file(), "png output missing");
    let png = image::open(&png_path).unwrap();
    assert_eq!(png.dimensions(), (64, 32));
    assert_eq!(png.color(), image::ColorType::Rgba8);

    // No panorama is written under a mismatched extension.
    assert!(!out_root.join("j_jpeg").join("project.png").exists());
    assert!(!out_root.join("j_tiff16").join("project.png").exists());
}

#[test]
fn align_only_writes_solved_project_without_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();

    let project_path = write_tiny_project(&dir.path().join("src"), [255, 0, 0, 255]);
    let out_dir = dir.path().join("out").join("j_align");
    let state_path = dir.path().join("batch_state.json");
    let state0 = aurastitch_batch::BatchState::new(vec![job(
        project_path.clone(),
        out_dir.clone(),
        Some("jpeg"),
    )]);

    #[derive(Clone)]
    struct AlignOnlyRunner {
        cache_dir: PathBuf,
    }
    impl aurastitch_batch::JobRunner for AlignOnlyRunner {
        fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
            let project = aurastitch_project::AuraProjectV1::load_json(&job.project_path)?;
            project.validate_basic()?;
            let mut pipeline = aurastitch_pipeline::Pipeline::new(self.cache_dir.clone());
            aurastitch_batch::output::write_aligned_project(
                &mut pipeline,
                job,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )?;
            Ok(())
        }
    }

    let mut runner = AlignOnlyRunner {
        cache_dir: cache_dir.clone(),
    };
    let state = aurastitch_batch::run_batch(&state_path, state0, &mut runner, 1).unwrap();
    assert!(
        state.is_done(),
        "align-only job must succeed: {:?}",
        state
            .jobs
            .iter()
            .map(|j| (j.job.id.clone(), j.status, j.last_error.clone()))
            .collect::<Vec<_>>()
    );

    // The solved project is written into the job's output dir…
    let solved_path = out_dir.join("project.aligned.project.json");
    assert!(solved_path.is_file(), "aligned project missing");
    let solved = aurastitch_project::AuraProjectV1::load_json(&solved_path).unwrap();
    let solution = solved
        .camera_solution
        .as_ref()
        .expect("aligned project must carry a camera solution");
    assert_eq!(solution.poses.len(), 2, "one pose per image");
    assert_eq!(solution.solver, "batch:align-only");
    assert_eq!(solution.version, 2, "solver world frame is y-up (ADR-0011)");

    // …the input project is untouched…
    let original = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    assert!(original.camera_solution.is_none());

    // …and no panorama/render artifacts were produced (format is ignored).
    assert!(!out_dir.join("project.jpg").exists());
    assert!(!out_dir.join("project.png").exists());
    assert!(!out_dir.join("project.rgba8").exists());
}

/// Render gate at the batch boundary: the
/// align-only mode must refuse to persist a "solved" project for a run whose
/// automatic alignment failed — previously it would write identity poses as a
/// reusable camera solution, poisoning the project.
#[test]
fn batch_align_only_refuses_failed_auto_alignment() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");

    // Start from the connected tiny project, then strip its explicit geometry:
    // two solid, untextured images with no control points and no camera
    // solution make the in-pipeline automatic alignment fail.
    let connected = write_tiny_project(&dir.path().join("src"), [255, 0, 0, 255]);
    let mut project = aurastitch_project::AuraProjectV1::load_json(&connected).unwrap();
    project.control_points = None;
    project.camera_solution = None;
    // Keep the stripped project next to the images it references relatively.
    let project_path = dir.path().join("src").join("project_no_geometry.json");
    project.save_json(&project_path).unwrap();

    let job = job(project_path, dir.path().join("out_align_only"), Some("png"));
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);
    let loaded = aurastitch_project::AuraProjectV1::load_json(&job.project_path).unwrap();
    let err = aurastitch_batch::output::write_aligned_project(
        &mut pipeline,
        &job,
        &loaded,
        aurastitch_core::ba_backend::BaBackend::InProcess,
    )
    .expect_err("align-only must refuse a failed auto-alignment");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("render refused") && msg.contains("identity panorama"),
        "batch align-only diagnostic must explain the refusal: {msg}"
    );
    assert!(
        !dir.path()
            .join("out_align_only")
            .join("project.aligned.project.json")
            .exists(),
        "no solved project may be persisted for a refused alignment"
    );
}
