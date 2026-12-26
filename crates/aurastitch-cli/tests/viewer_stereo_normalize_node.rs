use std::process::Command;

#[test]
fn viewer_js_stereo_normalize_works_in_node() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let viewer_js = dir.join("assets").join("web_viewer").join("viewer.js");
    assert!(viewer_js.is_file());

    let code = r#"
import { pathToFileURL } from 'node:url';
const m = await import(pathToFileURL(process.argv[1]));
const api = m && m.AuraStitchViewer && m.AuraStitchViewer.__test;
const n = api && api.normalizeStereoConfig;
const pick = api && api.selectStereoSourceMode;
if (typeof n !== 'function' || typeof pick !== 'function') process.exit(10);

const ok1 = n({ enabled: true, layout: 'separate', left: 'a.jpg', right: 'b.jpg' });
if (!ok1 || ok1.layout !== 'separate' || ok1.left !== 'a.jpg' || ok1.right !== 'b.jpg') process.exit(11);

const ok2 = n({ enabled: true, layout: 'side-by-side', combined: 'c.jpg' });
if (!ok2 || ok2.layout !== 'sbs' || ok2.combined !== 'c.jpg') process.exit(12);

const ok3 = n({ enabled: true, layout: 'ou', left: 'l.jpg', right: 'r.jpg' });
if (!ok3 || ok3.layout !== 'ou' || ok3.left !== 'l.jpg' || ok3.right !== 'r.jpg') process.exit(15);
if (pick(ok3, false, true) !== 'separate') process.exit(16);

const bad1 = n({ enabled: true, layout: 'separate', left: 'a.jpg' });
if (bad1 !== null) process.exit(13);

const bad2 = n({ enabled: false, layout: 'separate', left: 'a.jpg', right: 'b.jpg' });
if (bad2 !== null) process.exit(14);
"#;

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(code)
        .arg(viewer_js)
        .output()
        .expect("run node stereo normalize test");

    assert!(
        out.status.success(),
        "node stereo normalize failed: status={:?}\nstdout={}\nstderr={}\n",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
