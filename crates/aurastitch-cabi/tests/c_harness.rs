use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // crates/aurastitch-cabi -> crates -> workspace root
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap()
        .to_path_buf()
}

fn dylib_path(root: &Path) -> PathBuf {
    let base = root.join("target").join("debug");
    if cfg!(target_os = "windows") {
        base.join("aurastitch_cabi.dll")
    } else if cfg!(target_os = "macos") {
        base.join("libaurastitch_cabi.dylib")
    } else {
        base.join("libaurastitch_cabi.so")
    }
}

/// A path as it can stand in a C string: Windows accepts forward slashes, and
/// backslashes would start escape sequences.
fn c_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[test]
fn c_harness_builds_and_runs() {
    let root = workspace_root();

    // Build the ABI library (cdylib).
    let st = Command::new("cargo")
        .current_dir(&root)
        .args(["build", "-p", "aurastitch-cabi"])
        .status()
        .expect("run cargo build");
    assert!(st.success());

    let lib = dylib_path(&root);
    assert!(lib.exists(), "missing dylib at {}", lib.display());

    let header = root.join("crates/aurastitch-cabi/include/aurastitch.h");
    assert!(header.exists());

    let fixture_dir = root.join("crates/aurastitch-tests/datasets/rig-preview-2x2");
    let project_path = fixture_dir.join("project.json");
    assert!(project_path.exists());

    let td = tempfile::tempdir().unwrap();
    let out_dir = td.path().join("out");
    let cache_dir = td.path().join("cache");
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::create_dir_all(&cache_dir).unwrap();

    let harness_c = td.path().join("harness.c");
    std::fs::write(
        &harness_c,
        format!(
            r#"#include "aurastitch.h"
            #include <stdio.h>
            #include <stdlib.h>

            static void die(as_status_t st) {{
              as_string_t msg = {{0}};
              as_last_error_message(&msg);
              fprintf(stderr, "status=%d err=%.*s\n", (int)st, (int)msg.len, msg.ptr ? msg.ptr : "");
              as_string_free(msg);
              exit(2);
            }}

            int main(void) {{
              as_version_t v = as_abi_version();
              if (v.major != 1) {{ fprintf(stderr, "unexpected abi major %u\n", v.major); return 3; }}

              as_project_t* proj = NULL;
              as_status_t st = as_project_open("{proj}", &proj);
              if (st != AS_STATUS_OK || !proj) die(st);

              as_string_t align_json = {{0}};
              st = as_align(proj, "{cache}", 0, &align_json);
              if (st != AS_STATUS_OK) die(st);
              if (align_json.len == 0) {{ fprintf(stderr, "empty align json\n"); return 4; }}
              as_string_free(align_json);

              as_string_t report_json = {{0}};
              st = as_render(proj, "{out}", "{cache}", 0, &report_json);
              if (st != AS_STATUS_OK) die(st);
              if (report_json.len == 0) {{ fprintf(stderr, "empty report json\n"); return 5; }}
              as_string_free(report_json);

              as_project_free(proj);
              return 0;
            }}
            "#,
            proj = c_path(&project_path),
            out = c_path(&out_dir),
            cache = c_path(&cache_dir),
        ),
    )
    .unwrap();

    let exe = td.path().join("harness");
    let lib_dir = lib.parent().unwrap();

    // Compile C harness and link against the dylib.
    let mut cc = Command::new("cc");
    cc.current_dir(td.path())
        .arg("-std=c99")
        .arg(harness_c.as_os_str())
        .arg("-I")
        .arg(header.parent().unwrap())
        .arg("-L")
        .arg(lib_dir)
        .arg("-laurastitch_cabi")
        .arg("-o")
        .arg(&exe);
    if !cfg!(target_os = "windows") {
        cc.arg("-Wl,-rpath").arg(lib_dir).arg("-Wl,-rpath,$ORIGIN");
    }
    let st = cc.status().expect("compile harness");
    assert!(st.success());

    let mut harness = Command::new(&exe);
    if cfg!(target_os = "windows") {
        // Windows finds DLLs through PATH; there is no rpath.
        let mut path = std::ffi::OsString::from(lib_dir);
        path.push(";");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        harness.env("PATH", path);
    }
    let st = harness.status().expect("run harness");
    assert!(st.success());
}
