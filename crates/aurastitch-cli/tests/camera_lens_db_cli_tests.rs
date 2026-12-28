use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

fn camera_source_metadata() -> aurastitch_core::exif::ExifSummary {
    aurastitch_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Sony Corporation".to_string()),
        model_name: Some("ILCE-7RM5".to_string()),
        lens_model: Some("FE 24-70mm F2.8 GM II".to_string()),
        focal_length_mm: Some(24.0),
        provenance: aurastitch_core::exif::ExifSummaryProvenance {
            make_name: aurastitch_core::exif::MetadataValueSource::Exif,
            model_name: aurastitch_core::exif::MetadataValueSource::Exif,
            lens_model: aurastitch_core::exif::MetadataValueSource::Exif,
            focal_length_mm: aurastitch_core::exif::MetadataValueSource::Exif,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn lens_source_metadata() -> aurastitch_core::exif::ExifSummary {
    aurastitch_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Canon".to_string()),
        model_name: Some("EOS R5".to_string()),
        lens_model: Some("RF24-70mm F2.8 L IS USM".to_string()),
        focal_length_mm: Some(24.1),
        orientation: Some(1),
        provenance: aurastitch_core::exif::ExifSummaryProvenance {
            make_name: aurastitch_core::exif::MetadataValueSource::Exif,
            model_name: aurastitch_core::exif::MetadataValueSource::Exif,
            lens_model: aurastitch_core::exif::MetadataValueSource::Exif,
            focal_length_mm: aurastitch_core::exif::MetadataValueSource::Exif,
            orientation: aurastitch_core::exif::MetadataValueSource::Exif,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn project_image(
    id: u32,
    path: &str,
    exif: aurastitch_core::exif::ExifSummary,
) -> aurastitch_project::ProjectImageV1 {
    aurastitch_project::ProjectImageV1 {
        id,
        image: aurastitch_project::ImageRef {
            path: PathBuf::from(path),
            content_hash: None,
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: None,
        source_metadata: Some(exif),
        camera_metadata_override: None,
        lens_group_id: Some("lg-main".to_string()),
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
    }
}

fn base_project(image: aurastitch_project::ProjectImageV1) -> aurastitch_project::AuraProjectV1 {
    aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![image],
        lens_groups: vec![aurastitch_core::lens::LensGroup {
            id: "lg-main".to_string(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: aurastitch_core::lens::LensParams::from_image_size_default(640, 480),
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

fn sample_lens_db() -> aurastitch_project::LensDatabaseV1 {
    aurastitch_project::LensDatabaseV1 {
        version: 1,
        entries: vec![aurastitch_project::lens_db::LensDbEntryV1 {
            stable_id: "canon-r5-rf24-70".to_string(),
            display_name: "Canon EOS R5 + RF24-70".to_string(),
            camera_make: Some("Canon".to_string()),
            camera_model: "EOS R5".to_string(),
            camera_aliases: vec![aurastitch_project::CameraIdentityAliasV1 {
                make: Some("Canon".to_string()),
                model: "Canon EOS R5".to_string(),
            }],
            lens_model: "RF24-70mm F2.8 L IS USM".to_string(),
            lens_aliases: Vec::new(),
            camera_model_any: false,
            provenance: None,
            variants: vec![aurastitch_project::lens_db::LensDbVariantV1 {
                stable_id: "24mm-landscape".to_string(),
                label: Some("24mm Landscape".to_string()),
                key: aurastitch_project::lens_db::LensDbVariantKeyV1 {
                    focal_length_mm: Some(24.0),
                    focal_length_tolerance_mm: 0.6,
                    orientation: Some(1),
                    focus_distance_m: None,
                    focus_distance_tolerance_m: 0.25,
                },
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams {
                    fx: 980.0,
                    fy: 978.0,
                    cx: 319.5,
                    cy: 239.5,
                    k1: -0.09,
                    k2: 0.012,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
                },
                locks: Default::default(),
                priors: Default::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
                quality: aurastitch_project::lens_db::LensDbQualityMetricsV1 {
                    sample_count: 420,
                    mean_reprojection_error_px: Some(0.31),
                    confidence_score: Some(0.94),
                    recommendation: Some("pass".to_string()),
                },
                image_size: None,
            }],
        }],
        backups: Vec::new(),
    }
}

#[test]
fn camera_db_apply_project_uses_global_persistent_db() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    let project_path = tmp.path().join("camera.project.json");
    let project = base_project(project_image(0, "image.jpg", camera_source_metadata()));
    project.save_json(&project_path).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("camera-db")
        .arg("apply-project")
        .arg("--project")
        .arg(&project_path)
        .env("AURASTITCH_CONFIG_DIR", &config_dir)
        .status()
        .unwrap();
    assert!(status.success());

    let loaded = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    assert_eq!(
        loaded.images[0]
            .exif
            .as_ref()
            .and_then(|value| value.matched_camera_sensor_db.as_ref())
            .map(|value| value.stable_id.as_str()),
        Some("sony-ilce-7rm5")
    );
    assert!(config_dir.join("camera_sensor_db.json").is_file());
}

#[test]
fn lens_db_apply_auto_match_updates_project_from_global_db() {
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    sample_lens_db()
        .save_json(&config_dir.join("lens_db.json"))
        .unwrap();

    let project_path = tmp.path().join("lens.project.json");
    let project = base_project(project_image(0, "image.jpg", lens_source_metadata()));
    project.save_json(&project_path).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("lens-db")
        .arg("apply-auto-match")
        .arg("--project")
        .arg(&project_path)
        .arg("--lens-group-id")
        .arg("lg-main")
        .env("AURASTITCH_CONFIG_DIR", &config_dir)
        .status()
        .unwrap();
    assert!(status.success());

    let loaded = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    assert!(matches!(
        loaded.lens_db_decisions.get("lg-main"),
        Some(aurastitch_project::LensDbProjectDecisionV1::Matched(_))
    ));
    assert_eq!(loaded.lens_groups[0].params.fx, 980.0);
}

#[test]
fn lens_db_auto_match_fills_unknown_lens_from_factory_db() {
    // With an empty user lens DB, a known fisheye EXIF identity resolves
    // against the bundled factory DB: the applied group defaults come from
    // the factory variant (focal-derived intrinsics, nothing locked).
    let tmp = tempfile::tempdir().unwrap();
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();

    let mut exif = lens_source_metadata();
    exif.model_name = Some("Canon EOS 5D Mark IV".to_string());
    exif.lens_model = Some("Sigma 8mm F3.5 EX DG".to_string());
    exif.focal_length_mm = Some(8.0);
    exif.orientation = None;
    let project_path = tmp.path().join("factory.project.json");
    base_project(project_image(0, "image.jpg", exif))
        .save_json(&project_path)
        .unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_aurastitch-cli"))
        .arg("lens-db")
        .arg("apply-auto-match")
        .arg("--project")
        .arg(&project_path)
        .arg("--lens-group-id")
        .arg("lg-main")
        .env("AURASTITCH_CONFIG_DIR", &config_dir)
        .status()
        .unwrap();
    assert!(status.success());

    let loaded = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    let decision = loaded.lens_db_decisions.get("lg-main").unwrap();
    let aurastitch_project::LensDbProjectDecisionV1::Matched(resolved) = decision else {
        panic!("expected a factory match decision, got {decision:?}");
    };
    assert_eq!(
        resolved.candidate.entry_stable_id,
        "factory:lens-sigma-8mm-f3-5-ex-dg-circular-fisheye"
    );
    // The factory variant's equidistant focal (circular fisheye, 180°:
    // f_eq = inscribed-circle radius / θ_max at the 6000x4000 nominal size)
    // rescaled to the group's target image size, and every lock stays open
    // so the user can override any of it.
    assert!(!loaded.lens_groups[0].locks.fx);
    assert!(!loaded.lens_groups[0].locks.cx);
    let group = &loaded.lens_groups[0];
    assert_eq!(
        group.kind,
        aurastitch_core::lens::LensModelKind::FisheyeEquidistant
    );
    assert_eq!(group.params.kind, group.kind);
    assert_eq!(
        group.params.fisheye.format,
        aurastitch_core::lens::FisheyeFormat::Circular
    );
    // Recover the target size from the rescaled principal point and check
    // the equidistant derivation at that size.
    let tw = (2.0 * group.params.cx + 1.0).round() as u32;
    let th = (2.0 * group.params.cy + 1.0).round() as u32;
    let f_eq = aurastitch_core::lens::FisheyeCircleParams {
        format: aurastitch_core::lens::FisheyeFormat::Circular,
        fov_deg: 180.0,
        fisheye_factor: 0.0,
    }
    .equidistant_focal_px(tw, th);
    assert!(
        (group.params.fx - f_eq).abs() < 1e-6,
        "fx {}",
        group.params.fx
    );
    assert!(
        (group.params.fy - f_eq).abs() < 1e-6,
        "fy {}",
        group.params.fy
    );

    // The user lens DB file itself stays empty (factory entries are not
    // materialized into user storage).
    let user_db = aurastitch_project::LensDatabaseV1::load_json(&config_dir.join("lens_db.json"))
        .unwrap_or(aurastitch_project::LensDatabaseV1 {
            version: 1,
            entries: Vec::new(),
            backups: Vec::new(),
        });
    assert!(user_db.entries.is_empty());
}
