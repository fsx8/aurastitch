use std::process::Command;

use tempfile::tempdir;

fn write_minimal_project(dir: &std::path::Path) -> std::path::PathBuf {
    let project_path = dir.join("project.json");
    let p = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: std::path::PathBuf::from("camA_000.png"),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            },
            aurastitch_project::ProjectImageV1 {
                id: 1,
                image: aurastitch_project::ImageRef {
                    path: std::path::PathBuf::from("camB_000.png"),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
                unplaced: None,
            },
        ],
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
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 128,
            output_height: 64,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.save_json(&project_path).unwrap();
    project_path
}

fn write_template_with_rig(path: &std::path::Path, include_match_globs: bool) {
    let rig = aurastitch_project::RigTemplateV1 {
        version: 1,
        name: "rig2".to_string(),
        slots: vec![
            aurastitch_project::RigTemplateSlotV1 {
                id: "A".to_string(),
                label: "camA".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: Some([0.1, 0.0, 0.0]),
                match_glob: if include_match_globs {
                    Some("camA_*.png".to_string())
                } else {
                    None
                },
            },
            aurastitch_project::RigTemplateSlotV1 {
                id: "B".to_string(),
                label: "camB".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: Some([-0.1, 0.0, 0.0]),
                match_glob: if include_match_globs {
                    Some("camB_*.png".to_string())
                } else {
                    None
                },
            },
        ],
        manifest_filename: "rig_manifest.json".to_string(),
        allow_partial: false,
    };
    let t = aurastitch_project::TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "t".to_string(),
        description: None,
        created_at: "2026-02-20T00:00:00Z".to_string(),
        settings: aurastitch_project::TemplateSettingsV1 {
            stitch_mode: Default::default(),
            planar: Default::default(),
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            output: aurastitch_project::OutputSettingsV1::default(),
            color_management: aurastitch_project::ColorManagementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState::default(),
            optimize: None,
            sequence: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: std::collections::BTreeMap::new(),
            lens_group_camera_overrides: std::collections::BTreeMap::new(),
            rig: Some(rig),
            stereo: None,
        },
    };
    std::fs::write(path, serde_json::to_vec_pretty(&t).unwrap()).unwrap();
}

#[test]
fn template_apply_populates_project_rig_by_glob_rules() {
    let tmp = tempdir().unwrap();
    let project_path = write_minimal_project(tmp.path());

    let template_path = tmp.path().join("template.json");
    write_template_with_rig(&template_path, true);

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .current_dir(tmp.path())
        .arg("template")
        .arg("apply")
        .arg("--template")
        .arg(&template_path)
        .arg("--project")
        .arg(&project_path)
        .status()
        .unwrap();
    assert!(status.success());

    let p = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    let rig = p.rig.expect("rig should be populated");
    assert_eq!(rig.instances.len(), 1);
    let inst = &rig.instances[0];
    assert_eq!(inst.slots.get("A").copied(), Some(0));
    assert_eq!(inst.slots.get("B").copied(), Some(1));
}

#[test]
fn template_apply_populates_project_rig_by_manifest() {
    let tmp = tempdir().unwrap();
    let project_path = write_minimal_project(tmp.path());

    // Write manifest next to project.json.
    let manifest = serde_json::json!({
        "A": "camA_000.png",
        "B": "camB_000.png"
    });
    std::fs::write(
        tmp.path().join("rig_manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let template_path = tmp.path().join("template.json");
    // No globs; must use manifest.
    write_template_with_rig(&template_path, false);

    let bin = env!("CARGO_BIN_EXE_aurastitch-cli");
    let status = Command::new(bin)
        .current_dir(tmp.path())
        .arg("template")
        .arg("apply")
        .arg("--template")
        .arg(&template_path)
        .arg("--project")
        .arg(&project_path)
        .status()
        .unwrap();
    assert!(status.success());

    let p = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    let rig = p.rig.expect("rig should be populated");
    let inst = &rig.instances[0];
    assert_eq!(inst.slots.get("A").copied(), Some(0));
    assert_eq!(inst.slots.get("B").copied(), Some(1));
}
