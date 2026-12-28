mod common;

use panobella_project::PanobellaProjectV1;

fn minimal_project() -> PanobellaProjectV1 {
    let mut p = PanobellaProjectV1 {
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
    };
    p.editor.output_width = 32;
    p.editor.output_height = 16;
    p
}

#[test]
fn photometric_seam_init_survives_project_load_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let mut p = minimal_project();
    p.photometric.seam_init = panobella_core::seam::SeamInit::Watershed;
    p.save_json(&path).unwrap();

    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        raw.pointer("/photometric/seam_init"),
        Some(&serde_json::json!("watershed"))
    );

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(
        loaded.photometric.seam_init,
        panobella_core::seam::SeamInit::Watershed
    );

    loaded.save_json(&path).unwrap();
    let reloaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(
        reloaded.photometric.seam_init,
        panobella_core::seam::SeamInit::Watershed
    );
}

#[test]
fn photometric_without_seam_init_loads_as_greedy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.json");

    let p = minimal_project();
    p.save_json(&path).unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&raw).unwrap();
    if let Some(photometric) = old.get_mut("photometric").and_then(|v| v.as_object_mut()) {
        photometric.remove("seam_init");
    }
    std::fs::write(&path, old.to_string()).unwrap();

    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(
        loaded.photometric.seam_init,
        panobella_core::seam::SeamInit::Greedy
    );
}

#[test]
fn cli_rejects_unknown_seam_init() {
    // The seam flags live on the legacy top-level arg set (the `stitch`
    // subcommand predates them); an unknown value must fail loudly.
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .args(["--seam-init", "floodfill"])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "unknown --seam-init must fail (status {:?})",
        out.status
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unsupported --seam-init"),
        "unexpected stderr: {stderr}"
    );
}
