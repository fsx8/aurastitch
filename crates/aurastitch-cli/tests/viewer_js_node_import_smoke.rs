use std::process::Command;

#[test]
fn viewer_js_can_be_imported_in_node_and_exports_versioned_api() {
    // This is a CI-friendly smoke check for the versioned embed API.
    // The viewer runtime is browser-first, but importing the module in Node should not throw.

    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let viewer_js = dir.join("assets").join("web_viewer").join("viewer.js");
    assert!(
        viewer_js.is_file(),
        "missing viewer.js at {}",
        viewer_js.display()
    );

    let code = r#"
import { pathToFileURL } from 'node:url';
const m = await import(pathToFileURL(process.argv[1]));
if (!m || !m.AuraStitchViewer) process.exit(2);
if (m.AuraStitchViewer.API_VERSION !== 1) process.exit(3);
if (typeof m.AuraStitchViewer.create !== 'function') process.exit(4);
"#;

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(code)
        .arg(viewer_js)
        .output()
        .expect("run node import smoke");

    assert!(
        out.status.success(),
        "node import smoke failed: status={:?}\nstdout={}\nstderr={}\n",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
