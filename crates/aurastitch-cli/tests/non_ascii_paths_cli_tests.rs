use std::process::Command;

use image::{Rgba, RgbaImage};

fn write_pattern(path: &std::path::Path, seed: u8) {
    let mut img = RgbaImage::new(48, 24);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(7) ^ y.wrapping_mul(13)) as u8).wrapping_add(seed);
            img.put_pixel(x, y, Rgba([v, 255u8.wrapping_sub(v), v ^ 0x5A, 255]));
        }
    }
    img.save(path).unwrap();
}

fn project_image(id: u32, rel: &str) -> aurastitch_project::ProjectImageV1 {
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

#[test]
fn export_cli_handles_non_ascii_project_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("m17-é1_日本_🧵");
    std::fs::create_dir_all(&root).unwrap();

    let a = root.join("左.png");
    let b = root.join("右.png");
    write_pattern(&a, 17);
    write_pattern(&b, 61);

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![project_image(0, "左.png"), project_image(1, "右.png")],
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
        // Render gate: one identity control point supplies explicit
        // manual geometry so this path-plumbing export keeps rendering its
        // two-image project.
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("cp-min".to_string()),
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
            output_width: 96,
            output_height: 48,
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
    project.validate_basic().unwrap();
    let project_path = root.join("工程.project.json");
    project.save_json(&project_path).unwrap();

    let out = root.join("輸出 panorama.png");
    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("png")
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();

    assert!(status.success());
    assert!(out.is_file(), "missing output {}", out.display());
}
