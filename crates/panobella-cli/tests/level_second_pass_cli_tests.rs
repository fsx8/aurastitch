//! CLI integration tests for `--level-second-pass` (horizon solved from line
//! constraints): the `align`/`stitch` oneshot persist path must store the
//! leveled poses when the flag is on, warn (and leave the stored solution
//! unchanged) when the constraints cannot determine a horizon, and stay
//! byte-identical to the pre-flag output when the flag is off.
//!
//! Constraint pixels are computed the way the engine's y-up pinhole
//! convention maps world points through a solved pose (mirroring
//! `crates/panobella-core/tests/level_second_pass.rs`), so the persisted
//! solution of the flag-on run can be checked against the exact leveling the
//! pass must apply.

use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const W: u32 = 256;
const H: u32 = 128;

fn write_textured_images(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    std::fs::create_dir_all(dir).unwrap();
    // Two identical textured images: alignment is trivial (identity solve),
    // deterministic across runs, and enough to exercise the persist path.
    let mut img = image::RgbaImage::new(W, H);
    for y in 0..img.height() {
        for x in 0..img.width() {
            // Spatially distinct corners survive the real geometric inlier gate.
            let v = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) >> 16) as u8;
            img.put_pixel(x, y, image::Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    let a = dir.join("a.png");
    let b = dir.join("b.png");
    img.save(&a).unwrap();
    img.save(&b).unwrap();
    (a, b)
}

fn run_align(bin: &Path, inputs: &[&Path], out: &Path, extra: &[&str]) {
    let mut cmd = Command::new(bin);
    cmd.arg("align").arg("-o").arg(out);
    for i in inputs {
        cmd.arg("-i").arg(i);
    }
    for e in extra {
        cmd.arg(e);
    }
    let output = cmd.output().expect("spawn panobella-cli");
    assert!(
        output.status.success(),
        "align command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// World -> camera frame through a stored rotation (v = R^T * world).
fn world_to_camera(r: &[[f64; 3]; 3], p: [f64; 3]) -> [f64; 3] {
    [
        r[0][0] * p[0] + r[1][0] * p[1] + r[2][0] * p[2],
        r[0][1] * p[0] + r[1][1] * p[1] + r[2][1] * p[2],
        r[0][2] * p[0] + r[1][2] * p[1] + r[2][2] * p[2],
    ]
}

// ---- Engine y-up pinhole convention (`ba::geometry::bearing_to_pixel_pinhole_yup`),
// mirrored here because the helpers are crate-private to panobella-core. ----

fn pixel_for_bearing(f: f64, b: [f64; 3]) -> [f64; 2] {
    let n = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    let (bx, by, bz) = (b[0] / n, b[1] / n, b[2] / n);
    let cx = (W as f64 - 1.0) * 0.5;
    let cy = (H as f64 - 1.0) * 0.5;
    [cx + f * (bx / bz), cy - f * (by / bz)]
}

fn bearing_for_pixel(f: f64, px: f64, py: f64) -> [f64; 3] {
    let cx = (W as f64 - 1.0) * 0.5;
    let cy = (H as f64 - 1.0) * 0.5;
    let v = [(px - cx) / f, (cy - py) / f, 1.0];
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

/// World-space y component of a camera-frame bearing under a stored rotation
/// (the horizon test: it must be 0 for leveled horizontal-line bearings).
fn world_y_of_bearing(r: &[[f64; 3]; 3], b: [f64; 3]) -> f64 {
    r[1][0] * b[0] + r[1][1] * b[1] + r[1][2] * b[2]
}

/// The flag must be fully inert by default: the written project JSON is
/// byte-identical across runs, carries no `level_second_pass` field and no
/// synthesized Optimize section.
#[test]
fn align_default_has_no_level_second_pass_and_is_byte_identical() {
    let tmp = TempDir::new().unwrap();
    let (a, b) = write_textured_images(&tmp.path().join("job"));
    let bin = Path::new(env!("CARGO_BIN_EXE_panobella-cli"));

    let p0 = tmp.path().join("p0.json");
    let p1 = tmp.path().join("p1.json");
    run_align(bin, &[&a, &b], &p0, &[]);
    run_align(bin, &[&a, &b], &p1, &[]);

    let bytes0 = std::fs::read(&p0).unwrap();
    let bytes1 = std::fs::read(&p1).unwrap();
    assert_eq!(bytes0, bytes1, "flag-off align must be deterministic");

    let text = String::from_utf8(bytes0).unwrap();
    assert!(
        !text.contains("level_second_pass"),
        "default-off project must not carry the schema field"
    );
    assert!(
        text.contains("\"optimize\": null"),
        "default-off align must not synthesize an Optimize section"
    );

    // The stored solution exists (the byte-identity above already implies it
    // is deterministic across runs; assert the shape to fail loudly if
    // persistence ever moves).
    let project = panobella_project::PanobellaProjectV1::load_json(&p0).unwrap();
    let solution = project.camera_solution.expect("persisted camera solution");
    assert_eq!(solution.poses.len(), 2);
}

/// Flag on + horizontal/vertical line constraints: the persisted camera
/// solution must be the LEVELED one — every constraint bearing lands on the
/// horizon (world y = 0) under the stored rotation, and the world rotation
/// differs from the flag-off run.
#[test]
fn align_level_second_pass_persists_leveled_solution() {
    let tmp = TempDir::new().unwrap();
    let (a, b) = write_textured_images(&tmp.path().join("job"));
    let bin = Path::new(env!("CARGO_BIN_EXE_panobella-cli"));

    // Baseline (flag off): unleveled stored solution, used to build
    // constraints against the exact poses the flag-on run will re-solve
    // (the solve is deterministic across runs).
    let p_off = tmp.path().join("off.json");
    run_align(bin, &[&a, &b], &p_off, &[]);
    let off = panobella_project::PanobellaProjectV1::load_json(&p_off).unwrap();
    let off_solution = off.camera_solution.expect("persisted camera solution");
    let pose0 = &off_solution.poses[&0];
    assert!(
        pose0.lens.is_none(),
        "align-solved pinhole poses carry lens: None (bearing convention)"
    );
    let focal = pose0.focal_length_px;
    let r0 = pose0.rotation;

    let world_to_pixel =
        |p: [f64; 3]| -> [f64; 2] { pixel_for_bearing(focal, world_to_camera(&r0, p)) };

    // One horizontal line through two world points ABOVE the horizon
    // (y = 0.25; the constraint demands they end up on y = 0) and one
    // vertical line spanning the up direction. Same fixture shape as the
    // core/pipeline synthetic harnesses.
    let h0 = world_to_pixel([0.30, 0.25, 1.0]);
    let h1 = world_to_pixel([-0.20, 0.25, 1.1]);
    let v0 = world_to_pixel([0.20, -0.50, 1.0]);
    let v1 = world_to_pixel([0.20, 0.50, 1.0]);

    let report = tmp.path().join("on_report.json");
    let p_on = tmp.path().join("on.json");
    run_align(
        bin,
        &[&a, &b],
        &p_on,
        &[
            "--level-second-pass",
            "--h-line",
            &format!("0={},{},{},{}", h0[0], h0[1], h1[0], h1[1]),
            "--v-line",
            &format!("0={},{},{},{}", v0[0], v0[1], v1[0], v1[1]),
            "--report",
            report.to_str().unwrap(),
        ],
    );

    let on = panobella_project::PanobellaProjectV1::load_json(&p_on).unwrap();
    let on_optimize = on
        .optimize
        .as_ref()
        .expect("flag creates the Optimize section");
    assert!(on_optimize.level_second_pass);
    let constraints = on
        .straighten_constraints
        .as_ref()
        .expect("constraints recorded on the project");
    assert_eq!(constraints.len(), 2);

    let on_solution = on.camera_solution.expect("persisted camera solution");
    let on_r0 = on_solution.poses[&0].rotation;
    assert_ne!(
        on_r0, r0,
        "the leveled solution's world rotation must differ from the flag-off run"
    );

    // The real leveling contract: both horizontal-line endpoint bearings are
    // on the horizon plane (world y = 0) under the STORED rotation.
    for px in [h0, h1] {
        let b = bearing_for_pixel(focal, px[0], px[1]);
        let y = world_y_of_bearing(&on_r0, b);
        assert!(
            y.abs() < 1e-6,
            "constraint bearing must be level under the stored rotation, y={y}"
        );
    }

    // The pass applied silently: no level_second_pass warning diagnostics.
    let report_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    let warnings: Vec<&str> = report_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["message"].as_str())
        .filter(|m| m.contains("level_second_pass"))
        .collect();
    assert!(
        warnings.is_empty(),
        "applied pass must not warn, got {warnings:?}"
    );
}

/// Flag on without constraints: a warning is recorded in the align report and
/// the stored solution stays exactly the flag-off solve's.
#[test]
fn align_level_second_pass_without_constraints_warns_and_keeps_solution() {
    let tmp = TempDir::new().unwrap();
    let (a, b) = write_textured_images(&tmp.path().join("job"));
    let bin = Path::new(env!("CARGO_BIN_EXE_panobella-cli"));

    let p_off = tmp.path().join("off.json");
    run_align(bin, &[&a, &b], &p_off, &[]);
    let off = panobella_project::PanobellaProjectV1::load_json(&p_off).unwrap();
    let off_solution = off.camera_solution.expect("persisted camera solution");

    let report = tmp.path().join("on_report.json");
    let p_on = tmp.path().join("on.json");
    run_align(
        bin,
        &[&a, &b],
        &p_on,
        &["--level-second-pass", "--report", report.to_str().unwrap()],
    );

    let report_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    let warnings: Vec<&str> = report_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["message"].as_str())
        .filter(|m| m.contains("level_second_pass") && m.contains("no horizontal/vertical"))
        .collect();
    assert_eq!(
        warnings.len(),
        1,
        "expected exactly the no-constraints warning, got {warnings:?}"
    );

    let on = panobella_project::PanobellaProjectV1::load_json(&p_on).unwrap();
    assert!(
        on.optimize.as_ref().is_some_and(|o| o.level_second_pass),
        "the flag persists on the project even when the pass cannot run"
    );
    let on_solution = on.camera_solution.expect("persisted camera solution");
    assert_eq!(
        on_solution.poses.len(),
        off_solution.poses.len(),
        "solution unchanged when nothing can be leveled"
    );
    for (id, pose) in &off_solution.poses {
        let on_pose = &on_solution.poses[id];
        assert_eq!(pose.rotation, on_pose.rotation, "pose {id} unchanged");
        assert_eq!(
            pose.focal_length_px.to_bits(),
            on_pose.focal_length_px.to_bits(),
            "pose {id} focal unchanged"
        );
    }
}

/// The `stitch` oneshot wires the same flag: the intermediate project carries
/// the flag and the render completes.
#[test]
fn stitch_level_second_pass_smoke() {
    let tmp = TempDir::new().unwrap();
    let (a, b) = write_textured_images(&tmp.path().join("job"));
    let out = tmp.path().join("pano.png");
    let project = tmp.path().join("pano.panobella.json");
    let bin = Path::new(env!("CARGO_BIN_EXE_panobella-cli"));

    let output = Command::new(bin)
        .arg("stitch")
        .arg("-i")
        .arg(&a)
        .arg("-i")
        .arg(&b)
        .arg("--out")
        .arg(&out)
        .arg("--project")
        .arg(&project)
        .arg("--level-second-pass")
        .output()
        .expect("spawn panobella-cli");
    assert!(
        output.status.success(),
        "stitch command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(out.exists(), "stitch output missing");

    let p = panobella_project::PanobellaProjectV1::load_json(&project).unwrap();
    assert!(p.optimize.as_ref().is_some_and(|o| o.level_second_pass));
}

#[test]
fn align_line_level_opt_in_and_no_auto_level_are_persisted() {
    let tmp = TempDir::new().unwrap();
    let (a, b) = write_textured_images(&tmp.path().join("job"));
    let bin = Path::new(env!("CARGO_BIN_EXE_panobella-cli"));
    let base_path = tmp.path().join("base.json");
    let disabled_path = tmp.path().join("disabled.json");
    run_align(bin, &[&a, &b], &base_path, &["--no-auto-level"]);
    run_align(
        bin,
        &[&a, &b],
        &disabled_path,
        &["--level-from-lines", "--no-auto-level"],
    );
    let base = panobella_project::PanobellaProjectV1::load_json(&base_path).unwrap();
    let disabled = panobella_project::PanobellaProjectV1::load_json(&disabled_path).unwrap();
    assert!(!base.metadata_placement.auto_level);
    assert!(!base.metadata_placement.level_from_lines);
    assert!(!disabled.metadata_placement.auto_level);
    assert!(disabled.metadata_placement.level_from_lines);
    let base_poses = base.camera_solution.unwrap().poses;
    let disabled_poses = disabled.camera_solution.unwrap().poses;
    for (id, pose) in base_poses {
        assert_eq!(pose.rotation, disabled_poses[&id].rotation);
    }
}
