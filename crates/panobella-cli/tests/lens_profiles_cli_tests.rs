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

fn write_minimal_project(path: &std::path::Path, with_lens_group: bool) {
    let mut p = panobella_project::PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: std::collections::BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: std::collections::BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: panobella_project::PhotometricSettingsV1::default(),
        color_management: Default::default(),
        output: panobella_project::OutputSettingsV1::default(),
        metadata: panobella_project::ProjectMetadataV1::default(),
        metadata_placement: panobella_project::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState {
            output_width: 10,
            output_height: 5,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: panobella_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    if with_lens_group {
        p.lens_groups.push(panobella_core::lens::LensGroup {
            id: "g1".to_string(),
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams {
                fx: 123.0,
                fy: 124.0,
                cx: 10.0,
                cy: 11.0,
                k1: 0.1,
                k2: 0.01,
                k3: 0.0,
                p1: 0.0,
                p2: 0.0,
                ..panobella_core::lens::LensParams::from_image_size_default(1, 1)
            },
            locks: panobella_core::lens::LensLocks::default(),
            priors: panobella_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        });
    }
    p.save_json(path).unwrap();
}

#[test]
fn lens_profile_import_opencv_adds_profile_and_lists() {
    let tmp = tempdir().unwrap();
    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, false);

    let calib_path = tmp.path().join("opencv.json");
    let calib = serde_json::json!({
        "camera_matrix": [[500.0, 0.0, 250.0], [0.0, 501.0, 200.0], [0.0, 0.0, 1.0]],
        "dist_coeffs": [-0.12, 0.03, 0.001, -0.002, 0.0]
    });
    std::fs::write(&calib_path, serde_json::to_vec_pretty(&calib).unwrap()).unwrap();

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("lens-profile")
        .arg("import-open-cv")
        .arg("--project")
        .arg(&project_path)
        .arg("--input")
        .arg(&calib_path)
        .arg("--name")
        .arg("OCV")
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    let pid = v.get("profile_id").and_then(|s| s.as_str()).unwrap();

    let loaded = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    assert!(loaded.lens_profiles.iter().any(|p| p.id == pid));

    let out = common::command(bin)
        .arg("lens-profile")
        .arg("list")
        .arg("--project")
        .arg(&project_path)
        .output()
        .unwrap();
    let list = read_json_stdout(&out).as_array().unwrap().clone();
    assert!(list
        .iter()
        .any(|x| x.get("id").and_then(|s| s.as_str()) == Some(pid)));
}

#[test]
fn lens_profile_create_from_group_and_apply_sets_binding_and_updates_group() {
    let tmp = tempdir().unwrap();
    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, true);

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("lens-profile")
        .arg("create-from-lens-group")
        .arg("--project")
        .arg(&project_path)
        .arg("--lens-group-id")
        .arg("g1")
        .arg("--name")
        .arg("FromG1")
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    let pid = v
        .get("profile_id")
        .and_then(|s| s.as_str())
        .unwrap()
        .to_string();

    // Mutate lens group, then apply profile to revert.
    let mut proj = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    proj.lens_groups[0].params.fx = 1.0;
    proj.save_json(&project_path).unwrap();

    let out = common::command(bin)
        .arg("lens-profile")
        .arg("apply")
        .arg("--project")
        .arg(&project_path)
        .arg("--lens-group-id")
        .arg("g1")
        .arg("--profile-id")
        .arg(&pid)
        .arg("--lock")
        .output()
        .unwrap();
    let _v = read_json_stdout(&out);

    let proj = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    assert_eq!(proj.lens_groups[0].params.fx, 123.0);
    let b = proj.lens_profile_bindings.get("g1").unwrap();
    assert_eq!(b.profile_id, pid);
    assert!(b.locked);
    assert!(b.applied_payload_hash.as_deref().unwrap_or("").len() > 10);
}

#[test]
fn lens_profile_export_panobella_and_opencv_are_parseable() {
    let tmp = tempdir().unwrap();
    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, true);

    // Create a profile first.
    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("lens-profile")
        .arg("create-from-lens-group")
        .arg("--project")
        .arg(&project_path)
        .arg("--lens-group-id")
        .arg("g1")
        .arg("--name")
        .arg("ExportMe")
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    let pid = v
        .get("profile_id")
        .and_then(|s| s.as_str())
        .unwrap()
        .to_string();

    // Export panobella.
    let panobella_out = tmp.path().join("p.panobella.json");
    let out = common::command(bin)
        .arg("lens-profile")
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--profile-id")
        .arg(&pid)
        .arg("--format")
        .arg("panobella")
        .arg("--out")
        .arg(&panobella_out)
        .output()
        .unwrap();
    let _ = read_json_stdout(&out);
    let p = panobella_project::lens_profiles::load_exchange_profile_json(&panobella_out).unwrap();
    assert_eq!(p.id, pid);

    // Export opencv.
    let ocv_out = tmp.path().join("p.opencv.json");
    let out = common::command(bin)
        .arg("lens-profile")
        .arg("export")
        .arg("--project")
        .arg(&project_path)
        .arg("--profile-id")
        .arg(&pid)
        .arg("--format")
        .arg("opencv")
        .arg("--out")
        .arg(&ocv_out)
        .output()
        .unwrap();
    let _ = read_json_stdout(&out);
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&ocv_out).unwrap()).unwrap();
    assert!(v.get("camera_matrix").is_some());
    assert!(v.get("dist_coeffs").is_some());
}

#[test]
fn lens_profile_import_panobella_adds_profile() {
    let tmp = tempdir().unwrap();
    let project_path = tmp.path().join("project.json");
    write_minimal_project(&project_path, false);

    let exchange_path = tmp.path().join("p.panobella-lens-profile.json");
    let profile = panobella_project::lens_profiles::LensProfileV1 {
        version: 1,
        id: "lp_from_exchange".to_string(),
        name: "Exchange Profile".to_string(),
        created_at: None,
        updated_at: None,
        tags: vec!["test".to_string()],
        source: panobella_project::lens_profiles::LensProfileSourceV1::Manual,
        kind: panobella_core::lens::LensModelKind::PinholeRadtan,
        params: panobella_core::lens::LensParams {
            fx: 500.0,
            fy: 501.0,
            cx: 250.0,
            cy: 200.0,
            k1: -0.12,
            k2: 0.03,
            k3: 0.0,
            p1: 0.001,
            p2: -0.002,
            ..panobella_core::lens::LensParams::from_image_size_default(1, 1)
        },
        locks: panobella_core::lens::LensLocks::default(),
        priors: panobella_core::lens::LensPriors::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    panobella_project::lens_profiles::save_exchange_profile_json(&profile, &exchange_path).unwrap();

    let bin = env!("CARGO_BIN_EXE_panobella-cli");
    let out = common::command(bin)
        .arg("lens-profile")
        .arg("import-panobella")
        .arg("--project")
        .arg(&project_path)
        .arg("--input")
        .arg(&exchange_path)
        .output()
        .unwrap();
    let v = read_json_stdout(&out);
    let pid = v.get("profile_id").and_then(|s| s.as_str()).unwrap();
    assert_eq!(pid, "lp_from_exchange");

    let loaded = panobella_project::PanobellaProjectV1::load_json(&project_path).unwrap();
    assert!(loaded.lens_profiles.iter().any(|p| p.id == pid));
}
