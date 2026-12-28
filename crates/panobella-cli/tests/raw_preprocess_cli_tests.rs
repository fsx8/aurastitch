//! CLI `--raw-*` preprocess flags (ADR-0013 deferred wiring).
//!
//! The persisted `RawPreprocessParams` surface (noise-reduction strength,
//! CA mode + manual scales, highlight recovery) had no CLI exposure. These
//! tests pin the flag parsing, the project persistence, and the strict
//! error messages. No decodable synthetic RAW fixture exists in-repo (a
//! rawloader-decodable DNG needs real CFA tags), so the happy paths run on
//! raster inputs: the flags must parse, thread through `align`, and persist
//! into the written project even though they only change RAW decodes.

use std::process::Command;
use tempfile::TempDir;

fn write_textured_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = image::RgbaImage::new(256, 128);
    for y in 0..img.height() {
        for x in 0..img.width() {
            // Spatially distinct corners survive the real geometric inlier gate.
            let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
            img.put_pixel(x, y, image::Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    img.save(dir.join("b.png")).unwrap();
}

fn run_cli(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_panobella-cli"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn raw_flags_parse_thread_and_persist_into_the_stitch_project() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);
    let out = tmp.path().join("pano.png");
    let project = tmp.path().join("pano.panobella.json");

    let (ok, log) = run_cli(&[
        "stitch",
        "-i",
        job.join("a.png").to_str().unwrap(),
        "-i",
        job.join("b.png").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--project",
        project.to_str().unwrap(),
        "--raw-nr",
        "medium",
        "--raw-ca",
        "manual",
        "--raw-ca-scales",
        "0.0005,-0.0005",
        "--raw-highlight-recovery",
    ]);
    assert!(ok, "stitch failed: {log}");
    assert!(out.exists(), "rendered output missing");

    let loaded =
        panobella_project::PanobellaProjectV1::load_json(&project).expect("project not written");
    let raw = &loaded.photometric.raw_preprocess;
    assert!(raw.noise_reduction);
    assert_eq!(
        raw.noise_reduction_strength,
        panobella_core::raw::RawNoiseReduction::Medium
    );
    assert!(raw.ca_removal);
    assert_eq!(raw.ca_mode, panobella_core::raw::RawCaMode::Manual);
    assert!((raw.ca_manual_scales.r - 0.0005).abs() < 1e-12);
    assert!((raw.ca_manual_scales.b + 0.0005).abs() < 1e-12);
    assert!(raw.highlight_recovery);
}

#[test]
fn stitch_without_raw_flags_persists_serde_default_params() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);
    let out = tmp.path().join("pano.png");
    let project = tmp.path().join("pano.panobella.json");

    let (ok, log) = run_cli(&[
        "stitch",
        "-i",
        job.join("a.png").to_str().unwrap(),
        "-i",
        job.join("b.png").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--project",
        project.to_str().unwrap(),
    ]);
    assert!(ok, "stitch failed: {log}");

    let loaded =
        panobella_project::PanobellaProjectV1::load_json(&project).expect("project not written");
    assert_eq!(
        loaded.photometric.raw_preprocess,
        panobella_core::raw::RawPreprocessParams::default(),
        "no raw flags must keep the serde-default params (byte-stable projects)"
    );
}

#[test]
fn align_rejects_raw_ca_manual_without_scales() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);
    let (ok, log) = run_cli(&[
        "align",
        "-i",
        job.join("a.png").to_str().unwrap(),
        "-i",
        job.join("b.png").to_str().unwrap(),
        "-o",
        tmp.path().join("out.json").to_str().unwrap(),
        "--raw-ca",
        "manual",
    ]);
    assert!(!ok, "manual CA without scales must fail");
    assert!(
        log.contains("--raw-ca manual requires --raw-ca-scales"),
        "actionable error expected, got: {log}"
    );
}

#[test]
fn align_rejects_raw_ca_scales_without_manual_mode() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);
    let (ok, log) = run_cli(&[
        "align",
        "-i",
        job.join("a.png").to_str().unwrap(),
        "-i",
        job.join("b.png").to_str().unwrap(),
        "-o",
        tmp.path().join("out.json").to_str().unwrap(),
        "--raw-ca-scales",
        "0.1,0.1",
    ]);
    assert!(!ok, "scales without manual must fail");
    assert!(
        log.contains("--raw-ca-scales requires --raw-ca manual"),
        "actionable error expected, got: {log}"
    );
}

#[test]
fn align_rejects_unknown_raw_nr_value() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);
    let (ok, log) = run_cli(&[
        "align",
        "-i",
        job.join("a.png").to_str().unwrap(),
        "-i",
        job.join("b.png").to_str().unwrap(),
        "-o",
        tmp.path().join("out.json").to_str().unwrap(),
        "--raw-nr",
        "banana",
    ]);
    assert!(!ok, "unknown --raw-nr value must fail");
    assert!(
        log.contains("off|legacy|low|medium|high"),
        "supported values expected in the error, got: {log}"
    );
}

#[test]
fn align_rejects_malformed_raw_ca_scales() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);
    let (ok, log) = run_cli(&[
        "align",
        "-i",
        job.join("a.png").to_str().unwrap(),
        "-i",
        job.join("b.png").to_str().unwrap(),
        "-o",
        tmp.path().join("out.json").to_str().unwrap(),
        "--raw-ca",
        "manual",
        "--raw-ca-scales",
        "0.1",
    ]);
    assert!(!ok, "malformed scales must fail");
    assert!(
        log.contains("expected two comma-separated numbers"),
        "actionable error expected, got: {log}"
    );
}
