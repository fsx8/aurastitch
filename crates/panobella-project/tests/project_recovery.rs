use std::path::PathBuf;

use panobella_project::{project_fs, PanobellaProjectV1};

fn minimal_project() -> PanobellaProjectV1 {
    PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: Default::default(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: Default::default(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: Default::default(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: Default::default(),
        output: Default::default(),
        color_management: Default::default(),
        metadata: Default::default(),
        metadata_placement: Default::default(),
        editor: Default::default(),
        parallax: Default::default(),
        editor_ui: Default::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

#[test]
fn corrupted_project_load_offers_recovery_points() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let p = minimal_project();
    let opts = project_fs::ProjectSaveOptions {
        backup_keep_n: 5,
        ..Default::default()
    };
    p.save_json_with_options(&path, &opts).unwrap();
    // Second save creates a backup of the first.
    p.save_json_with_options(&path, &opts).unwrap();

    // Corrupt the project file.
    std::fs::write(&path, b"{").unwrap();

    let err = PanobellaProjectV1::load_json(&path).unwrap_err();
    let s = err.to_string();
    assert!(s.to_ascii_lowercase().contains("recovery points"), "{s}");

    let backups_dir = project_fs::backups_dir_for_project_file(&path);
    assert!(backups_dir.is_dir());
}

#[test]
fn partial_temp_file_does_not_break_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");
    let p = minimal_project();
    p.save_json(&path).unwrap();

    // Simulate an interrupted save leaving a temp file behind.
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&tmp, b"{not json").unwrap();

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.version, 1);
}
