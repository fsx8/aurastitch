mod common;

use tempfile::tempdir;

fn read_json_stdout(output: &std::process::Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "status={:?} stderr={} stdout={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn recipe_list_builtin_includes_expected_ids() {
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("recipe")
        .arg("list-builtin")
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    let arr = v.as_array().unwrap();
    let ids: Vec<String> = arr
        .iter()
        .filter_map(|x| x.get("id").and_then(|s| s.as_str()).map(|s| s.to_string()))
        .collect();
    assert!(ids.contains(&"fast_preview".to_string()), "ids={ids:?}");
    assert!(
        ids.contains(&"tutorial_deterministic".to_string()),
        "ids={ids:?}"
    );
}

#[test]
fn sample_tutorial_tiny_writes_project_and_inputs() {
    let tmp = tempdir().unwrap();
    let out_dir = tmp.path().join("tutorial");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("sample")
        .arg("tutorial-tiny")
        .arg("--out-dir")
        .arg(&out_dir)
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    let project = v.get("project").and_then(|s| s.as_str()).unwrap();
    assert!(std::path::Path::new(project).is_file());
    assert!(out_dir.join("01.ppm").is_file());
    assert!(out_dir.join("02.ppm").is_file());
}

#[test]
fn recipe_export_and_apply_writes_backup_and_updates_project() {
    let tmp = tempdir().unwrap();
    let sample_dir = tmp.path().join("sample");
    let recipe_path = tmp.path().join("fast_preview.recipe.json");
    let project_path = sample_dir.join("project.json");

    let bin = env!("CARGO_BIN_EXE_panobella-cli");

    // Generate a tutorial project.
    let out = common::command(bin)
        .arg("sample")
        .arg("tutorial-tiny")
        .arg("--out-dir")
        .arg(&sample_dir)
        .output()
        .unwrap();
    let _v = read_json_stdout(&out);
    assert!(project_path.is_file());

    // Export builtin recipe.
    let out = common::command(bin)
        .arg("recipe")
        .arg("export-builtin")
        .arg("--id")
        .arg("fast_preview")
        .arg("--out")
        .arg(&recipe_path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(recipe_path.is_file());

    // Apply recipe; should emit diff and write a backup.
    let out = common::command(bin)
        .arg("recipe")
        .arg("apply")
        .arg("--recipe")
        .arg(&recipe_path)
        .arg("--project")
        .arg(&project_path)
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    assert_eq!(
        v.get("recipe_id").and_then(|s| s.as_str()),
        Some("fast_preview")
    );
    let changed = v.get("changed").and_then(|a| a.as_array()).unwrap();
    assert!(
        changed.iter().any(|x| {
            x.as_str().is_some_and(|s| {
                s.contains("editor")
                    || s.contains("photometric")
                    || s.contains("output")
                    || s.contains("optimize")
                    || s.contains("lens_groups")
            })
        }),
        "changed={changed:?}"
    );

    // Backup file exists.
    let mut backups = Vec::new();
    for e in std::fs::read_dir(&sample_dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.contains("recipe-backup") && name.ends_with(".json") {
            backups.push(p);
        }
    }
    assert!(
        !backups.is_empty(),
        "expected a backup file in {}",
        sample_dir.display()
    );

    // Project now reflects the recipe.
    let p = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    assert_eq!(p.photometric.seam, "off");
    assert_eq!(p.photometric.blend, "feather");
}
