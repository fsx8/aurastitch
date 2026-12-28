use std::process::Command;

use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn make_test_jpeg(w: u32, h: u32) -> Vec<u8> {
    let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) as usize) * 3;
            rgb[i] = ((x.wrapping_mul(13) ^ y.wrapping_mul(37)) & 255) as u8;
            rgb[i + 1] = ((x.wrapping_mul(7).wrapping_add(y.wrapping_mul(3))) & 255) as u8;
            rgb[i + 2] = (255u8).wrapping_sub(rgb[i + 1]);
        }
    }
    let mut cur = std::io::Cursor::new(Vec::new());
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cur, 90);
    enc.encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .unwrap();
    cur.into_inner()
}

#[test]
fn qtvr_convert_equirect_preserves_jpeg_bytes() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let w = 64u32;
    let h = 32u32;
    let jpg = make_test_jpeg(w, h);

    let mov = tmp.path().join("in.mov");
    aurastitch_core::export::qtvr::write_legacy_qtvr_mov_jpeg(&mov, w, h, &jpg).unwrap();

    let out_dir = tmp.path().join("out");
    let status = Command::new(bin)
        .arg("qtvr-convert")
        .arg("--input")
        .arg(&mov)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--mode")
        .arg("equirect")
        .status()
        .expect("failed to execute process");
    assert!(status.success());

    let out_jpg = std::fs::read(out_dir.join("equirect.jpg")).unwrap();
    assert_eq!(out_jpg, jpg);
}

#[test]
fn qtvr_convert_rejects_non_equirect_legacy_inputs() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let w = 64u32;
    let h = 40u32;
    let jpg = make_test_jpeg(w, h);

    let mov = tmp.path().join("bad.mov");
    aurastitch_core::export::qtvr::write_legacy_qtvr_mov_jpeg(&mov, w, h, &jpg).unwrap();

    let out_dir = tmp.path().join("out");
    let output = Command::new(bin)
        .arg("qtvr-convert")
        .arg("--input")
        .arg(&mov)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--mode")
        .arg("cubemap")
        .output()
        .expect("failed to execute process");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unsupported input"), "stderr={stderr}");
}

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
    let mut p = aurastitch_project::AuraProjectV1 {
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
    // Keep it simple/fast.
    p.photometric.localwarp = "off".to_string();
    p.photometric.deghost = "off".to_string();
    p.photometric.hole_fill = "off".to_string();
    p.photometric.seam = "off".to_string();

    let path = dir.join("project.json");
    p.save_json(&path).unwrap();
    path
}

#[test]
fn export360_with_qtvr_writes_mov_and_roundtrips() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    write_test_images(tmp.path());
    let project = write_project(tmp.path());

    let out_dir = tmp.path().join("export");
    let status = Command::new(bin)
        .arg("export360")
        .arg("--project")
        .arg(&project)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--mode")
        .arg("equirect")
        .arg("--qtvr")
        .status()
        .expect("failed to execute process");
    assert!(status.success());

    let mov = out_dir.join("qtvr.mov");
    assert!(mov.exists());

    let jpg = std::fs::read(out_dir.join("equirect.jpg")).unwrap();
    let extracted = aurastitch_core::export::qtvr::extract_legacy_qtvr_first_jpeg(&mov).unwrap();
    assert_eq!(extracted.jpeg_bytes, jpg);
}
