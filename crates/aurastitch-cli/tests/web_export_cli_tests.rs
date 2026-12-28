use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_test_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = RgbaImage::new(128, 64);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(3) + y.wrapping_mul(7)) & 0xFF) as u8;
            img.put_pixel(x, y, Rgba([v, v ^ 0xAA, 255 - v, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    img.save(dir.join("b.png")).unwrap();
}

fn write_project(dir: &std::path::Path) -> std::path::PathBuf {
    let p = aurastitch_project::AuraProjectV1 {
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
            format: "jpg".to_string(),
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
        metadata: aurastitch_project::ProjectMetadataV1 {
            gps: Some(aurastitch_project::GpsMetadataV1 {
                lat_deg: 37.123,
                lon_deg: -122.456,
                alt_m: Some(12.5),
            }),
            heading_deg: Some(123.0),
            pitch_deg: None,
            roll_deg: None,
            // additive metadata fields: None = historical behavior.
            use_source_gps: None,
            use_source_orientation: None,
            resolution_ppi: None,
            copy_source_exif: None,
        },
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 512,
            output_height: 256,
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

    let path = dir.join("project.json");
    p.save_json(&path).unwrap();
    path
}

#[test]
fn export_web_bundle_equirect_smoke() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    let project = write_project(&job);

    let out_dir = tmp.path().join("web_equirect");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export-web")
        .arg("--project")
        .arg(&project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--mode")
        .arg("equirect")
        .arg("--equirect-width")
        .arg("256")
        .status()
        .unwrap();
    assert!(status.success());

    assert!(out_dir.join("index.html").is_file());
    assert!(out_dir.join("style.css").is_file());
    assert!(out_dir.join("viewer.js").is_file());
    assert!(out_dir.join("theme.css").is_file());
    assert!(out_dir.join("embed.html").is_file());
    assert!(out_dir.join("README.md").is_file());
    assert!(out_dir.join("config.json").is_file());
    assert!(out_dir.join("tour.json").is_file());
    assert!(out_dir.join("assets").join("panorama.jpg").is_file());
    assert!(out_dir
        .join("assets")
        .join("deepzoom")
        .join("manifest.json")
        .is_file());

    let cfg_bytes = std::fs::read(out_dir.join("config.json")).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&cfg_bytes).unwrap();
    assert_eq!(v["version"].as_u64().unwrap(), 2);
    assert_eq!(v["mode"].as_str().unwrap(), "equirect");
    assert_eq!(
        v["assets"]["equirect"].as_str().unwrap(),
        "assets/panorama.jpg"
    );
    assert_eq!(v["metadata"]["heading_deg"].as_f64().unwrap(), 123.0);
    assert!(v["metadata"]["gps"].is_object());
    assert_eq!(v["scene"]["id"].as_str().unwrap(), "scene");
    assert_eq!(v["api"]["version"].as_u64().unwrap(), 1);
    assert_eq!(v["theme"]["version"].as_u64().unwrap(), 1);

    let tour_bytes = std::fs::read(out_dir.join("tour.json")).unwrap();
    let t: serde_json::Value = serde_json::from_slice(&tour_bytes).unwrap();
    assert_eq!(t["version"].as_u64().unwrap(), 1);
    assert_eq!(t["initial_scene"].as_str().unwrap(), "scene");
    assert_eq!(t["scenes"].as_array().unwrap().len(), 1);
    assert_eq!(t["scenes"][0]["config"].as_str().unwrap(), "config.json");
}

#[test]
fn export_web_bundle_cubemap_smoke() {
    let tmp = tempdir().unwrap();
    let job = tmp.path().join("job");
    write_test_images(&job);
    let project = write_project(&job);

    let out_dir = tmp.path().join("web_cubemap");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export-web")
        .arg("--project")
        .arg(&project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--mode")
        .arg("cubemap")
        .arg("--cubemap-face-size")
        .arg("64")
        .status()
        .unwrap();
    assert!(status.success());

    for face in ["front", "back", "left", "right", "up", "down"] {
        assert!(
            out_dir
                .join("assets")
                .join(format!("cubemap_{face}.jpg"))
                .is_file(),
            "missing cubemap face {face}"
        );
    }

    let cfg_bytes = std::fs::read(out_dir.join("config.json")).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&cfg_bytes).unwrap();
    assert_eq!(v["mode"].as_str().unwrap(), "cubemap");
    assert!(v["assets"]["cubemap"].is_object());
    assert_eq!(v["version"].as_u64().unwrap(), 2);
}
