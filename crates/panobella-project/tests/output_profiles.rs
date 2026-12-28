use panobella_project::{ImageRef, OutputSettingsV1, PanobellaProjectV1, ProjectImageV1};

fn project_image(id: u32, rel: &str) -> ProjectImageV1 {
    ProjectImageV1 {
        id,
        image: ImageRef {
            path: rel.into(),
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
    }
}

fn minimal_project(output: OutputSettingsV1) -> PanobellaProjectV1 {
    let mut p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: panobella_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![project_image(0, "a.png"), project_image(1, "b.png")],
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
        output,
        color_management: panobella_project::ColorManagementSettingsV1::default(),
        metadata: panobella_project::ProjectMetadataV1::default(),
        metadata_placement: panobella_project::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            projection: panobella_core::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: panobella_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.normalize_for_save();
    p
}

#[test]
fn output_settings_requested_profiles_fallbacks_are_stable() {
    let o = OutputSettingsV1 {
        format: "png".to_string(),
        ldr_profile: None,
        hdr_profile: None,
        colorspace: "linear".to_string(),
        input_assume: "srgb".to_string(),
        stereo_layout: "separate".to_string(),
        dither: Default::default(),

        blend_planes: false,
        hdr_blend_planes: false,
    };
    assert_eq!(o.requested_ldr_profile(), "linear");
    assert_eq!(o.requested_hdr_profile(), "linear");
}

#[test]
fn project_validation_rejects_unknown_output_profiles() {
    let o = OutputSettingsV1 {
        ldr_profile: Some("definitely_not_real".to_string()),
        ..Default::default()
    };
    let p = minimal_project(o);
    let err = p.validate_basic().unwrap_err();
    assert!(err.to_string().contains("output.ldr_profile"));
}

#[test]
fn project_validation_rejects_nonlinear_hdr_profiles() {
    let o = OutputSettingsV1 {
        hdr_profile: Some("srgb".to_string()),
        ..Default::default()
    };
    let p = minimal_project(o);
    let err = p.validate_basic().unwrap_err();
    assert!(err.to_string().contains("output.hdr_profile"));
    assert!(err.to_string().contains("linear profile"));
}

#[test]
fn project_validation_accepts_aces_hdr_profiles() {
    for id in ["aces_cg", "aces2065_1", "aces2065-1"] {
        let o = OutputSettingsV1 {
            format: "exr".to_string(),
            hdr_profile: Some(id.to_string()),
            ..Default::default()
        };
        let p = minimal_project(o);
        p.validate_basic()
            .expect("ACES ids are linear HDR profiles");
    }
}

#[test]
fn project_tonemap_operator_roundtrips_and_legacy_json_means_classic() {
    use panobella_core::hdr::ToneMapOperator;

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");
    let mut p = minimal_project(OutputSettingsV1::default());
    p.photometric.hdr_workflow = panobella_core::hdr::HdrWorkflow::MergeToHdr;
    p.photometric.tonemap = panobella_core::hdr::ToneMapParams {
        exposure: 0.5,
        operator: ToneMapOperator::FilmicHable,
        white_point: 8.0,
        ..Default::default()
    };
    p.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(
        loaded.photometric.tonemap.operator,
        ToneMapOperator::FilmicHable
    );
    assert_eq!(loaded.photometric.tonemap.white_point, 8.0);

    // A pre-operator project JSON must load with the classic operator.
    let mut legacy: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let tonemap = legacy["photometric"]["tonemap"].as_object_mut().unwrap();
    tonemap.remove("operator");
    tonemap.remove("white_point");
    let legacy_path = tmp.path().join("legacy.json");
    std::fs::write(&legacy_path, serde_json::to_string(&legacy).unwrap()).unwrap();
    let loaded = PanobellaProjectV1::load_json(&legacy_path).unwrap();
    assert_eq!(
        loaded.photometric.tonemap.operator,
        ToneMapOperator::Classic
    );
    assert_eq!(
        loaded.photometric.tonemap.white_point,
        panobella_core::hdr::ToneMapParams::default().white_point
    );
}

#[test]
fn project_json_roundtrips_ldr_hdr_profiles() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");

    let o = OutputSettingsV1 {
        format: "exr".to_string(),
        ldr_profile: Some("display_p3".to_string()),
        hdr_profile: Some("linear_rec2020".to_string()),
        ..Default::default()
    };
    let p = minimal_project(o);
    p.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.output.ldr_profile.as_deref(), Some("display_p3"));
    assert_eq!(loaded.output.hdr_profile.as_deref(), Some("linear_rec2020"));
}

#[test]
fn project_json_dither_defaults_off_and_roundtrips() {
    use panobella_core::dither::DitherMode;

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");

    // Absent field (historical projects) must deserialize to Off.
    let p = minimal_project(OutputSettingsV1::default());
    p.save_json(&path).unwrap();
    let json = std::fs::read_to_string(&path).unwrap();
    assert!(
        !json.contains("\"dither\""),
        "default dither should serialize as off, json={json}"
    );
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.output.dither, DitherMode::Off);

    // Explicit non-default modes round-trip through the canonical spellings.
    for (mode, spelling) in [
        (DitherMode::OrderedBayer8, "\"ordered\""),
        (DitherMode::FloydSteinberg, "\"floyd-steinberg\""),
    ] {
        let mut p = minimal_project(OutputSettingsV1::default());
        p.output.dither = mode;
        p.save_json(&path).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(
            json.contains(&format!("\"dither\": {spelling}"))
                || json.contains(&format!("\"dither\":{spelling}")),
            "expected dither spelling {spelling} in json"
        );
        let loaded = PanobellaProjectV1::load_json(&path).unwrap();
        assert_eq!(loaded.output.dither, mode);
    }

    // Unknown values are rejected at load (never silently reinterpreted).
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    v["output"]["dither"] = serde_json::Value::String("rar".into());
    let bad_path = tmp.path().join("bad.json");
    std::fs::write(&bad_path, serde_json::to_string(&v).unwrap()).unwrap();
    assert!(PanobellaProjectV1::load_json(&bad_path).is_err());
}
