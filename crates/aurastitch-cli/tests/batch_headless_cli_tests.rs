use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_test_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = RgbaImage::new(256, 128);
    for y in 0..img.height() {
        for x in 0..img.width() {
            // Spatially distinct corners survive the real geometric inlier gate.
            let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
            img.put_pixel(x, y, Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    img.save(dir.join("b.png")).unwrap();
}

fn write_template(path: &std::path::Path, w: u32, h: u32, format: &str) {
    let t = aurastitch_project::TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "t".to_string(),
        description: None,
        created_at: "2026-02-15T00:00:00Z".to_string(),
        settings: aurastitch_project::TemplateSettingsV1 {
            stitch_mode: Default::default(),
            planar: Default::default(),
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: aurastitch_project::OutputSettingsV1 {
                format: format.to_string(),
                ldr_profile: None,
                hdr_profile: None,
                colorspace: "srgb".to_string(),
                input_assume: "srgb".to_string(),
                stereo_layout: "separate".to_string(),
                dither: Default::default(),

                blend_planes: false,
                hdr_blend_planes: false,
            },
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                output_width: w,
                output_height: h,
                projection: aurastitch_core::Projection::Spherical,
                ..Default::default()
            },
            optimize: None,
            sequence: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: std::collections::BTreeMap::new(),
            lens_group_camera_overrides: std::collections::BTreeMap::new(),
            rig: None,
            stereo: None,
        },
    };
    std::fs::write(path, serde_json::to_vec_pretty(&t).unwrap()).unwrap();
}

#[test]
fn create_project_alias_applies_template() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);

    let template = tmp.path().join("template.json");
    write_template(&template, 320, 160, "png");

    let out_project = tmp.path().join("project.json");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("create-project")
        .arg("--input")
        .arg(job.join("a.png"))
        .arg(job.join("b.png"))
        .arg("--output")
        .arg(&out_project)
        .arg("--template")
        .arg(&template)
        .status()
        .unwrap();
    assert!(status.success());

    let p = aurastitch_project::AuraProjectV1::load_json(&out_project).unwrap();
    assert_eq!(p.output.format, "png");
    assert_eq!(p.editor.output_width, 320);
    assert_eq!(p.editor.output_height, 160);
}

#[test]
fn create_project_with_relative_inputs_and_external_output_writes_working_paths() {
    let tmp = tempdir().unwrap();
    let input_dir = tmp.path().join("inputs");
    write_test_images(&input_dir);

    let out_dir = tmp.path().join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out_project = out_dir.join("project.json");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .current_dir(&input_dir)
        .arg("create-project")
        .arg("--input")
        .arg("a.png")
        .arg("b.png")
        .arg("--output")
        .arg(&out_project)
        .status()
        .unwrap();
    assert!(status.success());

    let p = aurastitch_project::AuraProjectV1::load_json(&out_project).unwrap();
    let proj_dir = out_project.parent().unwrap();
    for img in &p.images {
        let resolved = if img.image.path.is_absolute() {
            img.image.path.clone()
        } else {
            proj_dir.join(&img.image.path)
        };
        assert!(
            resolved.is_file(),
            "resolved input path missing: {}",
            resolved.display()
        );
    }
}

#[test]
fn headless_resume_works_and_outputs_png() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);

    // Build a minimal project with manual CPs (no alignment step needed).
    let project_path = job.join("project.json");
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
                    path: std::path::PathBuf::from("a.png"),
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
                    path: std::path::PathBuf::from("b.png"),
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
                    point_i: [32.0, 16.0],
                    point_j: [32.0, 16.0],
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
        output: aurastitch_project::OutputSettingsV1 {
            format: "png".to_string(),
            ldr_profile: None,
            hdr_profile: None,
            colorspace: "srgb".to_string(),
            input_assume: "srgb".to_string(),
            stereo_layout: "separate".to_string(),
            dither: Default::default(),

            blend_planes: false,
            hdr_blend_planes: false,
        },
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 256,
            output_height: 128,
            projection: aurastitch_core::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    project.save_json(&project_path).unwrap();

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let out_dir = tmp.path().join("out");

    // Stop early (expected exit code 32).
    let status1 = Command::new(bin)
        .arg("headless")
        .arg("--project")
        .arg(&project_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--tile-size")
        .arg("16")
        .arg("--checkpoint-every-tiles")
        .arg("1")
        .arg("--stop-after-tiles")
        .arg("2")
        .status()
        .unwrap();
    assert_eq!(status1.code().unwrap_or(0), 32);

    // Resume should succeed.
    let status2 = Command::new(bin)
        .arg("headless")
        .arg("--project")
        .arg(&project_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--tile-size")
        .arg("16")
        .arg("--checkpoint-every-tiles")
        .arg("1")
        .arg("--resume")
        .status()
        .unwrap();
    assert!(status2.success());

    assert!(out_dir.join("panorama.png").is_file());
    assert!(out_dir.join("render_state.json").is_file());
    assert!(out_dir.join("report.json").is_file());
}

#[test]
fn batch_scan_and_run_queue() {
    let tmp = tempdir().unwrap();
    let input_root = tmp.path().join("inputs");
    let job1 = input_root.join("job1");
    let job2 = input_root.join("job2");
    write_test_images(&job1);
    write_test_images(&job2);

    let template = tmp.path().join("template.json");
    write_template(&template, 192, 96, "png");

    let out_root = tmp.path().join("batch_out");
    let state = out_root.join("state.json");
    let cache = tmp.path().join("cache");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let st_scan = Command::new(bin)
        .arg("batch")
        .arg("scan")
        .arg("--template")
        .arg(&template)
        .arg("--input-dir")
        .arg(&input_root)
        .arg("--output-dir")
        .arg(&out_root)
        .arg("--state")
        .arg(&state)
        .arg("--pattern")
        .arg("*.png")
        .status()
        .unwrap();
    assert!(st_scan.success());
    assert!(state.is_file());

    let st_run = Command::new(bin)
        .arg("batch")
        .arg("run")
        .arg("--state")
        .arg(&state)
        .arg("--cache-dir")
        .arg(&cache)
        .arg("--tile-size")
        .arg("16")
        .arg("--checkpoint-every-tiles")
        .arg("1")
        .arg("--resume")
        .arg("false")
        .status()
        .unwrap();
    assert!(st_run.success());

    assert!(out_root.join("job1").join("panorama.png").is_file());
    assert!(out_root.join("job2").join("panorama.png").is_file());
}
