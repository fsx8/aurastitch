//! End-to-end `--dng-f16-shift` (the deferred CLI surface of ADR-0020).
//!
//! The f16 HDR DNG BaselineExposure auto policy itself is pinned by
//! aurastitch-core (`export::formats::tiff`); these tests pin the CLI knob:
//!
//! - omitted flag stays byte-identical to `--dng-f16-shift off` on in-range
//!   data (both run the k=0 path: no scaling, no BaselineExposure tag),
//! - a fixed shift (`2`) differs from the auto choice on out-of-range data
//!   (scene-linear values above 1.0), in tag and in stored samples,
//! - invalid values (`0`, `17`, non-numeric) fail with actionable errors.

use std::path::Path;
use std::process::Command;

use aurastitch_core::export::options::{HdrSampleFormat, TiffOptions};

const DNG_TAG_BASELINE_EXPOSURE: tiff::tags::Tag = tiff::tags::Tag::Unknown(50731);

fn run_export(project: &Path, out: &Path, extra_args: &[&str]) -> Result<(), String> {
    let out_str = out.to_str().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .args(["export", "--project"])
        .arg(project)
        .args(["--out", out_str])
        .args(extra_args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "export failed: {}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Reads the DNG BaselineExposure tag (SRATIONAL EV), if present.
fn read_baseline_exposure(dec: &mut tiff::decoder::Decoder<std::fs::File>) -> Option<(i32, i32)> {
    match dec.find_tag(DNG_TAG_BASELINE_EXPOSURE).unwrap() {
        Some(tiff::decoder::ifd::Value::SRational(n, d)) => Some((n, d)),
        Some(other) => panic!("unexpected BaselineExposure value type: {other:?}"),
        None => None,
    }
}

/// Decodes a float16 DNG's samples as f32.
fn f16_samples(path: &Path) -> Vec<f32> {
    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
    match dec.read_image().unwrap() {
        tiff::decoder::DecodingResult::F16(v) => v.into_iter().map(f32::from).collect(),
        other => panic!("unexpected DNG pixel type: {other:?}"),
    }
}

fn f16_export_args() -> Vec<&'static str> {
    vec!["--format", "dng", "--hdr-sample-format", "float16"]
}

#[test]
fn dng_f16_shift_off_is_byte_identical_to_omitted_flag_on_in_range_data() {
    let dir = tempfile::tempdir().unwrap();
    let written = aurastitch_project::samples::write_sample_project(
        aurastitch_project::samples::SampleProjectKind::TutorialTiny,
        &dir.path().join("proj"),
    )
    .unwrap();

    let plain = dir.path().join("plain.dng");
    let plain_again = dir.path().join("plain_again.dng");
    let off = dir.path().join("off.dng");
    run_export(&written.project_path, &plain, &f16_export_args()).unwrap();
    run_export(&written.project_path, &plain_again, &f16_export_args()).unwrap();
    run_export(
        &written.project_path,
        &off,
        &[f16_export_args(), vec!["--dng-f16-shift", "off"]].concat(),
    )
    .unwrap();

    // Determinism sanity: two plain runs are byte-identical.
    assert_eq!(
        std::fs::read(&plain).unwrap(),
        std::fs::read(&plain_again).unwrap(),
        "f16 DNG export must be deterministic across runs"
    );

    // The pinned no-flag behavior: omitted == --dng-f16-shift off, byte for
    // byte (the LDR tutorial fixture stays within [0,1], so both runs take
    // the k=0 path with no scaling and no tag).
    assert_eq!(
        std::fs::read(&plain).unwrap(),
        std::fs::read(&off).unwrap(),
        "--dng-f16-shift off must be byte-identical to the omitted flag on in-range data"
    );

    // In-range proof: the auto policy chose k=0, i.e. no BaselineExposure tag.
    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&plain).unwrap()).unwrap();
    assert!(
        read_baseline_exposure(&mut dec).is_none(),
        "in-range fixture must not gain a BaselineExposure tag"
    );
}

#[test]
fn dng_f16_shift_fixed_differs_from_auto_on_out_of_range_data() {
    let dir = tempfile::tempdir().unwrap();
    let written = aurastitch_project::samples::write_sample_project(
        aurastitch_project::samples::SampleProjectKind::TutorialTiny,
        &dir.path().join("proj"),
    )
    .unwrap();

    // Swap the 8-bit inputs for float32 TIFFs carrying scene-linear values
    // above 1.0 (red = 1.75): auto must pick k = ceil(log2(1.75)) = 1, so a
    // fixed `2` differs from auto in tag and in stored samples.
    let (w, h) = (96u32, 64u32);
    let mut rgb = vec![0f32; (w as usize) * (h as usize) * 3];
    for i in (0..rgb.len()).step_by(3) {
        rgb[i] = 1.75;
        rgb[i + 1] = 0.25;
        rgb[i + 2] = 0.5;
    }
    let opts = TiffOptions {
        hdr_sample_format: HdrSampleFormat::Float32,
        ..Default::default()
    };
    let in_a = written.dir.join("hdr_a.tif");
    let in_b = written.dir.join("hdr_b.tif");
    // TiffOptions is Copy; the same options write both identical inputs.
    aurastitch_core::export::formats::tiff::write_rgb32f_tiff(&in_a, w, h, &rgb, opts).unwrap();
    aurastitch_core::export::formats::tiff::write_rgb32f_tiff(&in_b, w, h, &rgb, opts).unwrap();

    let mut project_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&written.project_path).unwrap()).unwrap();
    project_json["images"][0]["image"]["path"] = serde_json::Value::String("hdr_a.tif".into());
    project_json["images"][1]["image"]["path"] = serde_json::Value::String("hdr_b.tif".into());
    std::fs::write(
        &written.project_path,
        serde_json::to_string_pretty(&project_json).unwrap(),
    )
    .unwrap();

    let auto = dir.path().join("auto.dng");
    let fixed = dir.path().join("fixed.dng");
    run_export(&written.project_path, &auto, &f16_export_args()).unwrap();
    run_export(
        &written.project_path,
        &fixed,
        &[f16_export_args(), vec!["--dng-f16-shift", "2"]].concat(),
    )
    .unwrap();

    // Auto on out-of-range data: +1 EV recorded, samples scaled by 2^-1.
    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&auto).unwrap()).unwrap();
    assert_eq!(
        read_baseline_exposure(&mut dec),
        Some((1, 1)),
        "auto must record ceil(log2(1.75)) = 1 EV"
    );
    // Fixed override: +2 EV recorded instead.
    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&fixed).unwrap()).unwrap();
    assert_eq!(
        read_baseline_exposure(&mut dec),
        Some((2, 1)),
        "fixed --dng-f16-shift 2 must record 2 EV, overriding the auto choice"
    );

    // Stored samples reflect the different shifts: max stored value is
    // 1.75/2 under auto and 1.75/4 under the fixed shift (the bright channel
    // survives the render, so the output max is the shifted 1.75).
    let auto_max = f16_samples(&auto).into_iter().fold(0.0f32, f32::max);
    let fixed_max = f16_samples(&fixed).into_iter().fold(0.0f32, f32::max);
    assert!(
        (auto_max - 0.875).abs() < 1e-3,
        "auto stored max should be 1.75/2 = 0.875, got {auto_max}"
    );
    assert!(
        (fixed_max - 0.4375).abs() < 1e-3,
        "fixed stored max should be 1.75/4 = 0.4375, got {fixed_max}"
    );
}

#[test]
fn dng_f16_shift_rejects_invalid_values() {
    let dir = tempfile::tempdir().unwrap();
    let written = aurastitch_project::samples::write_sample_project(
        aurastitch_project::samples::SampleProjectKind::TutorialTiny,
        &dir.path().join("proj"),
    )
    .unwrap();

    for bad in ["0", "17", "wat"] {
        let err = run_export(
            &written.project_path,
            &dir.path().join("never.dng"),
            &[f16_export_args(), vec!["--dng-f16-shift", bad]].concat(),
        )
        .unwrap_err();
        assert!(
            err.contains("--dng-f16-shift"),
            "rejection for {bad:?} must name the flag: {err}"
        );
    }

    // The range rejection states the accepted fixed range.
    let err = run_export(
        &written.project_path,
        &dir.path().join("never.dng"),
        &[f16_export_args(), vec!["--dng-f16-shift", "17"]].concat(),
    )
    .unwrap_err();
    assert!(
        err.contains("1..=16"),
        "range rejection must state 1..=16: {err}"
    );
}
