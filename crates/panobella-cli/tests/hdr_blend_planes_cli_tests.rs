//! End-to-end HDR blend planes + merge-using through the real CLI.
//!
//! `--hdr-blend-planes` on `export` (and `stitch`) must emit one
//! full-canvas 32-bit-float radiance TIFF per exposure group next to the
//! main output (`<stem>_exposure_<n>.tif`), must leave the main output
//! byte-identical (default off = byte-identical; the flag adds files but
//! changes no pixels), must reject DNG output and the schema-invalid flag
//! combinations with the SAME messages the project validation uses, and
//! `--hdr-merge-using` must replace the main output with the merged
//! panorama (float radiance for true-hdr into a float-capable format,
//! fused LDR otherwise).

use std::path::Path;
use std::process::Command;

/// Two-image tutorial fixture with fabricated per-image EXIF exposure
/// triples: image 0 at 1/60 f2.8 ISO100, image 1 at 1/500 f4 ISO100 → two
/// distinct exposure levels with computable radiance scales → two HDR blend
/// planes.
fn write_two_exposure_project(dir: &Path) -> std::path::PathBuf {
    let written = panobella_project::samples::write_sample_project(
        panobella_project::samples::SampleProjectKind::TutorialTiny,
        dir,
    )
    .unwrap();
    let mut project =
        panobella_project::PanobellaProjectV1::load_json(&written.project_path).unwrap();
    assert_eq!(project.images.len(), 2, "tutorial fixture is two images");
    let triples = [
        (Some(1.0 / 60.0), Some(2.8), Some(100u32)),
        (Some(1.0 / 500.0), Some(4.0), Some(100u32)),
    ];
    for (img, (t, n, iso)) in project.images.iter_mut().zip(triples) {
        img.exif = Some(panobella_core::exif::ExifSummary {
            has_exif: true,
            exposure_time: t,
            f_number: n,
            iso,
            ..Default::default()
        });
    }
    project.save_json(&written.project_path).unwrap();
    written.project_path
}

fn run_cli(args: &[&std::path::Path]) -> Result<String, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_panobella-cli"))
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(combined)
    } else {
        Err(format!("exit status {}\n{combined}", out.status))
    }
}

fn run_export(project: &Path, out: &Path, extra_args: &[&str]) -> Result<(), String> {
    let mut args: Vec<&std::path::Path> = vec![
        Path::new("export"),
        Path::new("--project"),
        project,
        Path::new("--out"),
        out,
    ];
    args.extend(extra_args.iter().map(std::path::Path::new));
    run_cli(&args).map(|_| ())
}

fn plane_paths(out: &Path) -> Vec<std::path::PathBuf> {
    let dir = out.parent().unwrap();
    let stem = out.file_stem().unwrap().to_str().unwrap();
    let mut planes: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(&format!("{stem}_exposure_")))
        })
        .collect();
    planes.sort();
    planes
}

/// Decode a written HDR blend plane as 32-bit float and return its sample
/// buffer (the HDR writer's IEEEFP f32 contract).
fn decode_hdr_plane_f32(path: &Path) -> Vec<f32> {
    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap())
        .unwrap_or_else(|e| panic!("plane {} must decode as a TIFF: {e}", path.display()));
    match dec.read_image().unwrap() {
        tiff::decoder::DecodingResult::F32(v) => v,
        other => panic!("plane {} must decode as f32, got {other:?}", path.display()),
    }
}

#[test]
fn export_hdr_blend_planes_emits_two_float_planes_and_keeps_main_output_identical() {
    let tmp = tempfile::tempdir().unwrap();

    // Plain run (no flag): no plane files, main output bytes = baseline.
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out_plain = tmp.path().join("plain").join("pano.png");
    run_export(&project, &out_plain, &[]).unwrap();
    assert!(
        plane_paths(&out_plain).is_empty(),
        "default off must not emit any plane files"
    );

    // Flag run: main output byte-identical + exactly two float planes.
    let project2 = write_two_exposure_project(&tmp.path().join("proj2"));
    let out_flag = tmp.path().join("flag").join("pano.png");
    run_export(&project2, &out_flag, &["--hdr-blend-planes"]).unwrap();
    assert_eq!(
        std::fs::read(&out_plain).unwrap(),
        std::fs::read(&out_flag).unwrap(),
        "--hdr-blend-planes must not change the main output bytes"
    );
    let planes = plane_paths(&out_flag);
    assert_eq!(
        planes,
        vec![
            out_flag.parent().unwrap().join("pano_exposure_1.tif"),
            out_flag.parent().unwrap().join("pano_exposure_2.tif"),
        ],
        "two exposure groups → two `<stem>_exposure_<n>.tif` HDR planes"
    );
    let w = image::open(&out_flag).unwrap().width();
    let h = image::open(&out_flag).unwrap().height();
    for plane in &planes {
        let samples = decode_hdr_plane_f32(plane);
        assert_eq!(
            samples.len(),
            (w * h * 3) as usize,
            "plane {} shares the main render canvas as RGB f32",
            plane.display()
        );
    }
}

#[test]
fn export_hdr_blend_planes_with_dng_output_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out = tmp.path().join("pano.dng");
    let err = run_export(&project, &out, &["--format", "dng", "--hdr-blend-planes"])
        .expect_err("DNG + HDR blend planes must be rejected");
    assert!(
        err.contains("not available for DNG output"),
        "unexpected error: {err}"
    );
    assert!(!out.exists(), "no output may be written on rejection");
}

#[test]
fn export_hdr_merge_using_without_planes_is_rejected_with_the_schema_message() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out = tmp.path().join("pano.png");
    let err = run_export(&project, &out, &["--hdr-merge-using", "true-hdr"])
        .expect_err("merge-using without planes must be rejected");
    assert!(
        err.contains("photometric.hdr_merge_using requires output.hdr_blend_planes"),
        "unexpected error: {err}"
    );
    assert!(!out.exists(), "no output may be written on rejection");
}

#[test]
fn export_blend_planes_and_hdr_blend_planes_flags_are_mutually_exclusive() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out = tmp.path().join("pano.png");
    let err = run_export(&project, &out, &["--blend-planes", "--hdr-blend-planes"])
        .expect_err("both plane flags must be rejected");
    assert!(
        err.contains("output.blend_planes and output.hdr_blend_planes are mutually exclusive"),
        "unexpected error: {err}"
    );
    assert!(!out.exists(), "no output may be written on rejection");
}

#[test]
fn export_hdr_merge_true_hdr_into_ldr_format_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out = tmp.path().join("pano.png");
    let err = run_export(
        &project,
        &out,
        &["--hdr-blend-planes", "--hdr-merge-using", "true-hdr"],
    )
    .expect_err("true_hdr into a PNG main output must be rejected");
    assert!(
        err.contains("low-dynamic-range container"),
        "unexpected error: {err}"
    );
    assert!(!out.exists(), "no output may be written on rejection");
}

#[test]
fn export_hdr_merge_true_hdr_replaces_the_main_output_with_a_float_radiance_panorama() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out = tmp.path().join("pano.tif");
    run_export(
        &project,
        &out,
        &[
            "--hdr-blend-planes",
            "--hdr-merge-using",
            "true-hdr",
            "--format",
            "tiff32f",
        ],
    )
    .unwrap();

    // The merged true-HDR panorama REPLACES the main output: the file now
    // decodes as 32-bit float radiance (and the planes stay next to it).
    let mut dec = tiff::decoder::Decoder::new(std::fs::File::open(&out).unwrap()).unwrap();
    match dec.read_image().unwrap() {
        tiff::decoder::DecodingResult::F32(v) => {
            assert!(
                v.iter().any(|&s| s > 1.0),
                "true-HDR radiance must survive above 1.0"
            );
        }
        other => panic!("merged true-HDR output must decode as f32, got {other:?}"),
    }
    let planes = plane_paths(&out);
    assert_eq!(planes.len(), 2, "the HDR planes stay next to the merge");
    for plane in &planes {
        assert!(!decode_hdr_plane_f32(plane).is_empty());
    }
}

#[test]
fn export_hdr_merge_exposure_fusion_replaces_the_main_output() {
    let tmp = tempfile::tempdir().unwrap();

    // Baseline main output without a merge.
    let project = write_two_exposure_project(&tmp.path().join("proj_plain"));
    let out_plain = tmp.path().join("plain").join("pano.png");
    run_export(&project, &out_plain, &[]).unwrap();

    let project2 = write_two_exposure_project(&tmp.path().join("proj2"));
    let out = tmp.path().join("fused").join("pano.png");
    run_export(
        &project2,
        &out,
        &["--hdr-blend-planes", "--hdr-merge-using", "exposure-fusion"],
    )
    .unwrap();

    // The fused LDR panorama REPLACES the standard render (different bytes;
    // the per-group feather composite + Mertens fusion differs from the
    // main multiband/seam render), and the planes stay next to it.
    assert_ne!(
        std::fs::read(&out_plain).unwrap(),
        std::fs::read(&out).unwrap(),
        "exposure fusion must replace the main render"
    );
    let planes = plane_paths(&out);
    assert_eq!(planes.len(), 2);
    for plane in &planes {
        assert!(!decode_hdr_plane_f32(plane).is_empty());
    }
}

#[test]
fn stitch_hdr_blend_planes_without_exif_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    let mut img = image::RgbaImage::new(256, 128);
    for y in 0..img.height() {
        for x in 0..img.width() {
            // Spatially distinct corners survive the real geometric inlier gate.
            let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
            img.put_pixel(x, y, image::Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    img.save(job.join("a.png")).unwrap();
    img.save(job.join("b.png")).unwrap();

    // No EXIF → unknown exposure scale → the HDR plane renderer must fail
    // instead of guessing a radiance scale. Like the desktop create flow,
    // the scale check lives in the shared renderer, so it fires at emission
    // time (after the main render); the failure surfaces before any plane
    // is written.
    let out = tmp.path().join("pano.png");
    let err = run_cli(&[
        std::path::Path::new("stitch"),
        std::path::Path::new("-i"),
        &job.join("a.png"),
        std::path::Path::new("-i"),
        &job.join("b.png"),
        std::path::Path::new("--out"),
        &out,
        std::path::Path::new("--hdr-blend-planes"),
    ])
    .expect_err("HDR blend planes without EXIF exposure data must be rejected");
    assert!(
        err.contains("full EXIF exposure"),
        "unexpected error: {err}"
    );
    assert!(
        plane_paths(&out).is_empty(),
        "no HDR plane may be written on rejection"
    );
}
