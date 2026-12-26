//! Regression tests for the one-shot `stitch` command (align + frame + export).

use std::process::Command;
use tempfile::TempDir;

fn write_textured_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    // Two identical textured images: alignment is trivial (identity), but the
    // test exercises the full align -> frame -> export plumbing.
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

#[test]
fn stitch_writes_framed_output_and_intermediate_project() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);

    let out = tmp.path().join("pano.png");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .arg("stitch")
        .arg("-i")
        .arg(job.join("a.png"))
        .arg(job.join("b.png"))
        .arg("--out")
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success(), "stitch command failed");

    // Rendered panorama exists.
    let rendered = image::open(&out).expect("stitch output missing");
    assert!(rendered.width() > 0 && rendered.height() > 0);

    // Intermediate project was written next to the output and references the
    // inputs with paths that resolve.
    let project_path = tmp.path().join("pano.aurastitch.json");
    let project = aurastitch_project::AuraProjectV1::load_json(&project_path)
        .expect("intermediate project missing");
    assert_eq!(project.images.len(), 2);
    assert!(project.editor.crop_rect.is_some(), "expected auto-framing");
}

#[test]
fn legacy_stitch_resolves_relative_inputs_from_invocation_directory() {
    let tmp = TempDir::new().unwrap();
    let source = tmp.path().join("source");
    write_textured_images(&source);
    std::fs::create_dir(tmp.path().join("out")).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .current_dir(tmp.path())
        .args([
            "--input",
            "source/a.png",
            "source/b.png",
            "--output",
            "out/pano.png",
            "--final-render",
            "--final-width",
            "128",
            "--final-height",
            "64",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(image::open(tmp.path().join("out/pano.png")).is_ok());
}

#[test]
fn stitch_honors_explicit_project_path() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);

    let out = tmp.path().join("out").join("pano.png");
    let project = tmp.path().join("explicit.aurastitch.json");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .current_dir(&job)
        .arg("stitch")
        .arg("-i")
        .arg("a.png")
        .arg("-i")
        .arg("b.png")
        .arg("--out")
        .arg(&out)
        .arg("--project")
        .arg(&project)
        .status()
        .unwrap();
    assert!(status.success(), "stitch command failed");
    assert!(project.exists(), "explicit project path not written");
    assert!(out.exists(), "output not written");
}

#[test]
fn stitch_persists_line_level_and_no_auto_level_flags() {
    let tmp = TempDir::new().unwrap();
    let job = tmp.path().join("job");
    write_textured_images(&job);
    let out = tmp.path().join("pano.png");
    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("stitch")
        .arg("-i")
        .arg(job.join("a.png"))
        .arg(job.join("b.png"))
        .arg("--out")
        .arg(&out)
        .args(["--level-from-lines", "--no-auto-level"])
        .status()
        .unwrap();
    assert!(status.success());
    let project =
        aurastitch_project::AuraProjectV1::load_json(&tmp.path().join("pano.aurastitch.json"))
            .unwrap();
    assert!(project.metadata_placement.level_from_lines);
    assert!(!project.metadata_placement.auto_level);
}
