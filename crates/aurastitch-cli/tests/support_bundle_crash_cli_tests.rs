//! `support-bundle` includes local crash-report context (newest 5)
//! when present under the user config dir. Subprocess runs with
//! `AURASTITCH_CONFIG_DIR` pointed at a seeded tempdir keep this deterministic.

use std::io::Read as _;
use std::process::Command;

use tempfile::tempdir;

#[test]
fn support_bundle_includes_crash_context_when_present() {
    let tmp = tempdir().expect("tempdir");
    let config_dir = tmp.path().join("config");
    // Seed two crash records via the same primitives the desktop panic hook
    // uses; the bundle builder must pick them up unchanged.
    for i in 0..2u64 {
        std::thread::sleep(std::time::Duration::from_millis(2));
        let payload = Box::new(format!("bundle-crash {i}")) as Box<dyn std::any::Any + Send>;
        aurastitch_diagnostics::crash::write_crash_report(
            &config_dir,
            "0.1.0",
            None,
            &*payload,
            None,
        )
        .expect("seed crash report");
    }

    let proj_dir = tmp.path().join("proj");
    let written = aurastitch_project::samples::write_sample_project(
        aurastitch_project::samples::SampleProjectKind::TutorialTiny,
        &proj_dir,
    )
    .expect("sample project");
    let zip_path = tmp.path().join("support_bundle.zip");

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let out = Command::new(bin)
        .arg("support-bundle")
        .arg("--project")
        .arg(&written.project_path)
        .arg("--out")
        .arg(&zip_path)
        .arg("--cache-dir")
        .arg(tmp.path().join("cache"))
        .env("AURASTITCH_CONFIG_DIR", &config_dir)
        .output()
        .expect("run aurastitch-cli support-bundle");
    assert!(
        out.status.success(),
        "status={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );

    let file = std::fs::File::open(&zip_path).expect("open bundle zip");
    let mut zip = zip::ZipArchive::new(file).expect("read bundle zip");
    let crash_names: Vec<String> = (0..zip.len())
        .filter_map(|i| {
            zip.by_index(i)
                .ok()
                .and_then(|f| f.name().ok().map(|n| n.to_string()))
        })
        .filter(|name| name.starts_with("crashes/"))
        .collect();
    assert_eq!(crash_names.len(), 2, "crash entries: {crash_names:?}");

    let mut record = String::new();
    zip.by_name(&crash_names[0])
        .expect("open crash entry")
        .read_to_string(&mut record)
        .expect("read crash entry");
    assert!(record.contains("aurastitch.crash.v1"));
    assert!(record.contains("bundle-crash"));
}
