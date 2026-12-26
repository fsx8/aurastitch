use std::{path::PathBuf, process::Command};

fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap()
        .to_path_buf()
}

/// The extension module of this very build: Cargo writes it next to the test
/// binary because the tests depend on the crate, so no second build is needed.
fn ext_path() -> PathBuf {
    let name = if cfg!(target_os = "windows") {
        "aurastitch_py.dll"
    } else if cfg!(target_os = "macos") {
        "libaurastitch_py.dylib"
    } else {
        "libaurastitch_py.so"
    };
    let ext = std::env::current_exe().unwrap().with_file_name(name);
    assert!(ext.exists(), "missing extension at {}", ext.display());
    ext
}

fn python_loader_prelude() -> &'static str {
    r#"
import importlib.machinery, importlib.util, json, os

ext = os.environ['AURASTITCH_PY_EXT']
loader = importlib.machinery.ExtensionFileLoader('aurastitch_py', ext)
spec = importlib.util.spec_from_loader('aurastitch_py', loader)
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
"#
}

#[test]
fn python_binding_matches_cli_headless_for_fixture() {
    let root = workspace_root();

    let ext = ext_path();

    let fixture_dir = root.join("crates/aurastitch-tests/datasets/rig-preview-2x2");
    let project_path = fixture_dir.join("project.json");
    assert!(project_path.exists());

    let td = tempfile::tempdir().unwrap();
    let out_py = td.path().join("out_py");
    let cache_py = td.path().join("cache_py");
    let out_cli = td.path().join("out_cli");
    let cache_cli = td.path().join("cache_cli");
    std::fs::create_dir_all(&out_py).unwrap();
    std::fs::create_dir_all(&cache_py).unwrap();
    std::fs::create_dir_all(&out_cli).unwrap();
    std::fs::create_dir_all(&cache_cli).unwrap();

    let py_code = r#"
import importlib.machinery, importlib.util, json, os

ext = os.environ['AURASTITCH_PY_EXT']
spec = importlib.util.spec_from_file_location('aurastitch_py', ext)
if spec is None or spec.loader is None:
    loader = importlib.machinery.ExtensionFileLoader('aurastitch_py', ext)
    spec = importlib.util.spec_from_loader('aurastitch_py', loader)
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

p = m.open_project(os.environ['AURASTITCH_PROJECT'])
# Match the CLI headless invocation exactly: tile/checkpoint/BA backend must
# agree, or the rendered pixels legitimately differ.
rep_json = p.render(os.environ['AURASTITCH_OUT_DIR'], os.environ['AURASTITCH_CACHE_DIR'], False, None, None, 64, 4, 'noop')
rep = json.loads(rep_json)
print(rep.get('output_sha256') or '')
"#;

    let out = Command::new("python3")
        .current_dir(&root)
        .arg("-c")
        .arg(py_code)
        .env("AURASTITCH_PY_EXT", ext.to_string_lossy().to_string())
        .env(
            "AURASTITCH_PROJECT",
            project_path.to_string_lossy().to_string(),
        )
        .env("AURASTITCH_OUT_DIR", out_py.to_string_lossy().to_string())
        .env(
            "AURASTITCH_CACHE_DIR",
            cache_py.to_string_lossy().to_string(),
        )
        .output()
        .expect("run python");
    assert!(
        out.status.success(),
        "python stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sha_py = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!sha_py.is_empty());

    // Compare against the CLI's headless runner (engine mode). A caller that has
    // just built the CLI can name it; otherwise Cargo builds it here.
    let mut cli = match std::env::var_os("AURASTITCH_CLI_BIN") {
        Some(bin) => Command::new(bin),
        None => {
            let mut cargo = Command::new("cargo");
            cargo.args(["run", "-p", "aurastitch-cli", "--quiet", "--"]);
            cargo
        }
    };
    let out2 = cli
        .current_dir(&root)
        .args([
            "headless",
            "--project",
            project_path.to_string_lossy().as_ref(),
            "--out-dir",
            out_cli.to_string_lossy().as_ref(),
            "--cache-dir",
            cache_cli.to_string_lossy().as_ref(),
            "--checkpoint-every-tiles",
            "4",
            "--tile-size",
            "64",
            "--ba-backend",
            "noop",
            "--format",
            "png",
            "--support-bundle-on-fail=false",
        ])
        .output()
        .expect("run cli headless");
    assert!(
        out2.status.success(),
        "cli stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let cli_json = String::from_utf8_lossy(&out2.stdout);
    let v: serde_json::Value = serde_json::from_str(&cli_json).expect("parse cli json");
    let sha_cli = v
        .get("output_sha256")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    assert!(!sha_cli.is_empty());

    assert_eq!(sha_py, sha_cli);
}

/// Acceptance for the Python progress/cancel surface: the progress callback
/// receives stage events, and a cancelled render raises a
/// KeyboardInterrupt-class error (mirrors the SDK-level Rust test with the
/// actual Python-facing API).
#[test]
fn python_render_reports_progress_and_cancelled_raises_keyboard_interrupt() {
    let root = workspace_root();
    let ext = ext_path();

    let fixture_dir = root.join("crates/aurastitch-tests/datasets/rig-preview-2x2");
    let project_path = fixture_dir.join("project.json");
    assert!(project_path.exists());

    let td = tempfile::tempdir().unwrap();
    let py_code = format!(
        r#"
{prelude}
p = m.open_project(os.environ['AURASTITCH_PROJECT'])

events = []
def on_progress(event):
    assert 'stage' in event and 'progress' in event
    events.append((event['stage'], event['progress']))

rep = json.loads(p.render(
    os.environ['AURASTITCH_OUT_DIR'],
    os.environ['AURASTITCH_CACHE_DIR'],
    False,
    on_progress=on_progress,
))
assert events, 'expected at least one progress event'
assert rep.get('output_sha256'), 'render should have completed'
print('PROGRESS_OK', len(events), events[0][0])

handle = m.PyCancelHandle()
assert handle.cancelled is False
handle.cancelled = True
assert handle.cancelled is True
try:
    p.render(
        os.environ['AURASTITCH_OUT_DIR'] + '_cancelled',
        os.environ['AURASTITCH_CACHE_DIR'] + '_cancelled',
        False,
        cancel=handle,
    )
except KeyboardInterrupt as e:
    print('CANCEL_OK', str(e)[:120])
else:
    raise AssertionError('expected KeyboardInterrupt for a pre-cancelled render')
"#,
        prelude = python_loader_prelude()
    );

    let out = Command::new("python3")
        .current_dir(&root)
        .arg("-c")
        .arg(&py_code)
        .env("AURASTITCH_PY_EXT", ext.to_string_lossy().to_string())
        .env(
            "AURASTITCH_PROJECT",
            project_path.to_string_lossy().to_string(),
        )
        .env(
            "AURASTITCH_OUT_DIR",
            td.path().join("out").to_string_lossy().to_string(),
        )
        .env(
            "AURASTITCH_CACHE_DIR",
            td.path().join("cache").to_string_lossy().to_string(),
        )
        .output()
        .expect("run python");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "python stderr={} stdout={}",
        String::from_utf8_lossy(&out.stderr),
        stdout
    );
    assert!(stdout.contains("PROGRESS_OK"), "stdout={stdout}");
    assert!(stdout.contains("CANCEL_OK"), "stdout={stdout}");
}
