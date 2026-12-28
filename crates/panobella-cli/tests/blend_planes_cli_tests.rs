//! End-to-end blend-planes emission through the real CLI.
//!
//! `--blend-planes` on `export` (and `stitch`) must emit one full-canvas RGBA
//! 8-bit LZW TIFF per exposure group next to the main output
//! (`<stem>_exposure_<n>.tif`), must leave the main output byte-identical (default
//! off = byte-identical; the flag adds files but changes no pixels), must
//! reject DNG output, and must enforce the single-blend-plane rule for patches
//! before any render time is spent.

use std::path::Path;
use std::process::Command;

/// Two-image tutorial fixture with fabricated per-image EXIF exposure
/// triples: image 0 at 1/60 f2.8 ISO100, image 1 at 1/500 f4 ISO100 → two
/// distinct exposure levels → two blend planes (darkest first, so
/// `_exposure_1` = image 1's group and `_exposure_2` = image 0's group).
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

fn run_export(project: &Path, out: &Path, extra_args: &[&str]) -> Result<(), String> {
    let out = Command::new(env!("CARGO_BIN_EXE_panobella-cli"))
        .args(["export", "--project"])
        .arg(project)
        .args(["--out"])
        .arg(out)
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

#[test]
fn export_blend_planes_emits_two_group_planes_and_keeps_main_output_identical() {
    let tmp = tempfile::tempdir().unwrap();

    // Plain run (no flag): no plane files, main output bytes = baseline.
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out_plain = tmp.path().join("plain").join("pano.png");
    run_export(&project, &out_plain, &[]).unwrap();
    assert!(
        plane_paths(&out_plain).is_empty(),
        "default off must not emit any plane files"
    );

    // Flag run: main output byte-identical + exactly two planes.
    let project2 = write_two_exposure_project(&tmp.path().join("proj2"));
    let out_flag = tmp.path().join("flag").join("pano.png");
    run_export(&project2, &out_flag, &["--blend-planes"]).unwrap();
    assert_eq!(
        std::fs::read(&out_plain).unwrap(),
        std::fs::read(&out_flag).unwrap(),
        "--blend-planes must not change the main output bytes"
    );
    let planes = plane_paths(&out_flag);
    assert_eq!(
        planes,
        vec![
            out_flag.parent().unwrap().join("pano_exposure_1.tif"),
            out_flag.parent().unwrap().join("pano_exposure_2.tif"),
        ],
        "two exposure groups → two `<stem>_exposure_<n>.tif` planes"
    );
    for plane in &planes {
        let img = image::open(plane).unwrap().to_rgba8();
        let main = image::open(&out_flag).unwrap().to_rgba8();
        assert_eq!(
            img.dimensions(),
            main.dimensions(),
            "planes share the main render canvas"
        );
        assert!(
            img.pixels().any(|p| p.0[3] == 255),
            "plane {} must carry coverage alpha",
            plane.display()
        );
    }
}

#[test]
fn export_blend_planes_with_dng_output_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let project = write_two_exposure_project(&tmp.path().join("proj"));
    let out = tmp.path().join("pano.dng");
    let err = run_export(&project, &out, &["--format", "dng", "--blend-planes"])
        .expect_err("DNG + blend planes must be rejected");
    assert!(
        err.contains("not available for DNG output"),
        "unexpected error: {err}"
    );
    assert!(!out.exists(), "no output may be written on rejection");
}

#[test]
fn export_blend_planes_with_patches_and_two_groups_is_rejected_before_render() {
    let tmp = tempfile::tempdir().unwrap();
    let project_path = write_two_exposure_project(&tmp.path().join("proj"));
    let mut project = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    project.patches.push(panobella_core::patch::Patch::new(
        "p0".to_string(),
        "patch".to_string(),
        panobella_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
        panobella_core::patch::PatchSource::Image {
            image_id: 0,
            viewpoint_correction: false,
        },
    ));
    project.save_json(&project_path).unwrap();

    let out = tmp.path().join("pano.png");
    let err = run_export(&project_path, &out, &["--blend-planes"])
        .expect_err("patches + >1 blend plane must be rejected");
    assert!(
        err.contains("patches require a single blend plane"),
        "unexpected error: {err}"
    );
    assert!(!out.exists(), "no output may be written on rejection");
}

#[test]
fn stitch_blend_planes_flag_emits_a_single_no_exif_plane() {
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

    let out = tmp.path().join("pano.png");
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let status = Command::new(bin)
        .arg("stitch")
        .arg("-i")
        .arg(job.join("a.png"))
        .arg("-i")
        .arg(job.join("b.png"))
        .arg("--out")
        .arg(&out)
        .arg("--blend-planes")
        .status()
        .unwrap();
    assert!(status.success(), "stitch --blend-planes failed");

    // No EXIF → one "unknown" exposure level → exactly one plane.
    let planes = plane_paths(&out);
    assert_eq!(planes, vec![tmp.path().join("pano_exposure_1.tif")]);
    let plane = image::open(&planes[0]).unwrap().to_rgba8();
    let main = image::open(&out).unwrap().to_rgba8();
    assert_eq!(plane.dimensions(), main.dimensions());
    assert!(plane.pixels().any(|p| p.0[3] == 255));
}
