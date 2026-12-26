use std::process::Command;

#[test]
fn config_show_reports_used_managed_defaults_file() {
    let global = tempfile::tempdir().unwrap();
    let managed_path = global
        .path()
        .join(aurastitch_project::MANAGED_DEFAULTS_FILENAME);
    std::fs::write(
        &managed_path,
        serde_json::json!({
            "version": 1,
            "preferences": { "cache_max_mb": 2048 },
            "template_dirs": []
        })
        .to_string(),
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("config")
        .arg("show")
        .arg("--json")
        .env(aurastitch_project::ENV_GLOBAL_CONFIG_DIR, global.path())
        .output()
        .unwrap();
    assert!(out.status.success());

    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let used = v
        .pointer("/managed_defaults/used_path")
        .and_then(|p| p.as_str())
        .unwrap_or("");
    assert_eq!(used, managed_path.display().to_string());
}

#[test]
fn template_list_provisioned_includes_managed_template_dirs() {
    let global = tempfile::tempdir().unwrap();
    let user = tempfile::tempdir().unwrap();

    let templates_dir = global.path().join("templates");
    std::fs::create_dir_all(&templates_dir).unwrap();

    let managed_path = global
        .path()
        .join(aurastitch_project::MANAGED_DEFAULTS_FILENAME);
    std::fs::write(
        &managed_path,
        serde_json::json!({
            "version": 1,
            "preferences": {},
            "template_dirs": ["templates"]
        })
        .to_string(),
    )
    .unwrap();

    let tpath = templates_dir.join("studio.json");
    std::fs::write(
        &tpath,
        serde_json::json!({
            "version": 1,
            "app_version_min": "0.0.0",
            "name": "Studio Default",
            "description": null,
            "created_at": "2026-01-01T00:00:00Z",
            "settings": {}
        })
        .to_string(),
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("template")
        .arg("list-provisioned")
        .arg("--json")
        .env("AURASTITCH_CONFIG_DIR", user.path())
        .env(aurastitch_project::ENV_GLOBAL_CONFIG_DIR, global.path())
        .output()
        .unwrap();
    assert!(out.status.success());

    let rows: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = rows.as_array().unwrap();
    let studio = rows
        .iter()
        .find(|row| row.get("id").and_then(|v| v.as_str()) == Some("studio"))
        .unwrap();
    assert_eq!(
        studio.get("source").and_then(|v| v.as_str()),
        Some("managed")
    );
    let expected_path = tpath.display().to_string();
    assert_eq!(
        studio.get("path").and_then(|v| v.as_str()),
        Some(expected_path.as_str())
    );
}
