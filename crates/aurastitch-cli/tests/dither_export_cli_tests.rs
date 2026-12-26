//! End-to-end 8-bit output dithering.
//!
//! Exports the tiny tutorial fixture through the real CLI: `--dither` runs
//! must be byte-identical across runs, must differ from the default Off run,
//! and the project-schema field (`output.dither`) must produce the same
//! pixels as the equivalent CLI flag. Off stays byte-identical across runs
//! and only ever nudges pixels by tiny amounts (dither never shifts levels).

use std::path::Path;
use std::process::Command;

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

fn decode(path: &Path) -> image::RgbaImage {
    image::open(path).unwrap().to_rgba8()
}

#[test]
fn dither_export_is_deterministic_differs_from_off_and_matches_project_field() {
    let dir = tempfile::tempdir().unwrap();
    let written = aurastitch_project::samples::write_sample_project(
        aurastitch_project::samples::SampleProjectKind::TutorialTiny,
        &dir.path().join("proj"),
    )
    .unwrap();

    let out_off = dir.path().join("off.png");
    let out_flag_a = dir.path().join("flag_a.png");
    let out_flag_b = dir.path().join("flag_b.png");
    let out_field = dir.path().join("field.png");

    run_export(&written.project_path, &out_off, &[]).unwrap();
    run_export(&written.project_path, &out_flag_a, &["--dither", "ordered"]).unwrap();
    run_export(&written.project_path, &out_flag_b, &["--dither", "ordered"]).unwrap();

    // Determinism: identical runs, identical bytes (PNG encode is lossless).
    assert_eq!(
        std::fs::read(&out_flag_a).unwrap(),
        std::fs::read(&out_flag_b).unwrap(),
        "--dither ordered must be byte-identical across runs"
    );
    assert_eq!(
        std::fs::read(&out_off).unwrap(),
        {
            let again = dir.path().join("off_again.png");
            run_export(&written.project_path, &again, &[]).unwrap();
            std::fs::read(&again).unwrap()
        },
        "default Off export must be byte-identical across runs"
    );

    // Dither on must differ from Off where coverage exists, but only by a
    // nudge (ordered dither stays within ±1 of the historical rounding).
    let off = decode(&out_off);
    let dithered = decode(&out_flag_a);
    assert_eq!(off.dimensions(), dithered.dimensions());
    let mut differing = 0usize;
    let mut max_diff = 0u8;
    for (pa, pb) in dithered.as_raw().iter().zip(off.as_raw().iter()) {
        let d = pa.abs_diff(*pb);
        if d > 0 {
            differing += 1;
        }
        max_diff = max_diff.max(d);
    }
    assert!(
        differing > 100,
        "dithered export should differ from Off in many pixels, got {differing}"
    );
    assert!(
        max_diff <= 1,
        "ordered dither deviated by {max_diff} (expected <= 1)"
    );

    // The project-schema field (`output.dither = "ordered"`) must reach the
    // renderer and produce the same result as the equivalent CLI flag.
    let mut project_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&written.project_path).unwrap()).unwrap();
    project_json["output"]["dither"] = serde_json::Value::String("ordered".into());
    std::fs::write(
        &written.project_path,
        serde_json::to_string_pretty(&project_json).unwrap(),
    )
    .unwrap();
    run_export(&written.project_path, &out_field, &[]).unwrap();
    assert_eq!(
        decode(&out_field).as_raw(),
        dithered.as_raw(),
        "project output.dither must match --dither ordered"
    );
}

#[test]
fn dither_flag_rejects_unknown_values() {
    let dir = tempfile::tempdir().unwrap();
    let written = aurastitch_project::samples::write_sample_project(
        aurastitch_project::samples::SampleProjectKind::TutorialTiny,
        &dir.path().join("proj"),
    )
    .unwrap();
    let err = run_export(
        &written.project_path,
        &dir.path().join("x.png"),
        &["--dither", "rar"],
    )
    .unwrap_err();
    assert!(
        err.contains("unsupported --dither"),
        "unexpected error: {err}"
    );
}
