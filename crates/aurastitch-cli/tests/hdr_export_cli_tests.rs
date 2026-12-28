use std::process::Command;

use image::{GenericImageView as _, Rgba, RgbaImage};
use tempfile::tempdir;

fn write_pattern(path: &std::path::Path, seed: u8) {
    let mut img = RgbaImage::new(64, 32);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(11) ^ y.wrapping_mul(5)) as u8).wrapping_add(seed);
            img.put_pixel(x, y, Rgba([v, 255u8.wrapping_sub(v), v ^ 0x3C, 255]));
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

fn write_minimal_project(project_path: &std::path::Path, rel_a: &str, rel_b: &str) {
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
        // manual geometry so these format/EXR/TIFF plumbing tests keep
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
    project.validate_basic().unwrap();
    project.save_json(project_path).unwrap();
}

#[test]
fn export_cli_writes_exr_with_requested_piz_compression() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    write_pattern(&a, 7);
    write_pattern(&b, 23);

    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, "a.png", "b.png");
    let project_before = std::fs::read(&project_path).unwrap();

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
        .arg("--exr-compression")
        .arg("piz")
        .arg("--hdr-raw-motion-rejection")
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read(&project_path).unwrap(), project_before);
    assert!(out.is_file(), "missing EXR output {}", out.display());

    let meta = aurastitch_core::export::formats::exr::validate_exr_header(&out, 128, 64).unwrap();
    assert_eq!(format!("{:?}", meta.headers[0].compression), "PIZ");

    let loaded = image::open(&out).unwrap();
    assert_eq!(loaded.dimensions(), (128, 64));
}

#[test]
fn export_cli_writes_tiff16f_with_float16_samples() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    write_pattern(&a, 9);
    write_pattern(&b, 31);

    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, "a.png", "b.png");

    let out = tmp.path().join("out.tif");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--out")
        .arg(&out)
        .arg("--format")
        .arg("tiff16f")
        .arg("--compression")
        .arg("zip")
        .arg("--hdr-sample-format")
        .arg("float16")
        .arg("--bundle")
        .arg("basic")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(out.is_file(), "missing TIFF output {}", out.display());

    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&out).unwrap()).unwrap();
    assert_eq!(
        dec.get_tag_u16_vec(tiff::tags::Tag::BitsPerSample).unwrap(),
        vec![16, 16, 16]
    );
    assert_eq!(
        dec.get_tag_u16_vec(tiff::tags::Tag::SampleFormat).unwrap(),
        vec![3, 3, 3]
    );
    assert_eq!(
        dec.get_tag_unsigned::<u16>(tiff::tags::Tag::Compression)
            .unwrap(),
        tiff::tags::CompressionMethod::Deflate.to_u16()
    );
    match dec.read_image().unwrap() {
        tiff::decoder::DecodingResult::F16(v) => assert_eq!(v.len(), 128 * 64 * 3),
        other => panic!("unexpected TIFF type: {other:?}"),
    }
}

/// Decode the merged composite of an 8-bit RLE PSD into interleaved RGBA.
fn psd_composite_rgba8(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let be16 = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]) as usize;
    let be32 = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&bytes[..4], b"8BPS");
    assert_eq!((be16(4), be16(12), be16(22), be16(24)), (1, 4, 8, 3));
    let (h, w) = (be32(14), be32(18));
    let mut at = 26;
    at += 4 + be32(at); // colour mode data
    at += 4 + be32(at); // image resources
    at += 4 + be32(at); // layer and mask info
    assert_eq!(be16(at), 1, "RLE composite");
    at += 2;
    let counts: Vec<usize> = (0..4 * h).map(|i| be16(at + 2 * i)).collect();
    at += 8 * h;
    let mut rgba = vec![0u8; w * h * 4];
    for (row, &count) in counts.iter().enumerate() {
        let (c, y) = (row / h, row % h);
        let (mut src, end, mut x) = (at, at + count, 0);
        while src < end {
            let n = bytes[src] as i8;
            src += 1;
            if n >= 0 {
                for _ in 0..=n {
                    rgba[(y * w + x) * 4 + c] = bytes[src];
                    src += 1;
                    x += 1;
                }
            } else if n != -128 {
                for _ in 0..(1 - i32::from(n)) {
                    rgba[(y * w + x) * 4 + c] = bytes[src];
                    x += 1;
                }
                src += 1;
            }
        }
        assert_eq!(x, w, "row {row} decodes to the full width");
        at = end;
    }
    assert_eq!(at, bytes.len());
    (w as u32, h as u32, rgba)
}

#[test]
fn export_cli_psd_composite_matches_the_png_export() {
    let tmp = tempdir().unwrap();
    let a = tmp.path().join("a.png");
    let b = tmp.path().join("b.png");
    write_pattern(&a, 9);
    write_pattern(&b, 31);
    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, "a.png", "b.png");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let export = |out: &std::path::Path, format: &str| {
        let output = Command::new(bin)
            .arg("export")
            .arg("--project")
            .arg(&project_path)
            .arg("--out")
            .arg(out)
            .arg("--format")
            .arg(format)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{format}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let png = tmp.path().join("out.png");
    let psd = tmp.path().join("out.psd");
    let psb = tmp.path().join("out.psb");
    export(&png, "png");
    export(&psd, "psd");
    export(&psb, "psb");

    let reference = image::open(&png).unwrap();
    let (w, h, rgba) = psd_composite_rgba8(&std::fs::read(&psd).unwrap());
    assert_eq!((w, h), reference.dimensions());
    assert_eq!(rgba, reference.to_rgba8().into_raw());
    let psb_bytes = std::fs::read(&psb).unwrap();
    assert_eq!(&psb_bytes[..6], b"8BPS\0\x02");
}
