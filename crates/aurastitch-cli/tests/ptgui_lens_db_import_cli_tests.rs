//! CLI integration tests for `lens-db import-ptgui`: read-only importer
//! semantics — dry-run default, explicit `--confirm` append, idempotent
//! re-import, unmapped projections skipped. Synthetic `.ptglensdb` documents
//! only; no contents of a real PTGui database are committed.

use std::io::Write as _;
use std::process::Command;

/// Synthetic PTGui lens-database document (schema shape per
/// `aurastitch-project::ptgui_lens_db`; values invented here).
fn sample_ptgui_db() -> String {
    r#"{
        "contenttype": "com.ptgui.lensdatabase",
        "software": "PTGui 12.22",
        "fileversion": 2,
        "compatibleversion": 1,
        "compatibleapplication": "PTGui 11",
        "lensdb_v1": {
            "lenses": [
                {
                    "name": "12 mm Rectilinear",
                    "lens": {
                        "projection": "rectilinear",
                        "focallength": 12.0,
                        "a": 0, "b": 0, "c": 0,
                        "sensordiagonal": 43.26661530556787,
                        "mirrored": false
                    },
                    "exifassociations": [
                        {
                            "lensid": {"make": null, "lensid": null,
                                       "lensmodel": "LUMIX G VARIO 12-32/F3.5-5.6",
                                       "atfocallength": 12.0,
                                       "focallengthrange": null,
                                       "minimumaperturerange": null},
                            "cameramodel": "DMC-G81",
                            "focallength": 12.0
                        }
                    ]
                },
                {
                    "name": "Drum Oddity",
                    "lens": {
                        "projection": "drumfisheye",
                        "focallength": 10.0,
                        "a": 0, "b": 0, "c": 0,
                        "sensordiagonal": 43.26661530556787,
                        "mirrored": false
                    },
                    "exifassociations": []
                }
            ],
            "sensorsizes": [
                {"make": "samsung", "model": "SM-S911B", "sensordiagonal": 5.684},
                {"make": "samsung", "model": "", "sensordiagonal": 6.0}
            ]
        }
    }"#
    .to_string()
}

fn write_input(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    let mut f = std::fs::File::create(&path).unwrap();
    f.write_all(sample_ptgui_db().as_bytes()).unwrap();
    path
}

struct Run {
    stdout: serde_json::Value,
}

fn run_import(config_dir: &std::path::Path, input: &std::path::Path, confirm: bool) -> Run {
    let output = {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"));
        cmd.arg("lens-db")
            .arg("import-ptgui")
            .arg("--input")
            .arg(input)
            .env("AURASTITCH_CONFIG_DIR", config_dir);
        if confirm {
            cmd.arg("--confirm");
        }
        cmd.output().expect("run aurastitch-cli")
    };
    assert!(
        output.status.success(),
        "import-ptgui failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Run {
        stdout: serde_json::from_slice(&output.stdout).expect("stdout is the report JSON"),
    }
}

fn global_db(config_dir: &std::path::Path) -> aurastitch_project::LensDatabaseV1 {
    let path = config_dir.join("lens_db.json");
    assert!(
        path.is_file(),
        "global lens DB should exist at {}",
        path.display()
    );
    aurastitch_project::LensDatabaseV1::load_json(&path).unwrap()
}

#[test]
fn dry_run_reports_without_appending() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let input = write_input(tmp.path(), "sample.ptglensdb");

    let run = run_import(&config_dir, &input, false);
    assert_eq!(run.stdout["confirmed"], false);
    // One entry maps (the drum-fisheye one is skipped with a reason).
    assert_eq!(run.stdout["imported"], 1);
    assert_eq!(
        run.stdout["appended"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>(),
        // Report lists would-be appends even in dry-run; the DB is unchanged.
        vec!["ptgui-12-mm-rectilinear"]
    );
    assert_eq!(run.stdout["skipped"][0]["lens_name"], "Drum Oddity");
    assert_eq!(run.stdout["sensor_sizes_seen"], 2);
    // Sensor mapping is reported for the dry run too; the camera DB gains
    // nothing (the seeded factory entries are the only content).
    assert_eq!(
        run.stdout["sensor_sizes_appended"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>(),
        vec!["ptgui-samsung-sm-s911b"]
    );

    let db = global_db(&config_dir);
    assert!(
        db.entries.is_empty(),
        "dry run must not append: {:?}",
        db.entries
    );
    let camera_db =
        aurastitch_project::CameraSensorDbV1::load_json(&config_dir.join("camera_sensor_db.json"))
            .unwrap();
    assert!(
        camera_db
            .entries
            .iter()
            .all(|e| !e.stable_id.starts_with("ptgui-")),
        "dry run must not append sensor entries: {:?}",
        camera_db.entries
    );
}

#[test]
fn confirm_appends_then_reimport_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let input = write_input(tmp.path(), "sample.ptglensdb");

    let run = run_import(&config_dir, &input, true);
    assert_eq!(run.stdout["confirmed"], true);
    assert_eq!(
        run.stdout["appended"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>(),
        vec!["ptgui-12-mm-rectilinear"]
    );

    let db = global_db(&config_dir);
    assert_eq!(db.entries.len(), 1);
    let entry = &db.entries[0];
    assert_eq!(entry.stable_id, "ptgui-12-mm-rectilinear");
    assert_eq!(entry.camera_model, "DMC-G81");
    // 12mm on the nominal full-frame 3:2 sensor at 3000x2000.
    let variant = &entry.variants[0];
    assert_eq!(variant.image_size, Some((3000, 2000)));
    assert!((variant.params.fx - 1000.0).abs() < 1e-9);

    let rerun = run_import(&config_dir, &input, true);
    assert_eq!(
        rerun.stdout["already_present"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>(),
        vec!["ptgui-12-mm-rectilinear"]
    );
    assert_eq!(
        rerun.stdout["appended"]
            .as_array()
            .expect("no appends on re-import")
            .len(),
        0
    );
    assert_eq!(
        rerun.stdout["sensor_sizes_already_present"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>(),
        vec!["ptgui-samsung-sm-s911b"]
    );
    assert_eq!(global_db(&config_dir).entries.len(), 1);
    let camera_db =
        aurastitch_project::CameraSensorDbV1::load_json(&config_dir.join("camera_sensor_db.json"))
            .unwrap();
    assert_eq!(
        camera_db
            .entries
            .iter()
            .filter(|e| e.stable_id == "ptgui-samsung-sm-s911b")
            .count(),
        1
    );
}

#[test]
fn malformed_and_wrong_contenttype_inputs_fail_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();

    let bad_json = tmp.path().join("bad.json");
    std::fs::write(&bad_json, b"not json").unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("lens-db")
        .arg("import-ptgui")
        .arg("--input")
        .arg(&bad_json)
        .env("AURASTITCH_CONFIG_DIR", &config_dir)
        .status()
        .unwrap();
    assert!(!status.success());

    let wrong_type = tmp.path().join("wrong.json");
    std::fs::write(
        &wrong_type,
        sample_ptgui_db().replace("com.ptgui.lensdatabase", "com.ptgui.project"),
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("lens-db")
        .arg("import-ptgui")
        .arg("--input")
        .arg(&wrong_type)
        .env("AURASTITCH_CONFIG_DIR", &config_dir)
        .status()
        .unwrap();
    assert!(!status.success());
    assert!(
        !config_dir.join("lens_db.json").exists(),
        "failed imports must not create or modify the global DB"
    );
}

#[test]
fn missing_input_file_fails_with_clear_error() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let output = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("lens-db")
        .arg("import-ptgui")
        .arg("--input")
        .arg(tmp.path().join("does-not-exist.ptglensdb"))
        .env("AURASTITCH_CONFIG_DIR", &config_dir)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("does-not-exist"),
        "error should name the missing file"
    );
}
