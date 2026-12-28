use std::path::{Path, PathBuf};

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

#[test]
fn queue_runs_multiple_engine_jobs_with_workers_and_shared_cache() {
    let dir = tempfile::tempdir().unwrap();
    let state_path = dir.path().join("batch_state.json");
    let cache_dir = dir.path().join("shared_cache");
    std::fs::create_dir_all(&cache_dir).unwrap();

    let j0_dir = dir.path().join("j0");
    let j1_dir = dir.path().join("j1");
    let j2_dir = dir.path().join("j2");
    let p0 = write_tiny_project(&j0_dir, [255, 0, 0, 255]);
    let p1 = write_tiny_project(&j1_dir, [0, 255, 0, 255]);
    let p2 = write_tiny_project(&j2_dir, [0, 0, 255, 255]);

    let out_root = dir.path().join("out");
    let jobs = vec![
        aurastitch_batch::BatchJob {
            id: "j0".to_string(),
            name: "j0".to_string(),
            project_path: p0,
            output_dir: out_root.join("o0"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        },
        aurastitch_batch::BatchJob {
            id: "j1".to_string(),
            name: "j1".to_string(),
            project_path: p1,
            output_dir: out_root.join("o1"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        },
        aurastitch_batch::BatchJob {
            id: "j2".to_string(),
            name: "j2".to_string(),
            project_path: p2,
            output_dir: out_root.join("o2"),
            template_path: None,
            inputs: Vec::new(),
            output_name: None,
            format: None,
            run_align_before: None,
            delete_project_after: None,
        },
    ];

    let state = aurastitch_batch::BatchState::new(jobs);

    #[derive(Clone)]
    struct EngineRunner {
        cache_dir: PathBuf,
    }
    impl aurastitch_batch::JobRunner for EngineRunner {
        fn run(&mut self, job: &aurastitch_batch::BatchJob) -> anyhow::Result<()> {
            aurastitch_engine::run_project(aurastitch_engine::EngineRunConfig {
                project_path: job.project_path.clone(),
                out_dir: job.output_dir.clone(),
                cache_dir: self.cache_dir.clone(),
                scratch_dir: None,
                shared_cache: true,
                resume: false,
                checkpoint_every_tiles: 1,
                tile_size: 16,
                ram_budget_bytes: None,
                gpu: false,
                gpu_device_id: None,
                vram_cap_bytes: None,
                tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
                ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
                stop_after_tiles: None,
                hooks: aurastitch_engine::EngineHookSettings::default(),
            })?;
            Ok(())
        }
    }

    let state = aurastitch_batch::run_batch_workers(
        &state_path,
        state,
        {
            let cache_dir = cache_dir.clone();
            move || {
                Box::new(EngineRunner {
                    cache_dir: cache_dir.clone(),
                }) as Box<dyn aurastitch_batch::JobRunner + Send>
            }
        },
        1,
        2,
    )
    .unwrap();

    assert!(state
        .jobs
        .iter()
        .all(|j| j.status == aurastitch_batch::JobStatus::Done));
    for j in &state.jobs {
        assert!(j.job.output_dir.join("report.json").is_file());
        assert!(j.job.output_dir.join("job.log.jsonl").is_file());
        assert!(j.job.output_dir.join("batch_job_report.json").is_file());
        // Default engine output for tiff16.
        assert!(j.job.output_dir.join("panorama.tif").is_file());
    }
}
