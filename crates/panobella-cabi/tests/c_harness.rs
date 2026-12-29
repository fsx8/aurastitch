use std::{path::PathBuf, process::Command};

fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // crates/panobella-cabi -> crates -> workspace root
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap()
        .to_path_buf()
}

/// The C library of this very build: the tests depend on the crate, so Cargo
/// has built it and no second build is needed. It lies in one of the crate's
/// build directories, `panobella-cabi/<hash>/out`, beside the test's own.
fn dylib_path() -> PathBuf {
    let name = if cfg!(target_os = "windows") {
        "panobella_cabi.dll"
    } else if cfg!(target_os = "macos") {
        "libpanobella_cabi.dylib"
    } else {
        "libpanobella_cabi.so"
    };
    let exe = std::env::current_exe().unwrap();
    let crate_dir = exe.ancestors().nth(3).unwrap();
    // Several hashes can hold one after changes of features: take the newest.
    std::fs::read_dir(crate_dir)
        .unwrap()
        .filter_map(|entry| {
            let lib = entry.ok()?.path().join("out").join(name);
            Some((lib.metadata().ok()?.modified().ok()?, lib))
        })
        .max()
        .unwrap_or_else(|| panic!("missing {name} under {}", crate_dir.display()))
        .1
}

/// A path as it can stand in a C string: Windows accepts forward slashes, and
/// backslashes would start escape sequences.
fn c_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[test]
fn c_harness_builds_and_runs() {
    let root = workspace_root();

    let lib = dylib_path();

    let header = root.join("crates/panobella-cabi/include/panobella.h");
    assert!(header.exists());

    let fixture_dir = root.join("crates/panobella-tests/datasets/rig-preview-2x2");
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
            r#"#include "panobella.h"
            #include <stdio.h>
            #include <stdlib.h>

            static void die(as_status_t st) {{
              as_string_t msg = {{0}};
              as_last_error_message(&msg);
              fprintf(stderr, "status=%d err=%.*s\n", (int)st, (int)msg.len, msg.ptr ? msg.ptr : "");
              as_string_free(msg);
              exit(2);
            }}

            static void expect_invalid(const char* what, as_status_t st) {{
              as_string_t msg = {{0}};
              as_last_error_message(&msg);
              if (st != AS_STATUS_INVALID_ARGUMENT || msg.len == 0) {{
                fprintf(stderr, "%s: status=%d, message of %d bytes\n", what, (int)st, (int)msg.len);
                exit(8);
              }}
              as_string_free(msg);
            }}

            int main(void) {{
              as_version_t v = as_abi_version();
              if (v.major != 1) {{ fprintf(stderr, "unexpected abi major %u\n", v.major); return 3; }}

              /* Bad arguments are reported, with a message, and touch nothing. */
              as_project_t* none = NULL;
              as_string_t unused = {{0}};
              expect_invalid("open null path", as_project_open(NULL, &none));
              expect_invalid("open path that is not UTF-8", as_project_open("\xff\xfe", &none));
              expect_invalid("open without out", as_project_open("{proj}", NULL));
              expect_invalid("create without images", as_project_create_from_images("x.json", NULL, 2, &none));
              const char* paths[2] = {{ "a.png", NULL }};
              expect_invalid("create null image", as_project_create_from_images("x.json", paths, 2, &none));
              expect_invalid("align null project", as_align(NULL, "{cache}", 0, &unused));
              expect_invalid("render null project", as_render(NULL, "{out}", "{cache}", 0, &unused));
              expect_invalid("export null format", as_export_from_tiles_rgb16("{out}", "x.png", NULL, NULL, &unused));
              if (as_project_open("{out}/missing.json", &none) != AS_STATUS_IO) {{
                fprintf(stderr, "a missing project is an IO error\n");
                return 6;
              }}
              if (none || unused.ptr) {{ fprintf(stderr, "a failed call wrote its output\n"); return 7; }}
              as_error_clear();
              as_project_free(NULL);
              as_string_free(unused);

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

              expect_invalid("align without cache dir", as_align(proj, NULL, 0, &unused));
              expect_invalid("align without out", as_align(proj, "{cache}", 0, NULL));

              as_project_free(proj);
              as_project_free(proj);
              expect_invalid("render a freed project", as_render(proj, "{out}", "{cache}", 0, &unused));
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
        .arg("-lpanobella_cabi")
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
