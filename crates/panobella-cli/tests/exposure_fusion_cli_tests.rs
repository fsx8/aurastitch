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
fn photometric_exposure_fusion_survives_project_load_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let mut p = minimal_project();
    p.photometric.exposure_fusion = true;
    p.save_json(&path).unwrap();

    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        raw.pointer("/photometric/exposure_fusion"),
        Some(&serde_json::json!(true))
    );

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(loaded.photometric.exposure_fusion);

    loaded.save_json(&path).unwrap();
    let reloaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(reloaded.photometric.exposure_fusion);
}

#[test]
fn photometric_without_exposure_fusion_loads_as_false() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let p = minimal_project();
    p.save_json(&path).unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&raw).unwrap();
    if let Some(photometric) = old.get_mut("photometric").and_then(|v| v.as_object_mut()) {
        photometric.remove("exposure_fusion");
    }
    std::fs::write(&path, old.to_string()).unwrap();

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(!loaded.photometric.exposure_fusion);
}

/// Fusion-single (`exposurefusesinglebrackets`): the field survives
/// save/load, is absent from default JSON (skip-at-default), and validation
/// requires explicit exposure fusion.
#[test]
fn photometric_exposure_fusion_single_survives_project_load_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let mut p = minimal_project();
    p.photometric.exposure_fusion = true;
    p.photometric.exposure_fusion_single = true;
    p.validate_basic().unwrap();
    p.save_json(&path).unwrap();

    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        raw.pointer("/photometric/exposure_fusion_single"),
        Some(&serde_json::json!(true))
    );

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(loaded.photometric.exposure_fusion_single);
    loaded.save_json(&path).unwrap();
    let reloaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(reloaded.photometric.exposure_fusion_single);
}

#[test]
fn exposure_fusion_single_absent_field_loads_as_false() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let mut p = minimal_project();
    p.photometric.exposure_fusion = true;
    p.save_json(&path).unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&raw).unwrap();
    if let Some(photometric) = old.get_mut("photometric").and_then(|v| v.as_object_mut()) {
        photometric.remove("exposure_fusion_single");
    }
    std::fs::write(&path, old.to_string()).unwrap();

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(!loaded.photometric.exposure_fusion_single);
}

#[test]
fn exposure_fusion_single_without_exposure_fusion_fails_validation() {
    let mut p = minimal_project();
    p.photometric.exposure_fusion_single = true;
    let err = p.validate_basic().unwrap_err().to_string();
    assert!(
        err.contains("exposure_fusion_single requires photometric.exposure_fusion = true"),
        "unexpected error: {err}"
    );
    p.photometric.exposure_fusion = true;
    p.validate_basic().unwrap();
}
