//! Render gate at the engine boundary: the engine run path backs the daemon's
//! final_render/preview, the standalone batch runner and the SDK render. A
//! project whose automatic alignment failed (multi-image, no control points, no
//! camera solution) must be refused with diagnostics instead of silently
//! rendering an identity panorama; an explicit persisted camera solution keeps
//! rendering.

use std::path::{Path, PathBuf};

fn two_solid_images(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    image::RgbaImage::from_pixel(32, 16, image::Rgba([200, 50, 10, 255]))
        .save(dir.join("a.png"))
        .unwrap();
    image::RgbaImage::from_pixel(32, 16, image::Rgba([10, 200, 50, 255]))
        .save(dir.join("b.png"))
        .unwrap();
}

/// A 2-image panorama project with no control points and no camera solution.
/// The images are untextured, so the in-pipeline automatic alignment fails and
/// the historical behavior was to render the identity stack.
fn write_failed_align_project(project_dir: &Path) -> PathBuf {
    std::fs::create_dir_all(project_dir).unwrap();
    two_solid_images(project_dir);

    let mut project = aurastitch_project::fixture_project(Vec::new());
    project.images = vec![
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
    ];
    project.control_points = None;
    project.camera_solution = None;
    project.editor.output_width = 64;
    project.editor.output_height = 32;
    project.metadata_placement = aurastitch_project::MetadataPlacementSettingsV1::default();

    let project_path = project_dir.join("project.aurastitch.json");
    project.save_json(&project_path).unwrap();
    project_path
}

fn engine_config(
    project_path: &Path,
    out_dir: &Path,
    cache_dir: &Path,
) -> aurastitch_engine::EngineRunConfig {
    aurastitch_engine::EngineRunConfig {
        project_path: project_path.to_path_buf(),
        out_dir: out_dir.to_path_buf(),
        cache_dir: cache_dir.to_path_buf(),
        scratch_dir: None,
        shared_cache: false,
        resume: false,
        checkpoint_every_tiles: 1,
        tile_size: 16,
        ram_budget_bytes: None,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::InProcess,
        stop_after_tiles: None,
        hooks: aurastitch_engine::EngineHookSettings::default(),
    }
}

#[test]
fn engine_run_refuses_failed_auto_alignment() {
    let dir = tempfile::tempdir().unwrap();
    let project_path = write_failed_align_project(&dir.path().join("job"));
    let out_dir = dir.path().join("out");

    let err = aurastitch_engine::run_project_with_progress_and_cancel(
        engine_config(&project_path, &out_dir, &dir.path().join("cache")),
        None,
        None,
    )
    .expect_err("a failed auto-align must not render through the engine");

    let msg = format!("{err:#}");
    assert!(
        msg.contains("render refused") && msg.contains("identity panorama"),
        "engine diagnostic must explain the refusal: {msg}"
    );
    assert!(
        !out_dir.join("report.json").exists() || {
            // If a report exists it must not claim success.
            let report: serde_json::Value =
                serde_json::from_slice(&std::fs::read(out_dir.join("report.json")).unwrap())
                    .unwrap();
            report.get("cancelled").and_then(|v| v.as_bool()) == Some(true)
        },
        "engine must not report success for a refused render"
    );
}

#[test]
fn engine_run_succeeds_with_explicit_camera_solution() {
    let dir = tempfile::tempdir().unwrap();
    let job = dir.path().join("job");
    let project_path = write_failed_align_project(&job);

    // Explicit geometry: a version-2 persisted solution covering every image.
    let mut project = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    let pose = |yaw_deg: f64| {
        let r =
            aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, 0.0, 0.0);
        aurastitch_core::types::CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: 40.0,
            lens: None,
            ca: None,
            translation: None,
        }
    };
    let solution = aurastitch_project::build_camera_solution(
        &project,
        &[pose(0.0), pose(60.0)],
        "f04-engine-test:solution",
        0.25,
    )
    .expect("solution builds for matching counts");
    project.camera_solution = Some(solution);
    project.save_json(&project_path).unwrap();

    let out_dir = dir.path().join("out");
    let report = aurastitch_engine::run_project_with_progress_and_cancel(
        engine_config(&project_path, &out_dir, &dir.path().join("cache")),
        None,
        None,
    )
    .expect("explicit persisted camera solution must render");
    assert!(
        std::path::Path::new(&report.output_path).exists(),
        "rendered output missing"
    );
}
