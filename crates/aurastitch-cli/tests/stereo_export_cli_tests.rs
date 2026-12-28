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

fn stereo_project() -> aurastitch_project::AuraProjectV1 {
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
            stereo_layout: "separate".to_string(),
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

#[test]
fn export_stereo_writes_left_right_pair() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_pattern(&job.join("l0.png"), 1);
    write_pattern(&job.join("r0.png"), 2);
    write_pattern(&job.join("l1.png"), 3);
    write_pattern(&job.join("r1.png"), 4);

    let proj = stereo_project();
    let project_path = job.join("project.json");
    proj.save_json(&project_path).unwrap();

    let out_dir = job.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("pano.png");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();
    assert!(status.success());

    let left = out_dir.join("pano_L.png");
    let right = out_dir.join("pano_R.png");
    assert!(left.is_file(), "missing left output {}", left.display());
    assert!(right.is_file(), "missing right output {}", right.display());
    assert!(
        !out.is_file(),
        "base output should not be written in stereo mode"
    );

    let img_l = image::open(&left).unwrap().to_rgba8();
    let img_r = image::open(&right).unwrap().to_rgba8();
    assert_eq!(img_l.dimensions(), img_r.dimensions());
    assert_ne!(img_l.as_raw(), img_r.as_raw());

    let stereo_manifest = out_dir.join("stereo_export.json");
    assert!(
        stereo_manifest.is_file(),
        "missing stereo_export.json {}",
        stereo_manifest.display()
    );

    let bytes = std::fs::read(&stereo_manifest).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["version"].as_u64().unwrap(), 1);
    assert_eq!(v["layout"].as_str().unwrap(), "separate");
    assert_eq!(v["left"].as_str().unwrap(), "pano_L.png");
    assert_eq!(v["right"].as_str().unwrap(), "pano_R.png");
    assert!(v.get("combined").is_none() || v["combined"].is_null());
}

#[test]
fn export_stereo_can_be_forced_to_mono() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_pattern(&job.join("l0.png"), 1);
    write_pattern(&job.join("r0.png"), 2);
    write_pattern(&job.join("l1.png"), 3);
    write_pattern(&job.join("r1.png"), 4);

    let proj = stereo_project();
    let project_path = job.join("project.json");
    proj.save_json(&project_path).unwrap();

    let out_dir = job.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("mono.png");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--stereo")
        .arg("mono")
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();
    assert!(status.success());

    assert!(out.is_file(), "missing mono output {}", out.display());
    assert!(!out_dir.join("mono_L.png").is_file());
    assert!(!out_dir.join("mono_R.png").is_file());
}
