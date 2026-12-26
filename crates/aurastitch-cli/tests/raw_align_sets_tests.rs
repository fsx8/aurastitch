//! Local real-photo gate: every phone-DNG set of the corpus must
//! align. The captures are too large to commit, so the test is `#[ignore]`d.
//!
//! ```text
//! AURASTITCH_RAW_ALIGN_SETS=<scorecard dir> \
//!   cargo test -p aurastitch-cli --release --test raw_align_sets_tests -- --ignored --nocapture
//! ```
//!
//! The directory holds one folder per set with a `project.aurastitch.json`;
//! sets without DNG sources are skipped. Sources are only read.

use std::path::PathBuf;
use std::process::Command;

#[test]
#[ignore = "needs AURASTITCH_RAW_ALIGN_SETS (private captures)"]
fn every_dng_set_aligns() {
    let root = PathBuf::from(
        std::env::var_os("AURASTITCH_RAW_ALIGN_SETS").expect("set AURASTITCH_RAW_ALIGN_SETS"),
    );
    let mut sets: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|dir| dir.join("project.aurastitch.json").is_file())
        .collect();
    sets.sort();

    let out = tempfile::tempdir().unwrap();
    let (mut checked, mut failed) = (0, Vec::new());
    for set in sets {
        let text = std::fs::read(set.join("project.aurastitch.json")).unwrap();
        let project: serde_json::Value = serde_json::from_slice(&text).unwrap();
        let sources: Vec<PathBuf> = project["images"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|image| image["enabled"] != false)
            .map(|image| set.join(image["image"]["path"].as_str().unwrap()))
            .collect();
        if !sources.iter().all(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dng"))
        }) {
            continue;
        }
        let name = set.file_name().unwrap().to_string_lossy().into_owned();
        let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
            .args(["align", "--level-from-lines", "-i"])
            .args(&sources)
            .arg("-o")
            .arg(out.path().join(format!("{name}.json")))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        println!("{name}: {status}");
        checked += 1;
        if !status.success() {
            failed.push(name);
        }
    }
    assert!(checked > 0, "no DNG sets under {}", root.display());
    assert!(failed.is_empty(), "sets that did not align: {failed:?}");
}
