use std::process::Command;

use tempfile::tempdir;

#[test]
fn validate_cli_reports_native_projects_and_corrupt_project_files() {
    let tmp = tempdir().unwrap();
    let nested = tmp.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let good = tmp.path().join("good.aurastitch");
    let bad = nested.join("bad.AURASTITCH-PROJECT");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../aurastitch-tests/datasets/final-quality-patch-retouch/project.json");
    aurastitch_project::AuraProjectV1::load_json(&fixture)
        .unwrap()
        .save_json(&good)
        .unwrap();
    std::fs::write(&bad, "{broken").unwrap();

    for (recursive, code, file_count) in [(false, 0, 1), (true, 3, 2)] {
        let output = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
            .arg("validate")
            .arg("--input")
            .arg(tmp.path())
            .args(["--recursive", if recursive { "true" } else { "false" }])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let files = report["files"].as_array().unwrap();
        assert_eq!(files.len(), file_count);
        assert!(files[0]["ok"].as_bool().unwrap());
        if recursive {
            assert_eq!(files[1]["issues"][0]["code"], "project.unreadable");
        }
    }
}

#[test]
fn validate_cli_reports_xmp_and_icc_for_jpeg_fixture() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let out_jpg = tmp.path().join("fixture.jpg");
    let w = 2u32;
    let h = 1u32;
    let rgb = vec![255u8, 0, 0, 0, 255, 0];
    let icc = aurastitch_core::color::build_output_icc_profile_bytes(
        aurastitch_core::color::OutputPrimaries::Bt709,
        aurastitch_core::color::OutputEncoding::SRGB,
    );
    let xmp = aurastitch_core::export::metadata::build_xmp_packet(
        &aurastitch_core::export::metadata::OutputMetadata::default(),
        w,
        h,
        true,
    );
    aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp_and_icc(
        &out_jpg,
        w,
        h,
        &rgb,
        aurastitch_core::export::options::JpegOptions {
            quality: 90,
            ..Default::default()
        },
        &xmp,
        &icc,
    )
    .unwrap();

    let report_path = tmp.path().join("report.json");
    let output = Command::new(bin)
        .arg("validate")
        .arg("--input")
        .arg(&out_jpg)
        .arg("--policy")
        .arg("aura-export")
        .arg("--expect-photosphere")
        .arg("--expect-icc")
        .arg("--out")
        .arg(&report_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(v["schema_version"].as_u64().unwrap(), 1);
    assert_eq!(v["summary"]["errors"].as_u64().unwrap(), 0);

    let files = v["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["kind"].as_str().unwrap(), "jpeg");
    assert!(files[0]["ok"].as_bool().unwrap());
    assert!(files[0]["details"]["xmp"]["photosphere_equirect"]
        .as_bool()
        .unwrap());
    assert!(files[0]["details"]["icc"]["present"].as_bool().unwrap());
}

#[test]
fn validate_cli_accepts_pto_fixture() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/aurastitch-core/tests/fixtures/pto/minimal.pto");

    let report_path = tmp.path().join("pto_report.json");
    let output = Command::new(bin)
        .arg("validate")
        .arg("--input")
        .arg(&fixture)
        .arg("--out")
        .arg(&report_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(v["summary"]["errors"].as_u64().unwrap(), 0);
    let files = v["files"].as_array().unwrap();
    assert_eq!(files[0]["kind"].as_str().unwrap(), "pto");
    assert_eq!(
        files[0]["details"]["panotools"]["images"].as_u64().unwrap(),
        2
    );
}

#[test]
fn validate_cli_reports_exr_chromaticities() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let out_exr = tmp.path().join("fixture.exr");
    let w = 1u32;
    let h = 1u32;
    let rgb32f = vec![0.25f32, 0.5, 1.0];
    aurastitch_core::export::formats::exr::write_rgb32f_exr(
        &out_exr,
        w,
        h,
        &rgb32f,
        aurastitch_core::export::options::ExrOptions::default(),
    )
    .unwrap();

    let report_path = tmp.path().join("exr_report.json");
    let output = Command::new(bin)
        .arg("validate")
        .arg("--input")
        .arg(&out_exr)
        .arg("--policy")
        .arg("aura-export")
        .arg("--out")
        .arg(&report_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    let files = v["files"].as_array().unwrap();
    assert_eq!(files[0]["kind"].as_str().unwrap(), "exr");
    assert!(files[0]["details"]["exr"]["has_chromaticities"]
        .as_bool()
        .unwrap());
}

#[test]
fn validate_cli_reports_bigtiff_structure_details() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let out_tiff = tmp.path().join("fixture.tiff");
    let w = 2u32;
    let h = 1u32;
    let rgb16 = vec![0u16, 32768, 65535, 65535, 32768, 0];
    aurastitch_core::export::formats::tiff::write_rgb16_tiff(
        &out_tiff,
        w,
        h,
        &rgb16,
        aurastitch_core::export::options::TiffOptions {
            bigtiff: aurastitch_core::export::options::BigTiffMode::On,
            ..Default::default()
        },
    )
    .unwrap();

    let report_path = tmp.path().join("tiff_report.json");
    let output = Command::new(bin)
        .arg("validate")
        .arg("--input")
        .arg(&out_tiff)
        .arg("--out")
        .arg(&report_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    let files = v["files"].as_array().unwrap();
    assert_eq!(files[0]["kind"].as_str().unwrap(), "tiff");
    assert_eq!(
        files[0]["details"]["tiff"]["flavor"].as_str().unwrap(),
        "big"
    );
    assert!(files[0]["details"]["tiff"]["fully_decoded"]
        .as_bool()
        .unwrap());
}

#[test]
fn validate_cli_found_issues_exit_code_is_distinct_from_crash() {
    let tmp = tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    // A plain JPEG without XMP/Photosphere GPano data: the aura-export policy
    // flags the missing Photo Sphere tags as errors.
    let out_jpg = tmp.path().join("plain.jpg");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        4,
        2,
        image::Rgba([10, 20, 30, 255]),
    ))
    .save(&out_jpg)
    .unwrap();

    let report_path = tmp.path().join("report.json");
    let output = Command::new(bin)
        .arg("validate")
        .arg("--input")
        .arg(&out_jpg)
        .arg("--policy")
        .arg("aura-export")
        .arg("--expect-photosphere")
        .arg("--out")
        .arg(&report_path)
        .output()
        .unwrap();

    // "Found issues" must be exit code 3, not the generic crash code 1.
    assert_eq!(
        output.status.code(),
        Some(3),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The report is still written so callers can inspect the issues.
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert!(v["summary"]["errors"].as_u64().unwrap() > 0);
}
