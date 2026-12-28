use std::collections::BTreeMap;
use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_pattern(path: &std::path::Path, seed: u8) {
    let mut img = RgbaImage::new(64, 32);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(13) ^ y.wrapping_mul(7)) as u8).wrapping_add(seed);
            img.put_pixel(x, y, Rgba([v, 255 - v, v ^ 0x5A, 255]));
        }
    }
    img.save(path).unwrap();
}

fn proj_img(id: u32, rel: &str) -> aurastitch_project::ProjectImageV1 {
    aurastitch_project::ProjectImageV1 {
        id,
        image: aurastitch_project::ImageRef {
            path: rel.into(),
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
    }
}

fn stereo_project(stereo_layout: &str) -> aurastitch_project::AuraProjectV1 {
    let rig = aurastitch_project::ProjectRigV1 {
        version: 1,
        name: "stereo".to_string(),
        slots: vec![
            aurastitch_project::RigSlotV1 {
                id: "left".to_string(),
                label: "Left".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
            aurastitch_project::RigSlotV1 {
                id: "right".to_string(),
                label: "Right".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec![
            aurastitch_project::RigInstanceV1 {
                id: "inst0".to_string(),
                slots: BTreeMap::from_iter([
                    ("left".to_string(), 0u32),
                    ("right".to_string(), 1u32),
                ]),
            },
            aurastitch_project::RigInstanceV1 {
                id: "inst1".to_string(),
                slots: BTreeMap::from_iter([
                    ("left".to_string(), 2u32),
                    ("right".to_string(), 3u32),
                ]),
            },
        ],
    };
    let stereo = aurastitch_project::StereoSettingsV1 {
        enabled: true,
        baseline_m: 0.064,
        left_slot_id: "left".to_string(),
        right_slot_id: "right".to_string(),
        convergence: aurastitch_project::StereoConvergenceV1::default(),
        lock_seams_across_eyes: true,
    };
    let cps = aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![
                aurastitch_core::control_points::ControlPoint {
                    id: Some("l0".to_string()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [10.0, 10.0],
                    point_j: [10.0, 10.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("l1".to_string()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [30.0, 12.0],
                    point_j: [30.0, 12.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("r0".to_string()),
                    image_i: 1,
                    image_j: 3,
                    point_i: [12.0, 9.0],
                    point_j: [12.0, 9.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("r1".to_string()),
                    image_i: 1,
                    image_j: 3,
                    point_i: [28.0, 15.0],
                    point_j: [28.0, 15.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
            ],
        },
    );

    let p = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![
            proj_img(0, "l0.png"),
            proj_img(1, "r0.png"),
            proj_img(2, "l1.png"),
            proj_img(3, "r1.png"),
        ],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: Some(cps),
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: Some(rig),
        stereo: Some(stereo),
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1 {
            format: "png".to_string(),
            ldr_profile: None,
            hdr_profile: None,
            colorspace: "srgb".to_string(),
            input_assume: "srgb".to_string(),
            stereo_layout: stereo_layout.to_string(),
            dither: Default::default(),

            blend_planes: false,
            hdr_blend_planes: false,
        },
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 128,
            output_height: 64,
            projection: aurastitch_core::types::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.validate_basic().unwrap();
    p
}

fn export_cli(project_path: &std::path::Path, out: &std::path::Path, stereo_layout: &str) {
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(project_path)
        .arg("--out")
        .arg(out)
        .arg("--bundle")
        .arg("basic")
        .arg("--stereo")
        .arg("stereo")
        .arg("--stereo-layout")
        .arg(stereo_layout)
        .status()
        .unwrap();
    assert!(status.success());
}

fn export_cli_default_layout(project_path: &std::path::Path, out: &std::path::Path) {
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(project_path)
        .arg("--out")
        .arg(out)
        .arg("--bundle")
        .arg("basic")
        .arg("--stereo")
        .arg("stereo")
        .status()
        .unwrap();
    assert!(status.success());
}

fn assert_manifest_layout(out_dir: &std::path::Path, expected: &str) {
    let bytes = std::fs::read(out_dir.join("stereo_export.json")).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["version"].as_u64().unwrap(), 1);
    assert_eq!(v["layout"].as_str().unwrap(), expected);
    assert_eq!(v["format"].as_str().unwrap(), "png");
    assert_eq!(v["bundle"].as_str().unwrap(), "basic");
    assert!(v["stereo"].is_object());
    assert!(v["stereo"]["enabled"].as_bool().unwrap());
}

#[test]
fn export_stereo_layout_sbs_writes_combined_and_matches_halves() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_pattern(&job.join("l0.png"), 1);
    write_pattern(&job.join("r0.png"), 2);
    write_pattern(&job.join("l1.png"), 3);
    write_pattern(&job.join("r1.png"), 4);

    let proj = stereo_project("separate");
    let project_path = job.join("project.json");
    proj.save_json(&project_path).unwrap();

    // Reference separate export.
    let out_sep = job.join("out_sep");
    std::fs::create_dir_all(&out_sep).unwrap();
    export_cli(&project_path, &out_sep.join("pano.png"), "separate");
    let left = image::open(out_sep.join("pano_L.png")).unwrap().to_rgba8();
    let right = image::open(out_sep.join("pano_R.png")).unwrap().to_rgba8();
    assert_eq!(left.dimensions(), right.dimensions());

    // SBS export.
    let out_sbs = job.join("out_sbs");
    std::fs::create_dir_all(&out_sbs).unwrap();
    let combined_path = out_sbs.join("pano.png");
    export_cli(&project_path, &combined_path, "sbs");
    assert!(combined_path.is_file());
    assert!(!out_sbs.join("pano_L.png").is_file());
    assert!(!out_sbs.join("pano_R.png").is_file());
    assert_manifest_layout(&out_sbs, "sbs");
    let mf: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out_sbs.join("stereo_export.json")).unwrap())
            .unwrap();
    assert_eq!(mf["combined"].as_str().unwrap(), "pano.png");

    let combined = image::open(&combined_path).unwrap().to_rgba8();
    let (w, h) = left.dimensions();
    assert_eq!(combined.dimensions(), (w * 2, h));

    // Compare halves.
    for y in 0..h {
        for x in 0..w {
            assert_eq!(combined.get_pixel(x, y), left.get_pixel(x, y));
            assert_eq!(combined.get_pixel(x + w, y), right.get_pixel(x, y));
        }
    }
}

#[test]
fn export_stereo_layout_ou_writes_combined_and_matches_halves() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_pattern(&job.join("l0.png"), 1);
    write_pattern(&job.join("r0.png"), 2);
    write_pattern(&job.join("l1.png"), 3);
    write_pattern(&job.join("r1.png"), 4);

    let proj = stereo_project("separate");
    let project_path = job.join("project.json");
    proj.save_json(&project_path).unwrap();

    // Reference separate export.
    let out_sep = job.join("out_sep");
    std::fs::create_dir_all(&out_sep).unwrap();
    export_cli(&project_path, &out_sep.join("pano.png"), "separate");
    let left = image::open(out_sep.join("pano_L.png")).unwrap().to_rgba8();
    let right = image::open(out_sep.join("pano_R.png")).unwrap().to_rgba8();
    assert_eq!(left.dimensions(), right.dimensions());

    // OU export.
    let out_ou = job.join("out_ou");
    std::fs::create_dir_all(&out_ou).unwrap();
    let combined_path = out_ou.join("pano.png");
    export_cli(&project_path, &combined_path, "ou");
    assert!(combined_path.is_file());
    assert!(!out_ou.join("pano_L.png").is_file());
    assert!(!out_ou.join("pano_R.png").is_file());
    assert_manifest_layout(&out_ou, "ou");
    let mf: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out_ou.join("stereo_export.json")).unwrap()).unwrap();
    assert_eq!(mf["combined"].as_str().unwrap(), "pano.png");

    let combined = image::open(&combined_path).unwrap().to_rgba8();
    let (w, h) = left.dimensions();
    assert_eq!(combined.dimensions(), (w, h * 2));

    // Compare halves.
    for y in 0..h {
        for x in 0..w {
            assert_eq!(combined.get_pixel(x, y), left.get_pixel(x, y));
            assert_eq!(combined.get_pixel(x, y + h), right.get_pixel(x, y));
        }
    }
}

#[test]
fn export_stereo_layout_auto_uses_project_output_setting() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_pattern(&job.join("l0.png"), 1);
    write_pattern(&job.join("r0.png"), 2);
    write_pattern(&job.join("l1.png"), 3);
    write_pattern(&job.join("r1.png"), 4);

    let proj = stereo_project("sbs");
    let project_path = job.join("project.json");
    proj.save_json(&project_path).unwrap();

    let out_dir = job.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("pano.png");
    export_cli_default_layout(&project_path, &out);

    assert!(out.is_file());
    assert_manifest_layout(&out_dir, "sbs");
}
