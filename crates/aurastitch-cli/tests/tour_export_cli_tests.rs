use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_test_images(dir: &std::path::Path, name_a: &str, name_b: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = RgbaImage::new(128, 64);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(5) + y.wrapping_mul(11)) & 0xFF) as u8;
            img.put_pixel(x, y, Rgba([v, v ^ 0xAA, 255 - v, 255]));
        }
    }
    img.save(dir.join(name_a)).unwrap();
    img.save(dir.join(name_b)).unwrap();
}

fn write_project(dir: &std::path::Path, a: &str, b: &str, heading_deg: f64) -> std::path::PathBuf {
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
                    path: std::path::PathBuf::from(a),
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
                    path: std::path::PathBuf::from(b),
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
            gps: None,
            heading_deg: Some(heading_deg),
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
fn export_tour_golden_tour_json_snapshot() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let lobby_dir = root.join("lobby");
    write_test_images(&lobby_dir, "a.png", "b.png");
    let _lobby_proj = write_project(&lobby_dir, "a.png", "b.png", 10.0);

    let hall_dir = root.join("hall");
    write_test_images(&hall_dir, "a.png", "b.png");
    let _hall_proj = write_project(&hall_dir, "a.png", "b.png", 200.0);

    let spec = serde_json::json!({
        "version": 1,
        "title": "Test Tour",
        "initial_scene": "lobby",
        "theme": {
            "version": 1,
            "vars": {
                "--as-accent": "rgba(255, 120, 60, 0.95)"
            },
            "css_path": "theme.css"
        },
        "scenes": [
            {
                "id": "lobby",
                "title": "Lobby",
                "project": "lobby/project.json",
                "mode": "equirect",
                "equirect_width": 256,
                "jpeg_quality": 90,
                "initial_view": {"yaw_deg": 10.0, "pitch_deg": 0.0, "fov_deg": 70.0},
                "hotspots": [
                    {
                        "id": "to_hall",
                        "title": "To Hall",
                        "yaw_deg": 35.0,
                        "pitch_deg": -5.0,
                        "target_scene": "hall"
                    }
                ]
            },
            {
                "id": "hall",
                "title": "Hall",
                "project": "hall/project.json",
                "mode": "equirect",
                "equirect_width": 256
            }
        ]
    });
    let spec_path = root.join("tour_spec.json");
    std::fs::write(&spec_path, serde_json::to_vec_pretty(&spec).unwrap()).unwrap();

    let out_dir = root.join("out");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export-tour")
        .arg("--tour")
        .arg(&spec_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .status()
        .unwrap();
    assert!(status.success());

    assert!(out_dir.join("index.html").is_file());
    assert!(out_dir.join("style.css").is_file());
    assert!(out_dir.join("viewer.js").is_file());
    assert!(out_dir.join("theme.css").is_file());
    assert!(out_dir.join("embed.html").is_file());
    assert!(out_dir.join("README.md").is_file());
    assert!(out_dir.join("tour.json").is_file());
    assert!(out_dir
        .join("scenes")
        .join("lobby")
        .join("config.json")
        .is_file());
    assert!(out_dir
        .join("scenes")
        .join("hall")
        .join("config.json")
        .is_file());

    let got = std::fs::read_to_string(out_dir.join("tour.json")).unwrap();
    let expected = r#"{
  "version": 1,
  "title": "Test Tour",
  "initial_scene": "lobby",
  "api": {
    "version": 1
  },
  "theme": {
    "version": 1,
    "vars": {
      "--as-accent": "rgba(255, 120, 60, 0.95)"
    },
    "css_path": "theme.css"
  },
  "scenes": [
    {
      "id": "lobby",
      "title": "Lobby",
      "config": "scenes/lobby/config.json",
      "initial_view": {
        "yaw_deg": 10.0,
        "pitch_deg": 0.0,
        "fov_deg": 70.0
      },
      "hotspots": [
        {
          "id": "to_hall",
          "title": "To Hall",
          "yaw_deg": 35.0,
          "pitch_deg": -5.0,
          "target_scene": "hall"
        }
      ]
    },
    {
      "id": "hall",
      "title": "Hall",
      "config": "scenes/hall/config.json",
      "initial_view": {
        "yaw_deg": 200.0,
        "pitch_deg": 0.0,
        "fov_deg": 75.0
      },
      "hotspots": []
    }
  ]
}"#;
    assert_eq!(got, expected);
}

#[test]
fn export_tour_generated_ids_are_deterministic_across_runs() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let a_dir = root.join("a");
    write_test_images(&a_dir, "a.png", "b.png");
    let _a_proj = write_project(&a_dir, "a.png", "b.png", 0.0);
    let b_dir = root.join("b");
    write_test_images(&b_dir, "a.png", "b.png");
    let _b_proj = write_project(&b_dir, "a.png", "b.png", 0.0);

    let spec = serde_json::json!({
        "version": 1,
        "initial_scene": "a/project.json",
        "scenes": [
            {
                "project": "a/project.json",
                "mode": "equirect",
                "equirect_width": 256,
                "hotspots": [
                    {"yaw_deg": 0.0, "pitch_deg": 0.0, "target_scene": "b/project.json"}
                ]
            },
            {
                "project": "b/project.json",
                "mode": "equirect",
                "equirect_width": 256
            }
        ]
    });
    let spec_path = root.join("tour_spec.json");
    std::fs::write(&spec_path, serde_json::to_vec_pretty(&spec).unwrap()).unwrap();

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let out1 = root.join("out1");
    let out2 = root.join("out2");

    let s1 = Command::new(bin)
        .arg("export-tour")
        .arg("--tour")
        .arg(&spec_path)
        .arg("--out-dir")
        .arg(&out1)
        .status()
        .unwrap();
    assert!(s1.success());

    let s2 = Command::new(bin)
        .arg("export-tour")
        .arg("--tour")
        .arg(&spec_path)
        .arg("--out-dir")
        .arg(&out2)
        .status()
        .unwrap();
    assert!(s2.success());

    let t1 = std::fs::read(out1.join("tour.json")).unwrap();
    let t2 = std::fs::read(out2.join("tour.json")).unwrap();
    assert_eq!(t1, t2);

    let tour: serde_json::Value = serde_json::from_slice(&t1).unwrap();
    let scenes = tour["scenes"].as_array().unwrap();
    assert_eq!(scenes.len(), 2);

    for sc in scenes {
        let cfg_rel = sc["config"].as_str().unwrap();
        let a = std::fs::read(out1.join(cfg_rel)).unwrap();
        let b = std::fs::read(out2.join(cfg_rel)).unwrap();
        assert_eq!(a, b, "scene config differs for {cfg_rel}");

        // Deep-zoom manifest should exist and be valid.
        let vcfg: serde_json::Value = serde_json::from_slice(&a).unwrap();
        let mf_rel = vcfg["deep_zoom_manifest"].as_str().unwrap();
        assert!(out1.join(cfg_rel).parent().unwrap().join(mf_rel).is_file());
    }
}

#[test]
fn export_tour_sanitizes_scene_ids_and_prevents_path_traversal() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let a_dir = root.join("a");
    write_test_images(&a_dir, "a.png", "b.png");
    let _a_proj = write_project(&a_dir, "a.png", "b.png", 0.0);
    let b_dir = root.join("b");
    write_test_images(&b_dir, "a.png", "b.png");
    let _b_proj = write_project(&b_dir, "a.png", "b.png", 0.0);

    // Scene id attempts to escape out_dir/scenes via ../..; exporter must sanitize.
    let spec = serde_json::json!({
        "version": 1,
        "initial_scene": "../../outside",
        "scenes": [
            {
                "id": "../../outside",
                "project": "a/project.json",
                "mode": "equirect",
                "equirect_width": 256
            },
            {
                "id": "safe",
                "project": "b/project.json",
                "mode": "equirect",
                "equirect_width": 256,
                "hotspots": [
                    {"yaw_deg": 0.0, "pitch_deg": 0.0, "target_scene": "../../outside"}
                ]
            }
        ]
    });
    let spec_path = root.join("tour_spec.json");
    std::fs::write(&spec_path, serde_json::to_vec_pretty(&spec).unwrap()).unwrap();

    let out_dir = root.join("out");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export-tour")
        .arg("--tour")
        .arg(&spec_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .status()
        .unwrap();
    assert!(status.success());

    // The sanitized id should be a safe directory under scenes/.
    assert!(out_dir
        .join("scenes")
        .join("outside")
        .join("config.json")
        .is_file());

    // Ensure we did not create files outside the export bundle root.
    assert!(!root.join("outside").exists());

    // Output tour.json should refer to the sanitized id.
    let tour_bytes = std::fs::read(out_dir.join("tour.json")).unwrap();
    let tour: serde_json::Value = serde_json::from_slice(&tour_bytes).unwrap();
    assert_eq!(tour["initial_scene"].as_str().unwrap(), "outside");
}
