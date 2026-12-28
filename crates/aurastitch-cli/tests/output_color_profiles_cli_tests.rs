use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn write_pattern(path: &std::path::Path, seed: u8) {
    let mut img = RgbaImage::new(64, 32);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(17) ^ y.wrapping_mul(9)) as u8).wrapping_add(seed);
            img.put_pixel(x, y, Rgba([v, 255u8.wrapping_sub(v), v ^ 0x55, 255]));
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

fn write_minimal_project(
    project_path: &std::path::Path,
    rel_a: &str,
    rel_b: &str,
    ldr_profile: Option<&str>,
    hdr_profile: Option<&str>,
) {
    let output = aurastitch_project::OutputSettingsV1 {
        format: "png".to_string(),
        colorspace: "srgb".to_string(),
        ldr_profile: ldr_profile.map(|s| s.to_string()),
        hdr_profile: hdr_profile.map(|s| s.to_string()),
        ..Default::default()
    };
    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![project_image(0, rel_a), project_image(1, rel_b)],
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
        // manual geometry so these ICC/profile plumbing exports keep
        // rendering their (deliberately unalignable) two-image project.
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("cp-min".to_string()),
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
        output,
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
    project.validate_basic().unwrap();
    project.save_json(project_path).unwrap();
}

#[test]
fn export_png_embeds_display_p3_icc_when_ldr_profile_is_set() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    write_pattern(&a, 7);
    write_pattern(&b, 23);

    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, "a.png", "b.png", Some("display_p3"), None);

    let out = tmp.path().join("out.png");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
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
    assert!(out.is_file());

    let bytes = std::fs::read(&out).unwrap();
    let (_name, embedded) = aurastitch_core::export::color_profile::png_extract_iccp(&bytes)
        .unwrap()
        .expect("expected iCCP");
    let expected = aurastitch_core::color::build_output_icc_profile_bytes(
        aurastitch_core::color::OutputPrimaries::DisplayP3,
        aurastitch_core::color::OutputEncoding::SRGB,
    );
    assert_eq!(embedded, expected);

    let mut color_path = out.clone();
    color_path.set_extension("color.json");
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&color_path).unwrap()).unwrap();
    assert_eq!(doc["schema_version"], 2);
    assert_eq!(doc["output"]["resolved_profile"], "display_p3");
    assert_eq!(doc["output"]["embedding"]["embeds_icc"], true);
}

#[test]
fn export_exr_writes_rec2020_chromaticities_and_icc_sidecar() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    write_pattern(&a, 9);
    write_pattern(&b, 31);

    let project_path = tmp.path().join("project.json");
    write_minimal_project(
        &project_path,
        "a.png",
        "b.png",
        None,
        Some("linear_rec2020"),
    );

    let out = tmp.path().join("out.exr");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("exr")
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(out.is_file());

    let meta = aurastitch_core::export::formats::exr::validate_exr_header(&out, 128, 64).unwrap();
    let chroma = meta.headers[0]
        .shared_attributes
        .chromaticities
        .expect("expected chromaticities");
    // Rec.2020
    assert!((chroma.red.x() - 0.708).abs() < 1e-6);
    assert!((chroma.red.y() - 0.292).abs() < 1e-6);

    let mut icc_path = out.clone();
    icc_path.set_extension("icc");
    assert!(icc_path.is_file(), "expected EXR ICC sidecar");
    let embedded = std::fs::read(&icc_path).unwrap();
    let expected = aurastitch_core::color::build_output_icc_profile_bytes(
        aurastitch_core::color::OutputPrimaries::Rec2020,
        aurastitch_core::color::OutputEncoding::Linear,
    );
    assert_eq!(embedded, expected);
}

#[test]
fn export_tiff16_embeds_icc_tag() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    write_pattern(&a, 5);
    write_pattern(&b, 17);

    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, "a.png", "b.png", Some("display_p3"), None);

    let out = tmp.path().join("out.tif");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("tiff16")
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(out.is_file());

    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&out).unwrap()).unwrap();
    let embedded = dec
        .get_tag_u8_vec(tiff::tags::Tag::Unknown(34675))
        .expect("expected ICCProfile tag");
    let expected = aurastitch_core::color::build_output_icc_profile_bytes(
        aurastitch_core::color::OutputPrimaries::DisplayP3,
        aurastitch_core::color::OutputEncoding::SRGB,
    );
    assert_eq!(embedded, expected);
}

#[test]
fn export_exr_rejects_invalid_persisted_nonlinear_hdr_profile() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    write_pattern(&a, 1);
    write_pattern(&b, 2);

    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, "a.png", "b.png", None, None);
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&project_path).unwrap()).unwrap();
    doc["output"]["hdr_profile"] = serde_json::Value::String("srgb".to_string());
    std::fs::write(&project_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

    let out = tmp.path().join("out.exr");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let output = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("exr")
        .arg("--bundle")
        .arg("basic")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("output.hdr_profile=srgb"),
        "stderr={stderr}"
    );
}
