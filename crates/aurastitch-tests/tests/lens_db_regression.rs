use std::collections::BTreeMap;
use std::path::PathBuf;

use aurastitch_project::lens_db::{
    LensDatabaseV1, LensDbAutoMatchOutcomeV1, LensDbMatchQueryV1, LensDbNoMatchReasonV1,
    LensDbProjectDecisionV1, LensDbQualityMetricsV1, LensDbVariantKeyV1,
};
use aurastitch_project::{AuraProjectV1, ImageRef, PhotometricSettingsV1, ProjectImageV1};

fn sample_db() -> LensDatabaseV1 {
    LensDatabaseV1 {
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
            lens_aliases: vec!["Canon RF24-70mm F2.8 L IS USM".to_string()],
            camera_model_any: false,
            provenance: None,
            variants: vec![
                aurastitch_project::lens_db::LensDbVariantV1 {
                    stable_id: "24mm-landscape".to_string(),
                    label: Some("24mm Landscape".to_string()),
                    key: LensDbVariantKeyV1 {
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
                    quality: LensDbQualityMetricsV1 {
                        sample_count: 420,
                        mean_reprojection_error_px: Some(0.31),
                        confidence_score: Some(0.94),
                        recommendation: Some("pass".to_string()),
                    },
                    image_size: None,
                },
                aurastitch_project::lens_db::LensDbVariantV1 {
                    stable_id: "70mm-landscape".to_string(),
                    label: Some("70mm Landscape".to_string()),
                    key: LensDbVariantKeyV1 {
                        focal_length_mm: Some(70.0),
                        focal_length_tolerance_mm: 0.6,
                        orientation: Some(1),
                        focus_distance_m: None,
                        focus_distance_tolerance_m: 0.25,
                    },
                    kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                    params: aurastitch_core::lens::LensParams {
                        fx: 1860.0,
                        fy: 1858.0,
                        cx: 319.5,
                        cy: 239.5,
                        k1: -0.03,
                        k2: 0.002,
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
                    quality: LensDbQualityMetricsV1 {
                        sample_count: 380,
                        mean_reprojection_error_px: Some(0.28),
                        confidence_score: Some(0.96),
                        recommendation: Some("pass".to_string()),
                    },
                    image_size: None,
                },
            ],
        }],
        backups: Vec::new(),
    }
}

fn sample_exif(
    focal_length_mm: Option<f64>,
    lens_model: Option<&str>,
) -> aurastitch_core::exif::ExifSummary {
    aurastitch_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Canon".to_string()),
        model_name: Some("EOS R5".to_string()),
        lens_model: lens_model.map(|value| value.to_string()),
        focal_length_mm,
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

fn make_project(
    project_name: &str,
    focal_length_mm: Option<f64>,
    lens_model: Option<&str>,
) -> AuraProjectV1 {
    AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![ProjectImageV1 {
            id: 0,
            image: ImageRef {
                path: PathBuf::from(format!("{project_name}.jpg")),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: Some(sample_exif(focal_length_mm, lens_model)),
            source_metadata: Some(sample_exif(focal_length_mm, lens_model)),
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
        }],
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
        photometric: PhotometricSettingsV1::default(),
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

#[test]
fn lens_db_regression_pack_preserves_existing_projects_until_reapplied() {
    let mut db = sample_db();
    let mut project_a = make_project("project-a", Some(24.2), Some("RF24-70mm F2.8 L IS USM"));
    let mut project_b = make_project(
        "project-b",
        Some(24.1),
        Some("Canon RF24-70mm F2.8 L IS USM"),
    );

    let match_a = match project_a
        .auto_match_lens_group_from_db("lg-main", &db)
        .unwrap()
    {
        LensDbAutoMatchOutcomeV1::Matched(resolved) => resolved,
        other => panic!("expected matched result, got {other:?}"),
    };
    project_a
        .apply_lens_db_match_to_group("lg-main", &db, &match_a, None)
        .unwrap();

    let match_b = match project_b
        .auto_match_lens_group_from_db("lg-main", &db)
        .unwrap()
    {
        LensDbAutoMatchOutcomeV1::Matched(resolved) => resolved,
        other => panic!("expected matched result, got {other:?}"),
    };
    project_b
        .apply_lens_db_match_to_group("lg-main", &db, &match_b, None)
        .unwrap();

    let original_fx = project_a.lens_groups[0].params.fx;
    assert_eq!(original_fx, project_b.lens_groups[0].params.fx);
    assert!(matches!(
        project_a.lens_db_decisions.get("lg-main"),
        Some(LensDbProjectDecisionV1::Matched(_))
    ));

    db.entries[0].variants[0].params.fx = 1500.0;

    assert_eq!(project_a.lens_groups[0].params.fx, original_fx);
    assert!(project_a
        .apply_lens_db_match_to_group("lg-main", &db, &match_a, None)
        .is_err());

    let reapply = match project_a
        .auto_match_lens_group_from_db("lg-main", &db)
        .unwrap()
    {
        LensDbAutoMatchOutcomeV1::Matched(resolved) => resolved,
        other => panic!("expected matched result after DB edit, got {other:?}"),
    };
    project_a
        .apply_lens_db_match_to_group("lg-main", &db, &reapply, None)
        .unwrap();
    assert_eq!(project_a.lens_groups[0].params.fx, 1500.0);

    let tmp = tempfile::tempdir().unwrap();
    let artifact_path = tmp.path().join("lens-db-regression-artifact.json");
    let artifact = serde_json::json!({
        "project_a_match": match_a,
        "project_b_match": match_b,
        "original_fx": original_fx,
        "project_a_fx_before_reapply": original_fx,
        "project_a_fx_after_reapply": project_a.lens_groups[0].params.fx,
        "decision_after_reapply": project_a.lens_db_decisions.get("lg-main"),
    });
    std::fs::write(
        &artifact_path,
        serde_json::to_vec_pretty(&artifact).unwrap(),
    )
    .unwrap();
    assert!(artifact_path.exists());
}

#[test]
fn lens_db_no_match_decision_roundtrips_without_reranking() {
    let db = sample_db();
    let mut project = make_project("project-missing", None, None);
    let outcome = project
        .auto_match_lens_group_from_db("lg-main", &db)
        .unwrap();
    match &outcome {
        LensDbAutoMatchOutcomeV1::NoMatch(no_match) => {
            assert_eq!(no_match.reason, LensDbNoMatchReasonV1::MissingLensModel);
        }
        other => panic!("expected no match, got {other:?}"),
    }
    project
        .record_lens_db_no_match_for_group("lg-main", &outcome)
        .unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("project.json");
    project.save_json(&path).unwrap();
    let loaded = AuraProjectV1::load_json(&path).unwrap();

    assert!(matches!(
        loaded.lens_db_decisions.get("lg-main"),
        Some(LensDbProjectDecisionV1::NoMatch(no_match)) if no_match.reason == LensDbNoMatchReasonV1::MissingLensModel
    ));
}

#[test]
fn lens_db_variant_selection_uses_focal_length_buckets() {
    let db = sample_db();
    let query = LensDbMatchQueryV1 {
        camera_make: Some("Canon".to_string()),
        camera_model: Some("EOS R5".to_string()),
        lens_model: Some("RF24-70mm F2.8 L IS USM".to_string()),
        focal_length_mm: Some(69.8),
        orientation: Some(1),
        focus_distance_m: None,
    };
    let outcome = db.auto_match(&query).unwrap();
    match outcome {
        LensDbAutoMatchOutcomeV1::Matched(resolved) => {
            assert_eq!(resolved.candidate.variant_stable_id, "70mm-landscape");
        }
        other => panic!("expected matched 70mm variant, got {other:?}"),
    }
}

#[test]
fn lens_db_group_auto_match_rejects_mixed_variant_queries() {
    let db = sample_db();
    let mut project = make_project("project-mixed", Some(24.1), Some("RF24-70mm F2.8 L IS USM"));
    project.images.push(ProjectImageV1 {
        id: 1,
        image: ImageRef {
            path: PathBuf::from("project-mixed-2.jpg"),
            content_hash: None,
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: Some(sample_exif(Some(69.9), Some("RF24-70mm F2.8 L IS USM"))),
        source_metadata: Some(sample_exif(Some(69.9), Some("RF24-70mm F2.8 L IS USM"))),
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
    });

    let outcome = project
        .auto_match_lens_group_from_db("lg-main", &db)
        .unwrap();
    match outcome {
        LensDbAutoMatchOutcomeV1::NoMatch(no_match) => {
            assert_eq!(no_match.reason, LensDbNoMatchReasonV1::NoCompatibleEntries);
            assert!(no_match
                .guidance
                .iter()
                .any(|line| line.contains("mixed focal/orientation metadata")));
        }
        other => panic!("expected mixed lens group to avoid auto-match, got {other:?}"),
    }
}
