//! Render-gate regression tests:
//! a project whose automatic alignment failed must be refused by preview /
//! export rendering with an actionable diagnostic, instead of silently
//! rendering an identity panorama. Explicit camera geometry keeps rendering.

use std::process::Command;
use tempfile::TempDir;

/// Two mutually unrelated textured images: the real detector finds features in
/// each, but the verified match graph is disconnected, so automatic alignment
/// fails honestly.
fn write_unrelated_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let mut a = image::RgbaImage::new(256, 128);
    for y in 0..a.height() {
        for x in 0..a.width() {
            let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
            a.put_pixel(x, y, image::Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    // Image B: a completely different deterministic pattern (radial rings).
    let mut b = image::RgbaImage::new(256, 128);
    for y in 0..b.height() {
        for x in 0..b.width() {
            let dx = x as i32 - 128;
            let dy = y as i32 - 64;
            let ring = ((dx * dx + dy * dy) % 251) as u8;
            b.put_pixel(x, y, image::Rgba([ring, ring / 2, 255 - ring, 255]));
        }
    }
    a.save(dir.join("a.png")).unwrap();
    b.save(dir.join("b.png")).unwrap();
}

/// Two identical textured images: alignment trivially succeeds (the same
/// fixture construction as `stitch_cli_tests.rs`).
fn write_overlapping_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let mut img = image::RgbaImage::new(256, 128);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
            img.put_pixel(x, y, image::Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    img.save(dir.join("b.png")).unwrap();
}

fn run_cli(args: &[std::path::PathBuf]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_panobella-cli"))
        .args(args)
        .output()
        .expect("failed to run panobella-cli");
    let mut log = String::new();
    log.push_str(&String::from_utf8_lossy(&output.stdout));
    log.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.success(), log)
}

fn align_args(images: &[std::path::PathBuf], project: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut args = vec![
        "align".to_string().into(),
        "--preset".to_string().into(),
        "fast".to_string().into(),
        "--max-dimension".to_string().into(),
        "256".to_string().into(),
    ];
    for img in images {
        args.push("--input".to_string().into());
        args.push(img.clone());
    }
    args.push("--output".to_string().into());
    args.push(project.to_path_buf());
    args
}

fn export_args(project: &std::path::Path, out: &std::path::Path) -> Vec<std::path::PathBuf> {
    vec![
        "export".to_string().into(),
        "--project".to_string().into(),
        project.to_path_buf(),
        "--out".to_string().into(),
        out.to_path_buf(),
        "--format".to_string().into(),
        "png".to_string().into(),
    ]
}

/// The bug: `export` on a project whose automatic alignment had failed
/// (no control points, no camera solution) used to succeed and stack every
/// image at the identity rotation. It must now be refused with diagnostics.
#[test]
fn export_refuses_project_with_failed_auto_alignment() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_unrelated_images(&job);

    let project = tmp.path().join("failed.panobella.json");
    let (ok, log) = run_cli(&align_args(
        &[job.join("a.png"), job.join("b.png")],
        &project,
    ));
    assert!(!ok, "align of unrelated images must fail; log: {log}");

    let loaded = panobella_project::PanobellaProjectV1::load_json(&project)
        .expect("failed align still writes the project");
    assert_eq!(loaded.images.len(), 2);
    assert!(
        loaded.camera_solution.is_none(),
        "failed solve must not be reusable"
    );

    // The historical bug: this export used to exit 0 with identity geometry.
    let out = tmp.path().join("pano.png");
    let (ok, log) = run_cli(&export_args(&project, &out));
    assert!(
        !ok,
        "export of a failed-auto-align project must be refused; log: {log}"
    );
    assert!(
        log.contains("render refused") && log.contains("identity panorama"),
        "diagnostic must explain the refusal: {log}"
    );
    assert!(
        !out.exists(),
        "no output must be written for a refused render"
    );
}

/// Positive control: a project with connected alignment (a real solved camera
/// solution) still exports.
#[test]
fn export_succeeds_for_connected_alignment() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_overlapping_images(&job);

    let project = tmp.path().join("good.panobella.json");
    let (ok, log) = run_cli(&align_args(
        &[job.join("a.png"), job.join("b.png")],
        &project,
    ));
    assert!(ok, "align of overlapping images must succeed; log: {log}");
    let loaded = panobella_project::PanobellaProjectV1::load_json(&project).unwrap();
    assert!(
        loaded.camera_solution.is_some(),
        "successful align persists a reusable solution"
    );

    let out = tmp.path().join("pano.png");
    let (ok, log) = run_cli(&export_args(&project, &out));
    assert!(ok, "export of a solved project must succeed; log: {log}");
    assert!(out.exists());
}

/// Positive control on the explicit-geometry exception: taking the failed
/// project and adding nothing but a sequence-style per-image placement prior
/// for every image must render again (deliberate manual geometry).
#[test]
fn export_with_manual_metadata_priors_renders_despite_failed_alignment() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_unrelated_images(&job);

    let project_path = tmp.path().join("failed.panobella.json");
    let (ok, log) = run_cli(&align_args(
        &[job.join("a.png"), job.join("b.png")],
        &project_path,
    ));
    assert!(!ok, "align must fail; log: {log}");

    // Supply deliberate per-image pose priors covering every image (the
    // schema's per-image camera override mechanism for capture geometry).
    let mut project = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    let prior = |idx: u32, yaw: f64| panobella_core::alignment::MetadataPlacementPrior {
        image_idx: idx,
        yaw_deg: Some(yaw),
        pitch_deg: Some(0.0),
        roll_deg: Some(0.0),
        confidence: 1.0,
        source_kind: panobella_core::exif::CapturePoseSourceKind::Compass,
        tags_used: Vec::new(),
    };
    project.metadata_placement = panobella_project::MetadataPlacementSettingsV1 {
        enabled: true,
        images: std::collections::BTreeMap::from([
            (
                0,
                panobella_project::MetadataPlacementImageV1 {
                    enabled: true,
                    prior: Some(prior(0, 0.0)),
                    warning: None,
                },
            ),
            (
                1,
                panobella_project::MetadataPlacementImageV1 {
                    enabled: true,
                    prior: Some(prior(1, 30.0)),
                    warning: None,
                },
            ),
        ]),
        ..Default::default()
    };
    project.save_json(&project_path).unwrap();

    let out = tmp.path().join("pano.png");
    let (ok, log) = run_cli(&export_args(&project_path, &out));
    assert!(
        ok,
        "explicit per-image placement priors must keep rendering; log: {log}"
    );
    assert!(out.exists());
}
