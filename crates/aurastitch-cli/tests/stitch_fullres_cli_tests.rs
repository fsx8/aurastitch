//! End-to-end full-resolution `stitch` regression.
//!
//! Drives the real full-res OpenCV boat set (`datasets/real-boat-fullres`)
//! through the one-shot `stitch` command and asserts three things the 768px
//! fixtures cannot catch:
//!
//! 1. stitch succeeds and emits a sane panorama at full-res scale,
//! 2. the intermediate project carries a persisted camera solution whose
//!    inputs fingerprint matches the project (align and export agree),
//! 3. a follow-up export from that project REUSES the solution instead of
//!    re-solving (log contains "using persisted project camera solution").
//!
//! Point (3) is the guard rail for the historical full-res failure class: the
//! render pipeline's focal sweep used to silently evaluate every grid point
//! at the frozen lens-default focal, so export re-solved to 13.7px while
//! `align` reported 1.77px. Gated behind `AURASTITCH_RUN_DATASETS=1` because
//! a run costs ~10s.

use std::path::PathBuf;
use std::process::Command;

fn dataset_dir() -> Option<PathBuf> {
    let enabled = std::env::var("AURASTITCH_RUN_DATASETS")
        .ok()
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    if !enabled {
        return None;
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../aurastitch-tests/datasets/real-boat-fullres");
    dir.is_dir().then_some(dir)
}

#[test]
fn stitch_fullres_boat_persists_and_reuses_camera_solution() {
    let Some(dataset) = dataset_dir() else {
        // Same env gate as the dataset suites: AURASTITCH_RUN_DATASETS=1.
        return;
    };

    let tmp = tempfile::TempDir::new().unwrap();
    let out = tmp.path().join("pano.png");
    let project = tmp.path().join("pano.aurastitch.json");
    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");

    let inputs: Vec<PathBuf> = (1..=6)
        .map(|i| dataset.join(format!("boat{i}.jpg")))
        .collect();
    let mut cmd = Command::new(bin);
    cmd.arg("stitch").arg("--out").arg(&out);
    for p in &inputs {
        cmd.arg("-i").arg(p);
    }
    let stitch = cmd.output().expect("failed to spawn aurastitch-cli stitch");
    assert!(
        stitch.status.success(),
        "full-res stitch failed: {}",
        String::from_utf8_lossy(&stitch.stderr)
    );

    // Sane panorama at full-res scale (the known-good crop is 3440x838; keep
    // the assertion dimension-range so framing improvements don't break it).
    let rendered = image::open(&out).expect("stitch output missing");
    assert!(
        rendered.width() >= 2000 && rendered.height() >= 400,
        "unexpected full-res panorama size {}x{}",
        rendered.width(),
        rendered.height()
    );

    // The intermediate project persists the alignment solution, and its
    // inputs fingerprint matches the saved project (align == export inputs).
    let proj = aurastitch_project::AuraProjectV1::load_json(&project)
        .expect("intermediate project missing");
    let solution = proj
        .camera_solution
        .as_ref()
        .expect("align must persist a camera solution");
    // Version 2 stores y-up poses. Export rejects the old coordinate frame.
    assert_eq!(solution.version, 2);
    assert_eq!(solution.poses.len(), proj.images.len());
    assert!(
        solution.mean_reprojection_error_px < 5.0,
        "full-res align reprojection regressed: {}px",
        solution.mean_reprojection_error_px
    );
    let current_hash = aurastitch_project::camera_solution_inputs_hash(&proj);
    assert_eq!(
        current_hash, solution.inputs_hash,
        "persisted solution fingerprint must match the saved project"
    );

    // A follow-up export from the project must REUSE the solution (no
    // re-solve), which is what keeps export consistent with align.
    let export_out = tmp.path().join("export.png");
    let export = Command::new(bin)
        .env("RUST_LOG", "aurastitch_pipeline=info")
        .arg("export")
        .arg("--project")
        .arg(&project)
        .arg("--out")
        .arg(&export_out)
        .output()
        .expect("failed to spawn aurastitch-cli export");
    assert!(
        export.status.success(),
        "export failed: {}",
        String::from_utf8_lossy(&export.stderr)
    );
    let stderr = String::from_utf8_lossy(&export.stderr);
    assert!(
        stderr.contains("using persisted project camera solution"),
        "export must reuse the persisted camera solution; stderr was:\n{stderr}"
    );
    assert!(
        !stderr.contains("compute_bundle_adjust ("),
        "export must not re-run bundle adjustment; stderr was:\n{stderr}"
    );
    assert!(export_out.is_file(), "exported panorama missing");
}
