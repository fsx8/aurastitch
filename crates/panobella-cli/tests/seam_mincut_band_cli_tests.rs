use panobella_project::PanobellaProjectV1;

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
fn photometric_seam_mincut_band_survives_project_load_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let mut p = minimal_project();
    p.photometric.seam_mincut_band = 8;
    p.save_json(&path).unwrap();

    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        raw.pointer("/photometric/seam_mincut_band"),
        Some(&serde_json::json!(8))
    );

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.photometric.seam_mincut_band, 8);

    loaded.save_json(&path).unwrap();
    let reloaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(reloaded.photometric.seam_mincut_band, 8);
}

#[test]
fn photometric_without_seam_mincut_band_loads_as_zero() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let p = minimal_project();
    p.save_json(&path).unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&raw).unwrap();
    if let Some(photometric) = old.get_mut("photometric").and_then(|v| v.as_object_mut()) {
        photometric.remove("seam_mincut_band");
    }
    std::fs::write(&path, old.to_string()).unwrap();

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.photometric.seam_mincut_band, 0);
}
