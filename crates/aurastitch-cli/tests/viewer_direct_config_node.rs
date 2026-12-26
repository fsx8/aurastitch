use std::process::Command;

#[test]
fn viewer_js_normalizes_and_uses_direct_scene_config_metadata_defaults() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let viewer_js = dir.join("assets").join("web_viewer").join("viewer.js");
    assert!(viewer_js.is_file());

    let code = r#"
import { pathToFileURL } from 'node:url';
const m = await import(pathToFileURL(process.argv[1]));
const api = m && m.AuraStitchViewer && m.AuraStitchViewer.__test;
if (!api || typeof api.normalizeSceneConfig !== 'function' || typeof api.resolveInitialView !== 'function') process.exit(10);

const cfg = api.normalizeSceneConfig({
  version: 2,
  mode: 'equirect',
  width: 8000,
  height: 4000,
  deep_zoom_manifest: 'assets/deepzoom/manifest.json',
  assets: {},
  metadata: { heading_deg: 42 },
  scene: { id: 'scene', title: 'Big pano' },
});

if (!cfg || cfg.deep_zoom_manifest !== 'assets/deepzoom/manifest.json') process.exit(11);
const init = api.resolveInitialView(null, cfg, null);
if (!init || init.yaw_deg !== 42 || init.fov_deg !== 75) process.exit(12);
"#;

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(code)
        .arg(viewer_js)
        .output()
        .expect("run node direct config smoke");

    assert!(
        out.status.success(),
        "node direct config smoke failed: status={:?}\nstdout={}\nstderr={}\n",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
