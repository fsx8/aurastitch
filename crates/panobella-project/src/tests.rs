//! Tests of the project document and its helpers.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::camera_solution::{camera_solution_inputs_hash_impl, InputsHashRevision};
use super::project::default_hash_algorithm;
use super::*;

/// `camera_solution.placement` is additive and omitted when absent, so
/// solutions for metadata-free projects serialize exactly as before.
#[test]
fn camera_solution_placement_provenance_is_additive_and_roundtrips() {
    let project = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: panobella_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    let cameras = vec![
        panobella_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        };
        2
    ];

    // No placement passed: the JSON must not carry the field at all
    // (byte-identity with pre-provenance solutions).
    let plain = build_camera_solution(&project, &cameras, "test", 1.0).unwrap();
    let plain_json = serde_json::to_string(&plain).unwrap();
    assert!(!plain_json.contains("placement"), "{plain_json}");
    assert_eq!(plain.placement, None);

    // With a placement summary the field round-trips.
    let summary = panobella_core::alignment::metadata_placement::MetadataPlacementSummary {
        enabled: true,
        images_with_priors: 2,
        images_used_for_initialization: 2,
        sources: [("drone".to_string(), 2u32)].into_iter().collect(),
        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
        auto_level_applied: true,
        auto_level_mean_tilt_before_deg: 10.0,
        ..Default::default()
    };
    let provenanced =
        build_camera_solution_with_placement(&project, &cameras, "test", 1.0, Some(summary))
            .unwrap();
    assert!(provenanced.placement.is_some());
    assert!(provenanced.placement.as_ref().unwrap().auto_level_applied);
    let json = serde_json::to_string(&provenanced).unwrap();
    assert!(json.contains("auto_level_applied"), "{json}");
    let parsed: panobella_core::observations::schema::ProjectCameraSolutionV1 =
        serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, provenanced);

    // Old solutions without the field still parse (serde default None).
    let legacy: panobella_core::observations::schema::ProjectCameraSolutionV1 =
        serde_json::from_str(&plain_json).unwrap();
    assert_eq!(legacy, plain);
}

/// Fresh projects analyze/report up to 200 overlapping
/// pairs lacking control points (the desktop fallback mirrors this).
#[test]
fn cp_assistant_missing_pairs_cap_defaults_to_200() {
    let settings = ControlPointAssistantSettingsV1::default();
    assert_eq!(settings.missing_pairs_cap, 200);
    // Deserializing a project without the field picks the same default.
    let parsed: ControlPointAssistantSettingsV1 =
        serde_json::from_str("{}").expect("assistant settings from empty object");
    assert_eq!(parsed.missing_pairs_cap, 200);
}

fn tiny_image(id: u32, path: &str) -> ProjectImageV1 {
    ProjectImageV1 {
        id,
        image: ImageRef {
            path: PathBuf::from(path),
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

#[test]
fn rebasing_project_references_preserves_original_assets() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("original");
    let new = tmp.path().join("copies/nested");
    std::fs::create_dir_all(old.join("assets")).unwrap();
    // The new directory need not exist yet (Save As creates it later).
    std::fs::write(old.join("photo.png"), b"photo").unwrap();
    std::fs::write(old.join("assets/mask.png"), b"mask").unwrap();
    let mut project = fixture_project(vec![tiny_image(0, "photo.png")]);
    project.masks.insert(
        0,
        MaskRefV1 {
            path: "assets/mask.png".into(),
            content_hash: None,
            width: None,
            height: None,
        },
    );
    project.seam_constraints = Some(SeamConstraintsV1 {
        canvas_width: 2,
        canvas_height: 1,
        layer: SeamConstraintLayerRefV1 {
            path: "assets/offline-pins.png".into(),
            content_hash: None,
            width: None,
            height: None,
        },
        image_map: None,
    });
    project.color_management.ocio_config = Some("assets/color.ocio".into());
    project.patches.push(panobella_core::patch::Patch::new(
        "patch".into(),
        "patch".into(),
        panobella_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 2,
            height: 1,
        },
        serde_json::from_value(serde_json::json!({
            "type": "external_layer", "rgb_path": "assets/layer.png",
            "alpha_path": "assets/alpha.png"
        }))
        .unwrap(),
    ));
    rebase_project_asset_paths(&mut project, &old, &new);
    std::fs::create_dir_all(&new).unwrap();
    assert_eq!(
        std::fs::read(new.join(&project.images[0].image.path)).unwrap(),
        b"photo"
    );
    assert_eq!(
        std::fs::read(new.join(&project.masks[&0].path)).unwrap(),
        b"mask"
    );
    // Bringing offline assets back must recover the SAME references.
    std::fs::write(old.join("assets/offline-pins.png"), b"pins").unwrap();
    std::fs::write(old.join("assets/color.ocio"), b"color").unwrap();
    std::fs::write(old.join("assets/layer.png"), b"layer").unwrap();
    std::fs::write(old.join("assets/alpha.png"), b"alpha").unwrap();
    assert_eq!(
        std::fs::read(new.join(&project.seam_constraints.unwrap().layer.path)).unwrap(),
        b"pins"
    );
    assert_eq!(
        std::fs::read(new.join(project.color_management.ocio_config.unwrap())).unwrap(),
        b"color"
    );
    let panobella_core::patch::PatchSource::ExternalLayer {
        rgb_path,
        alpha_path,
        ..
    } = &project.patches[0].source
    else {
        panic!("external layer")
    };
    assert_eq!(std::fs::read(new.join(rgb_path)).unwrap(), b"layer");
    assert_eq!(
        std::fs::read(new.join(alpha_path.as_ref().unwrap())).unwrap(),
        b"alpha"
    );
}

/// `output.blend_planes` is skip-at-default, so legacy JSON
/// (and default projects) never carry the field — byte-identical
/// round-trip — while an explicitly enabled project round-trips the flag.
fn blend_planes_project(blend_planes: bool, format: &str) -> PanobellaProjectV1 {
    let output = OutputSettingsV1 {
        format: format.to_string(),
        blend_planes,
        ..Default::default()
    };
    PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: panobella_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output,
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

#[test]
fn blend_planes_default_is_off_and_absent_from_serialized_json() {
    let project = blend_planes_project(false, "tiff16");
    assert!(!project.output.blend_planes);
    let json = serde_json::to_string(&project).unwrap();
    assert!(
        !json.contains("blend_planes"),
        "skip-at-default violated: {json}"
    );
    // Legacy JSON (no field at all) parses with the default.
    let parsed: PanobellaProjectV1 =
        serde_json::from_str(&json).expect("legacy JSON without the field parses");
    assert!(!parsed.output.blend_planes);
}

#[test]
fn blend_planes_enabled_roundtrips() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");
    let project = blend_planes_project(true, "tiff16");
    project.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(loaded.output.blend_planes);
    let json = serde_json::to_string(&project).unwrap();
    assert!(json.contains("\"blend_planes\":true"), "{json}");
}

// ---- per-image Blend Priority ----

#[test]
fn blend_priority_default_is_neutral_100_and_skipped_in_json() {
    let project = blend_planes_project(false, "png");
    assert_eq!(project.images[0].blend_priority, 100);
    let json = serde_json::to_string(&project).unwrap();
    assert!(
        !json.contains("blend_priority"),
        "skip-at-default violated: {json}"
    );
    // Older projects without the field deserialize to the neutral default.
    let parsed: PanobellaProjectV1 =
        serde_json::from_str(&json).expect("legacy JSON without the field parses");
    assert_eq!(parsed.images[0].blend_priority, 100);
    // And the neutral default still round-trips byte-identically.
    let reparsed = serde_json::to_string(&parsed).unwrap();
    assert_eq!(json, reparsed);
}

#[test]
fn blend_priority_non_default_roundtrips() {
    let mut project = blend_planes_project(false, "png");
    project.images[0].blend_priority = 150;
    project.images[1].blend_priority = 0;
    let json = serde_json::to_string(&project).unwrap();
    assert!(json.contains("\"blend_priority\":150"), "{json}");
    assert!(json.contains("\"blend_priority\":0"), "{json}");
    // The neutral image stays skipped.
    assert_eq!(json.matches("blend_priority").count(), 2, "{json}");
    let parsed: PanobellaProjectV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.images[0].blend_priority, 150);
    assert_eq!(parsed.images[1].blend_priority, 0);
    // Legacy project files (pre-field) carry no key at all.
    let legacy = r#"{"version":1,"images":[]}"#;
    let empty: PanobellaProjectV1 = serde_json::from_str(legacy).unwrap();
    assert!(empty.images.is_empty());
}

#[test]
fn validate_rejects_out_of_range_blend_priority() {
    // Same 0..=10000 contract the IPC edit surface enforces (neutral 100):
    // a hand-edited project outside the range fails validation instead of
    // producing an unbounded crossfade share factor.
    let mut project = blend_planes_project(false, "png");
    project.images[0].blend_priority = 10001;
    let err = project.validate_basic().unwrap_err();
    assert!(
        format!("{err:#}").contains("blend_priority must be within 0..=10000"),
        "{err:#}"
    );
    // The cap itself is accepted.
    project.images[0].blend_priority = 10000;
    project.validate_basic().expect("10000 is the accepted cap");
}

#[test]
fn validate_rejects_blend_planes_with_dng_output() {
    let project = blend_planes_project(true, "dng");
    let err = project.validate_basic().unwrap_err().to_string();
    assert!(
        err.contains("not available for DNG output"),
        "unexpected error: {err}"
    );
    // TIFF-family (and every other whitelisted format) with the flag
    // stays valid.
    for format in [
        "tiff16", "tiff16f", "tiff32f", "png", "png16", "jpg", "jpeg", "exr", "jxl", "jxl16", "jp2",
    ] {
        assert!(
            blend_planes_project(true, format).validate_basic().is_ok(),
            "blend_planes with {format} must validate"
        );
    }
    // DNG *without* the flag stays valid (historical behavior).
    assert!(blend_planes_project(false, "dng").validate_basic().is_ok());
}

#[test]
fn legacy_project_migrates_to_panobella_project_v1() {
    let legacy = panobella_core::project::ProjectV1 {
        version: 1,
        inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
        stitch_params: panobella_core::types::StitchParams {
            feature_detector: panobella_core::types::FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: panobella_core::types::Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        },
        hdr_brackets: None,
    };
    let p = PanobellaProjectV1::from_legacy_project_v1(&legacy);
    assert_eq!(p.version, 1);
    assert_eq!(p.images.len(), 2);
    assert_eq!(
        p.editor.projection,
        panobella_core::types::Projection::Spherical
    );
}

#[test]
fn project_save_is_deterministic() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");
    let p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            ProjectImageV1 {
                id: 0,
                image: ImageRef {
                    path: PathBuf::from("b.png"),
                    content_hash: Some("h2".into()),
                    hash_algorithm: default_hash_algorithm(),
                    hash_mtime: Some(1),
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
            ProjectImageV1 {
                id: 1,
                image: ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: Some("h1".into()),
                    hash_algorithm: default_hash_algorithm(),
                    hash_mtime: Some(2),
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
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState {
            output_width: 10,
            output_height: 5,
            ..panobella_core::panorama::EditorState::default()
        },
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
        straighten_constraints: None,
    };
    p.save_json(&path).unwrap();
    let a = std::fs::read_to_string(&path).unwrap();
    p.save_json(&path).unwrap();
    let b = std::fs::read_to_string(&path).unwrap();
    assert_eq!(a, b);
    assert!(a.contains("\"id\": 0"));
    assert!(a.contains("\"id\": 1"));
}

#[test]
fn project_color_management_roundtrips() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");
    let mut p = PanobellaProjectV1::from_legacy_project_v1(&panobella_core::project::ProjectV1 {
        version: 1,
        inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
        stitch_params: panobella_core::types::StitchParams {
            feature_detector: panobella_core::types::FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: panobella_core::types::Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        },
        hdr_brackets: None,
    });
    p.color_management = ColorManagementSettingsV1 {
        enabled: true,
        ocio_config: Some("config.ocio".to_string()),
        display: "sRGB".to_string(),
        view: "ACES 1.0 SDR-video".to_string(),
    };
    p.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert!(loaded.color_management.enabled);
    assert_eq!(loaded.color_management.display, "sRGB");
    assert_eq!(loaded.color_management.view, "ACES 1.0 SDR-video");
    assert_eq!(
        loaded.color_management.ocio_config.as_deref(),
        Some("config.ocio")
    );
}

#[test]
fn project_annotations_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");

    let mut p = PanobellaProjectV1::from_legacy_project_v1(&panobella_core::project::ProjectV1 {
        version: 1,
        inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
        stitch_params: panobella_core::types::StitchParams {
            feature_detector: panobella_core::types::FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: panobella_core::types::Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        },
        hdr_brackets: None,
    });

    p.editor_ui.annotations = crate::annotations::AnnotationDocumentV1 {
        version: 1,
        layers: vec![crate::annotations::AnnotationLayerV1 {
            id: "layer0".to_string(),
            name: "Review".to_string(),
            visible: true,
            locked: false,
            annotations: vec![crate::annotations::AnnotationV1 {
                id: "ann0".to_string(),
                label: "".to_string(),
                geometry: crate::annotations::AnnotationGeometryV1::Marker {
                    space: crate::annotations::AnnotationSpaceV1::OutputUv,
                    anchor: [0.1, 0.2],
                },
                style: Default::default(),
            }],
        }],
        deleted_annotation_ids: vec![],
        deleted_layer_ids: vec![],
    };

    p.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.editor_ui.annotations.version, 1);
    assert_eq!(loaded.editor_ui.annotations.layers.len(), 1);
    assert_eq!(loaded.editor_ui.annotations.layers[0].annotations.len(), 1);
    assert_eq!(
        loaded.editor_ui.annotations.layers[0].annotations[0].id,
        "ann0"
    );
}

#[test]
fn template_hdr_workflow_and_tonemap_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("t.json");

    let t = TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "HDR Template".to_string(),
        description: Some("test".to_string()),
        created_at: "2026-02-26T00:00:00Z".to_string(),
        settings: TemplateSettingsV1 {
            photometric: PhotometricSettingsV1 {
                hdr_workflow: panobella_core::hdr::HdrWorkflow::MergeToHdr,
                tonemap: panobella_core::hdr::ToneMapParams {
                    exposure: 1.0,
                    contrast: 1.5,
                    saturation: 0.8,
                    gamma: 2.2,
                    ..Default::default()
                },
                ..Default::default()
            },
            output: OutputSettingsV1 {
                format: "exr".to_string(),
                ldr_profile: None,
                hdr_profile: None,
                colorspace: "linear".to_string(),
                input_assume: "srgb".to_string(),
                stereo_layout: "separate".to_string(),
                dither: Default::default(),

                blend_planes: false,
                hdr_blend_planes: false,
            },
            color_management: ColorManagementSettingsV1::default(),
            editor: panobella_core::panorama::EditorState::default(),
            stitch_mode: Default::default(),
            planar: Default::default(),
            optimize: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: BTreeMap::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            rig: None,
            stereo: None,
            sequence: None,
        },
    };

    t.save_json(&path).unwrap();
    let loaded = TemplateV1::load_json(&path).unwrap();
    assert_eq!(
        loaded.settings.photometric.hdr_workflow,
        panobella_core::hdr::HdrWorkflow::MergeToHdr
    );
    assert_eq!(loaded.settings.photometric.tonemap.exposure, 1.0);
    assert_eq!(loaded.settings.photometric.tonemap.contrast, 1.5);
    assert_eq!(loaded.settings.output.format, "exr");
    assert_eq!(loaded.settings.output.colorspace, "linear");
}

/// Batch Builder wizard "Empty template" option: `TemplateV1::empty_default`
/// is a valid, deterministic settings-only template that round-trips through
/// save/load unchanged and applies as a pure default-settings project.
#[test]
fn empty_default_template_is_valid_and_deterministic() {
    let t = TemplateV1::empty_default();
    assert_eq!(t.version, 1);
    assert!(t.settings.rig.is_none());
    assert!(t.settings.optimize.is_none());
    assert!(t.settings.lens_groups.is_empty());
    assert!(t.settings.response_curves.is_empty());
    assert_eq!(t.settings.output.format, "png");
    assert_eq!(t.settings.stitch_mode, Default::default());

    // Deterministic: the constructor is not wall-clock dependent.
    let again = TemplateV1::empty_default();
    let json_a = serde_json::to_vec_pretty(&t).unwrap();
    let json_b = serde_json::to_vec_pretty(&again).unwrap();
    assert_eq!(json_a, json_b);

    // Round-trips through the same load path a template file uses.
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("empty.json");
    t.save_json(&path).unwrap();
    let loaded = TemplateV1::load_json(&path).unwrap();
    // TemplateV1 does not derive PartialEq (it embeds core editor state);
    // canonical JSON equality is the same contract save/load uses.
    assert_eq!(
        serde_json::to_value(&loaded).unwrap(),
        serde_json::to_value(&t).unwrap()
    );

    // Applying the settings to a project is a pure defaults application:
    // the project still validates (the same validation generated batch
    // projects undergo in build_project_from_template).
    let mut project = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    project.photometric.response = "srgb".to_string();
    t.settings.apply_to_project(&mut project);
    project
        .validate_basic()
        .expect("empty-template project validates");
}

/// Template saves must go through the atomic write path
/// (project_fs::write_file_atomic): byte-identical output to a direct
/// serialization, replace-on-save must keep the same bytes, and no
/// temp-file litter may survive a successful save.
#[test]
fn template_save_json_is_atomic_and_byte_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested").join("t.json");
    let t = TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "Atomic Template".to_string(),
        description: None,
        created_at: "2026-10-14T00:00:00Z".to_string(),
        settings: TemplateSettingsV1 {
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1 {
                format: "png".to_string(),
                ldr_profile: None,
                hdr_profile: None,
                colorspace: "srgb".to_string(),
                input_assume: "srgb".to_string(),
                stereo_layout: "separate".to_string(),
                dither: Default::default(),

                blend_planes: false,
                hdr_blend_planes: false,
            },
            color_management: ColorManagementSettingsV1::default(),
            editor: panobella_core::panorama::EditorState::default(),
            stitch_mode: Default::default(),
            planar: Default::default(),
            optimize: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: BTreeMap::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            rig: None,
            stereo: None,
            sequence: None,
        },
    };
    t.save_json(&path).unwrap();

    // Byte-identity: the atomic path writes exactly the same bytes a
    // direct serialization produces.
    let expected = serde_json::to_vec_pretty(&t).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), expected);

    // Re-saving over an existing file (atomic replace) keeps the bytes.
    t.save_json(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), expected);

    // No temp-file litter survives a successful save.
    let litter: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "tmp").unwrap_or(false))
        .collect();
    assert!(litter.is_empty(), "temp files left behind: {litter:?}");
}

#[test]
fn template_roundtrips_stereo_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("stereo_template.json");

    let t = TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "Stereo Template".to_string(),
        description: None,
        created_at: "2026-03-08T00:00:00Z".to_string(),
        settings: TemplateSettingsV1 {
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1 {
                format: "png".to_string(),
                ldr_profile: None,
                hdr_profile: None,
                colorspace: "srgb".to_string(),
                input_assume: "srgb".to_string(),
                stereo_layout: "ou".to_string(),
                dither: Default::default(),

                blend_planes: false,
                hdr_blend_planes: false,
            },
            color_management: ColorManagementSettingsV1::default(),
            editor: panobella_core::panorama::EditorState::default(),
            stitch_mode: Default::default(),
            planar: Default::default(),
            optimize: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: BTreeMap::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            rig: None,
            stereo: Some(StereoSettingsV1 {
                enabled: true,
                baseline_m: 0.064,
                left_slot_id: "left".to_string(),
                right_slot_id: "right".to_string(),
                convergence: StereoConvergenceV1 {
                    mode: "toe_in".to_string(),
                    distance_m: Some(4.0),
                    yaw_offset_deg: None,
                },
                lock_seams_across_eyes: true,
            }),
            sequence: None,
        },
    };

    t.save_json(&path).unwrap();
    let loaded = TemplateV1::load_json(&path).unwrap();
    let stereo = loaded.settings.stereo.as_ref().expect("stereo settings");
    assert!(stereo.enabled);
    assert_eq!(stereo.baseline_m, 0.064);
    assert_eq!(stereo.convergence.mode, "toe_in");
    assert_eq!(stereo.convergence.distance_m, Some(4.0));
    assert!(stereo.lock_seams_across_eyes);
    assert_eq!(loaded.settings.output.stereo_layout, "ou");
}

#[test]
fn template_roundtrips_image_camera_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("camera_override_template.json");

    let t = TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "Camera Override Template".to_string(),
        description: None,
        created_at: "2026-03-10T00:00:00Z".to_string(),
        settings: TemplateSettingsV1 {
            photometric: PhotometricSettingsV1::default(),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            editor: panobella_core::panorama::EditorState::default(),
            stitch_mode: Default::default(),
            planar: Default::default(),
            optimize: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: BTreeMap::from([(
                1,
                crate::camera_db::CameraMetadataOverrideV1 {
                    camera_make: Some("Custom".to_string()),
                    camera_model: Some("ProtoCam".to_string()),
                    lens_name: None,
                    sensor_width_mm: Some(44.0),
                    sensor_height_mm: Some(33.0),
                },
            )]),
            lens_group_camera_overrides: BTreeMap::new(),
            rig: None,
            stereo: None,
            sequence: None,
        },
    };

    t.save_json(&path).unwrap();
    let loaded = TemplateV1::load_json(&path).unwrap();
    assert_eq!(loaded.settings.image_camera_overrides.len(), 1);
    assert_eq!(
        loaded
            .settings
            .image_camera_overrides
            .get(&1)
            .and_then(|value| value.camera_model.as_deref()),
        Some("ProtoCam")
    );
}

#[test]
fn project_roundtrips_all_projections_and_projection_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let legacy = panobella_core::project::ProjectV1 {
        version: 1,
        inputs: vec![PathBuf::from("a.png"), PathBuf::from("b.png")],
        stitch_params: panobella_core::types::StitchParams {
            feature_detector: panobella_core::types::FeatureDetector::Akaze,
            confidence_threshold: 0.8,
            projection: panobella_core::types::Projection::Spherical,
            blend_strength: 5.0,
            force: true,
            allow_fisheye: false,
            fisheye_output_fov_deg: None,
            preview_max_dimension: None,
            control_points: None,
            exposure_comp: Default::default(),
            white_balance: Default::default(),
            per_image_white_balance: Default::default(),
            vignetting: Default::default(),
            exposure_group_ids: Default::default(),
            white_balance_group_ids: Default::default(),
            vignette_group_ids: Default::default(),
            hdr_workflow: Default::default(),
            tonemap: Default::default(),
            raw_preprocess: Default::default(),
            viewpoint_plane_axis: "z".to_string(),
        },
        hdr_brackets: None,
    };

    let projections = [
        panobella_core::types::Projection::Spherical,
        panobella_core::types::Projection::Cylindrical,
        panobella_core::types::Projection::Mercator,
        panobella_core::types::Projection::TransverseEquirectangular,
        panobella_core::types::Projection::TransverseCylindrical,
        panobella_core::types::Projection::TransverseMercator,
        panobella_core::types::Projection::Rectilinear,
        panobella_core::types::Projection::CircularFisheye,
        panobella_core::types::Projection::FullframeFisheye,
        panobella_core::types::Projection::Vedutismo,
        panobella_core::types::Projection::TransverseVedutismo,
        panobella_core::types::Projection::Stereographic,
        panobella_core::types::Projection::StereographicDown,
    ];

    for (i, proj) in projections.iter().copied().enumerate() {
        let mut p = PanobellaProjectV1::from_legacy_project_v1(&legacy);
        p.editor.projection = proj;
        p.editor.projection_settings.equirectangular_compression = 0.25;
        p.editor.projection_settings.cylindrical_compression = 0.5;
        p.editor.projection_settings.mercator_compression = 0.75;
        p.editor.projection_settings.vedutismo_compression = 1.0;

        let path = tmp.path().join(format!("p_{i}.json"));
        p.save_json(&path).unwrap();
        let loaded = PanobellaProjectV1::load_json(&path).unwrap();
        assert_eq!(loaded.editor.projection, proj);
        assert!(
            (loaded
                .editor
                .projection_settings
                .equirectangular_compression
                - 0.25)
                .abs()
                < 1e-12
        );
        assert!((loaded.editor.projection_settings.cylindrical_compression - 0.5).abs() < 1e-12);
        assert!((loaded.editor.projection_settings.mercator_compression - 0.75).abs() < 1e-12);
        assert!((loaded.editor.projection_settings.vedutismo_compression - 1.0).abs() < 1e-12);
    }
}

#[test]
fn template_roundtrips_projection_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("t.json");
    let mut editor = panobella_core::panorama::EditorState {
        projection: panobella_core::types::Projection::Mercator,
        ..Default::default()
    };
    editor.projection_settings.mercator_compression = 0.5;

    let t = TemplateV1 {
        version: 1,
        app_version_min: "0.0.0".to_string(),
        name: "Proj Template".to_string(),
        description: None,
        created_at: "2026-03-04T00:00:00Z".to_string(),
        settings: TemplateSettingsV1 {
            photometric: Default::default(),
            output: Default::default(),
            color_management: Default::default(),
            editor,
            stitch_mode: Default::default(),
            planar: Default::default(),
            optimize: None,
            sequence: None,
            control_point_assistant: Default::default(),
            lens_groups: Vec::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: BTreeMap::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            rig: None,
            stereo: None,
        },
    };

    t.save_json(&path).unwrap();
    let loaded = TemplateV1::load_json(&path).unwrap();
    assert_eq!(
        loaded.settings.editor.projection,
        panobella_core::types::Projection::Mercator
    );
    assert!(
        (loaded
            .settings
            .editor
            .projection_settings
            .mercator_compression
            - 0.5)
            .abs()
            < 1e-12
    );
}

#[test]
fn sequence_lock_policy_disables_selected_optimize_flags() {
    let mut opt = ProjectOptimizeV1 {
        optimize_poses: true,
        fixed_images: vec![0, 2, 3],
        optimize_lens: true,
        optimize_distortion: true,
        optimize_principal_point: true,
        optimize_shift: true,
        optimize_viewpoint: true,
        optimize_rolling_shutter: true,
        ..Default::default()
    };
    let policy = SequenceLockPolicyV1 {
        lock_poses: true,
        lock_lens: true,
        lock_distortion: false,
        lock_principal_point: true,
        lock_shift: false,
        lock_viewpoint: true,
        lock_rolling_shutter: true,
    };
    policy.apply_to_optimize(&mut opt);

    assert!(!opt.optimize_poses);
    assert!(opt.fixed_images.is_empty());
    assert!(!opt.optimize_lens);
    assert!(opt.optimize_distortion);
    assert!(!opt.optimize_principal_point);
    assert!(opt.optimize_shift);
    assert!(!opt.optimize_viewpoint);
    assert!(!opt.optimize_rolling_shutter);
}

#[test]
fn validate_rejects_noncontiguous_ids_and_unknown_masks() {
    let bad = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            ProjectImageV1 {
                id: 5,
                image: ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: None,
                    hash_algorithm: default_hash_algorithm(),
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
            ProjectImageV1 {
                id: 6,
                image: ImageRef {
                    path: PathBuf::from("b.png"),
                    content_hash: None,
                    hash_algorithm: default_hash_algorithm(),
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
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::from_iter([(
            99u32,
            MaskRefV1 {
                path: PathBuf::from("m.png"),
                content_hash: None,
                width: None,
                height: None,
            },
        )]),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState {
            output_width: 10,
            output_height: 5,
            ..panobella_core::panorama::EditorState::default()
        },
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
        straighten_constraints: None,
    };
    let err = bad.validate_basic().unwrap_err();
    let s = format!("{err:#}");
    assert!(
        s.contains("id == index") || s.contains("mask references unknown image id"),
        "{s}"
    );
}

#[test]
fn editor_ui_defaults_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("p.json");
    let p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.editor_ui.overlays.grid_density, 3);
    assert_eq!(
        loaded.editor_ui.detail_viewer.mode,
        DetailViewerModeV1::Zoom
    );
    assert_eq!(
        loaded.editor_ui.post_process.preview_mode,
        EditorPreviewModeV1::DisplayReferred
    );
}

#[test]
fn editor_ui_post_process_preview_mode_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("post-process.project.json");
    let mut p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.editor_ui.post_process.preview_mode = EditorPreviewModeV1::TrueHdr;
    p.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(
        loaded.editor_ui.post_process.preview_mode,
        EditorPreviewModeV1::TrueHdr
    );
}

#[test]
fn validate_rejects_invalid_editor_ui_values() {
    let mut p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.editor_ui.overlays.grid_density = 0;
    let err = p.validate_basic().unwrap_err();
    assert!(format!("{err:#}").contains("grid_density"));
}

#[test]
fn lens_profile_sync_applies_when_unlocked_and_out_of_date() {
    let mut p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: vec![panobella_core::lens::LensGroup {
            id: "g1".to_string(),
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams {
                fx: 100.0,
                fy: 100.0,
                cx: 0.0,
                cy: 0.0,
                k1: 0.0,
                k2: 0.0,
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
        }],
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: vec![crate::lens_profiles::LensProfileV1 {
            version: 1,
            id: "p1".to_string(),
            name: "Profile".to_string(),
            created_at: None,
            updated_at: None,
            tags: Vec::new(),
            source: crate::lens_profiles::LensProfileSourceV1::Manual,
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams {
                fx: 200.0,
                fy: 201.0,
                cx: 10.0,
                cy: 11.0,
                k1: 0.1,
                k2: 0.0,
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
        }],
        lens_profile_bindings: BTreeMap::from_iter([(
            "g1".to_string(),
            crate::lens_profiles::LensGroupProfileBindingV1 {
                profile_id: "p1".to_string(),
                locked: false,
                applied_payload_hash: None,
            },
        )]),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    p.sync_lens_profile_bindings();
    let g = p.lens_groups.iter().find(|g| g.id == "g1").unwrap();
    assert_eq!(g.params.fx, 200.0);
    let h = p
        .lens_profiles
        .iter()
        .find(|x| x.id == "p1")
        .unwrap()
        .payload_hash()
        .unwrap();
    assert_eq!(
        p.lens_profile_bindings
            .get("g1")
            .unwrap()
            .applied_payload_hash
            .as_deref(),
        Some(h.as_str())
    );
}

#[test]
fn lens_profile_sync_does_not_apply_when_locked() {
    let mut p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: vec![panobella_core::lens::LensGroup {
            id: "g1".to_string(),
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams {
                fx: 100.0,
                fy: 100.0,
                cx: 0.0,
                cy: 0.0,
                k1: 0.0,
                k2: 0.0,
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
        }],
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: vec![crate::lens_profiles::LensProfileV1 {
            version: 1,
            id: "p1".to_string(),
            name: "Profile".to_string(),
            created_at: None,
            updated_at: None,
            tags: Vec::new(),
            source: crate::lens_profiles::LensProfileSourceV1::Manual,
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams {
                fx: 200.0,
                fy: 200.0,
                cx: 0.0,
                cy: 0.0,
                k1: 0.0,
                k2: 0.0,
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
        }],
        lens_profile_bindings: BTreeMap::from_iter([(
            "g1".to_string(),
            crate::lens_profiles::LensGroupProfileBindingV1 {
                profile_id: "p1".to_string(),
                locked: true,
                applied_payload_hash: None,
            },
        )]),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    p.sync_lens_profile_bindings();
    let g = p.lens_groups.iter().find(|g| g.id == "g1").unwrap();
    assert_eq!(g.params.fx, 100.0);
    assert!(p
        .lens_profile_bindings
        .get("g1")
        .unwrap()
        .applied_payload_hash
        .is_none());
}

#[test]
fn stereo_enabled_requires_rig() {
    let p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: panobella_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        stereo: Some(StereoSettingsV1 {
            enabled: true,
            ..Default::default()
        }),
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    let err = p.validate_basic().unwrap_err();
    let s = err.to_string();
    assert!(
        s.contains("requires a rig") || s.contains("project.rig"),
        "{s}"
    );
}

#[test]
fn stereo_enabled_validates_left_right_slots_and_instances() {
    let rig = ProjectRigV1 {
        version: 1,
        name: "stereo".to_string(),
        slots: vec![
            RigSlotV1 {
                id: "left".to_string(),
                label: "Left".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
            RigSlotV1 {
                id: "right".to_string(),
                label: "Right".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec![RigInstanceV1 {
            id: "cap0".to_string(),
            slots: BTreeMap::from_iter([("left".to_string(), 0u32), ("right".to_string(), 1u32)]),
        }],
    };

    let p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: panobella_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: Some(rig),
        stereo: Some(StereoSettingsV1 {
            enabled: true,
            baseline_m: 0.064,
            left_slot_id: "left".to_string(),
            right_slot_id: "right".to_string(),
            convergence: StereoConvergenceV1::default(),
            lock_seams_across_eyes: true,
        }),
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    p.validate_basic().unwrap();
}

#[test]
fn rig_validation_rejects_duplicate_slot_ids() {
    let rig = ProjectRigV1 {
        version: 1,
        name: "r".to_string(),
        slots: vec![
            RigSlotV1 {
                id: "s0".to_string(),
                label: "".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
            RigSlotV1 {
                id: "s0".to_string(),
                label: "".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec![RigInstanceV1 {
            id: "i0".to_string(),
            slots: BTreeMap::new(),
        }],
    };
    let err = rig.validate_basic(2).unwrap_err();
    assert!(err.to_string().contains("duplicate rig slot id"));
}

#[test]
fn rig_validation_rejects_duplicate_image_assignment() {
    let rig = ProjectRigV1 {
        version: 1,
        name: "r".to_string(),
        slots: vec![
            RigSlotV1 {
                id: "s0".to_string(),
                label: "".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
            RigSlotV1 {
                id: "s1".to_string(),
                label: "".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec![RigInstanceV1 {
            id: "i0".to_string(),
            slots: BTreeMap::from_iter([("s0".to_string(), 0u32), ("s1".to_string(), 0u32)]),
        }],
    };
    let err = rig.validate_basic(2).unwrap_err();
    assert!(err.to_string().contains("more than once"));
}

#[test]
fn project_roundtrips_response_curves_and_assignments() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("curve_project.json");
    let mut curve = panobella_core::hdr::ResponseCurveAssetV1::identity("curve-a", "Curve A");
    curve.camera_model_key = Some("canon::eos-r5".to_string());
    curve.provenance.tool_version = "0.1.0".to_string();
    curve.refresh_content_hash();

    let project = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: vec![curve.clone()],
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: BTreeMap::from([(
            0u32,
            panobella_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: "curve-a".to_string(),
            },
        )]),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    project.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(loaded.response_curves, vec![curve]);
    assert_eq!(
        loaded.image_response_curves.get(&0),
        Some(&panobella_core::hdr::ResponseCurveSelectionV1::Explicit {
            asset_id: "curve-a".to_string()
        })
    );
}

#[test]
fn effective_response_curve_resolution_prefers_image_then_lens_group_then_auto() {
    let mut auto_curve =
        panobella_core::hdr::ResponseCurveAssetV1::identity("auto-curve", "Auto Curve");
    auto_curve.camera_model_key = Some("nikon::z8".to_string());
    auto_curve.refresh_content_hash();
    let explicit_curve =
        panobella_core::hdr::ResponseCurveAssetV1::identity("explicit-curve", "Explicit Curve");
    let mut project = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: vec![auto_curve.clone(), explicit_curve.clone()],
        lens_group_response_curves: BTreeMap::from([(
            "lg0".to_string(),
            panobella_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: explicit_curve.id.clone(),
            },
        )]),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    project.images[0].lens_group_id = Some("lg0".to_string());
    project.images[0].exif = Some(panobella_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Nikon".to_string()),
        model_name: Some("Z8".to_string()),
        ..Default::default()
    });

    assert_eq!(
        project
            .effective_response_curve_asset_for_image(0)
            .map(|curve| curve.id.as_str()),
        Some("explicit-curve")
    );

    project
        .image_response_curves
        .insert(0, panobella_core::hdr::ResponseCurveSelectionV1::Linear);
    assert!(project
        .effective_response_curve_asset_for_image(0)
        .is_none());

    project
        .image_response_curves
        .insert(0, panobella_core::hdr::ResponseCurveSelectionV1::Auto);
    project.lens_group_response_curves.clear();
    assert_eq!(
        project
            .effective_response_curve_asset_for_image(0)
            .map(|curve| curve.id.as_str()),
        Some("auto-curve")
    );
}

#[test]
fn template_apply_preserves_explicit_image_curve_and_skips_missing_assets_when_copy_disabled() {
    let existing_curve = panobella_core::hdr::ResponseCurveAssetV1::identity("curve-a", "Curve A");
    let template_curve = panobella_core::hdr::ResponseCurveAssetV1::identity("curve-b", "Curve B");
    let mut project = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: vec![existing_curve.clone()],
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::from([(
            0u32,
            panobella_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: existing_curve.id.clone(),
            },
        )]),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    let settings = TemplateSettingsV1 {
        stitch_mode: Default::default(),
        planar: Default::default(),
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        optimize: None,
        control_point_assistant: Default::default(),
        lens_groups: Vec::new(),
        response_curves: vec![template_curve.clone()],
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::from([(
            0u32,
            panobella_core::hdr::ResponseCurveSelectionV1::Explicit {
                asset_id: template_curve.id.clone(),
            },
        )]),
        response_curve_behavior: TemplateResponseCurveBehaviorV1 {
            copy_assets: false,
            apply_lens_group_assignments: true,
            apply_image_assignments: true,
        },
        image_camera_overrides: BTreeMap::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        rig: None,
        stereo: None,
        sequence: None,
    };

    settings.apply_to_project(&mut project);

    assert_eq!(project.response_curves, vec![existing_curve]);
    assert_eq!(
        project.image_response_curves.get(&0),
        Some(&panobella_core::hdr::ResponseCurveSelectionV1::Explicit {
            asset_id: "curve-a".to_string()
        })
    );
}

#[test]
fn estimate_response_curve_for_bracket_id_is_preview_only() {
    let tmp = tempfile::tempdir().unwrap();
    let img_a = tmp.path().join("a.png");
    let img_b = tmp.path().join("b.png");
    image::RgbImage::from_fn(8, 1, |x, _| {
        let value = (((x + 1) as f32 / 9.0).sqrt() * 255.0) as u8;
        image::Rgb([value, value, value])
    })
    .save(&img_a)
    .unwrap();
    image::RgbImage::from_fn(8, 1, |x, _| {
        let value = ((((x + 1) as f32 / 9.0) * 2.0).clamp(0.0, 1.0).sqrt() * 255.0) as u8;
        image::Rgb([value, value, value])
    })
    .save(&img_b)
    .unwrap();

    let mut project = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    for (idx, image) in project.images.iter_mut().enumerate() {
        image.bracket_id = Some("br-1".to_string());
        image.exposure_value = Some(if idx == 0 { 1.0 } else { 2.0 });
        image.exif = Some(panobella_core::exif::ExifSummary {
            has_exif: true,
            make_name: Some("Sony".to_string()),
            model_name: Some("A7C".to_string()),
            ..Default::default()
        });
    }
    let before = project.clone();

    let estimate = project
        .estimate_response_curve_for_bracket_id(
            tmp.path(),
            "br-1",
            Some("dataset://preview"),
            "0.1.0",
        )
        .unwrap();

    assert_eq!(project.response_curves, before.response_curves);
    assert_eq!(project.image_response_curves, before.image_response_curves);
    assert!(estimate.asset.id.starts_with("response-curve::sony::a7c::"));
}

#[test]
fn estimate_response_curve_for_bracket_id_rejects_mixed_camera_models() {
    let tmp = tempfile::tempdir().unwrap();
    let img_a = tmp.path().join("a.png");
    let img_b = tmp.path().join("b.png");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([64, 64, 64, 255]))
        .save(&img_a)
        .unwrap();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([128, 128, 128, 255]))
        .save(&img_b)
        .unwrap();

    let mut project = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    for (idx, image) in project.images.iter_mut().enumerate() {
        image.bracket_id = Some("br-1".to_string());
        image.exposure_value = Some(if idx == 0 { 1.0 } else { 2.0 });
    }
    project.images[0].exif = Some(panobella_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Sony".to_string()),
        model_name: Some("A7C".to_string()),
        ..Default::default()
    });
    project.images[1].exif = Some(panobella_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Canon".to_string()),
        model_name: Some("R5".to_string()),
        ..Default::default()
    });

    let err = project
        .estimate_response_curve_for_bracket_id(tmp.path(), "br-1", None, "0.1.0")
        .unwrap_err();
    assert!(err.to_string().contains("mixes camera models"));

    // Ids are free numbers in the file, not positions in the list.
    project.images[1].id = 999;
    let err = project
        .estimate_response_curve_for_bracket_id(tmp.path(), "br-1", None, "0.1.0")
        .unwrap_err();
    assert!(err.to_string().contains("mixes camera models"));
}

#[test]
fn first_1mb_hash_bounds_and_prefix_match() {
    use sha2::Digest as _;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("big.bin");

    // 1 MiB + 4096 bytes: the hash must cover exactly the first 1 MiB.
    let mut bytes = vec![0u8; 1024 * 1024 + 4096];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    std::fs::write(&path, &bytes).unwrap();
    let got = compute_image_hash_first_1mb(&path).unwrap();

    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes[..1024 * 1024]);
    let want_prefix = hex::encode(hasher.finalize());
    assert_eq!(got, want_prefix, "must hash exactly the first 1 MiB");

    // A file smaller than 1 MiB hashes its full contents.
    let small = tmp.path().join("small.bin");
    std::fs::write(&small, &bytes[..12345]).unwrap();
    let got_small = compute_image_hash_first_1mb(&small).unwrap();
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes[..12345]);
    assert_eq!(got_small, hex::encode(hasher.finalize()));
}

#[test]
fn v2_full_content_hash_is_full_file_plus_length() {
    use sha2::Digest as _;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("v2.bin");

    let mut bytes = vec![0u8; 1024 * 1024 + 4096];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    std::fs::write(&path, &bytes).unwrap();
    let got = compute_image_hash_v2(&path).unwrap();

    // Reference definition: sha256 over the complete content,
    // then the hashed byte count mixed in as a little-endian u64.
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes);
    hasher.update((bytes.len() as u64).to_le_bytes());
    assert_eq!(got, hex::encode(hasher.finalize()));

    // The length term participates: a content-only digest differs.
    let mut content_only = sha2::Sha256::new();
    content_only.update(&bytes);
    assert_ne!(got, hex::encode(content_only.finalize()));

    // Deterministic across calls and stable for a re-created identical
    // file at a different path (content-only identity).
    assert_eq!(got, compute_image_hash_v2(&path).unwrap());
    let copy = tmp.path().join("v2-copy.bin");
    std::fs::write(&copy, &bytes).unwrap();
    assert_eq!(got, compute_image_hash_v2(&copy).unwrap());
}

/// The regression pin: two files sharing their first 1 MiB but
/// differing in the tail collide under the legacy v1 prefix digest —
/// asserted EQUAL on purpose — and must differ under v2 full-content
/// identity, including for a pure truncation.
#[test]
fn v2_distinguishes_tail_edits_that_v1_collides_on() {
    let tmp = tempfile::tempdir().unwrap();
    let mut bytes_a = vec![0u8; 1024 * 1024];
    bytes_a.extend_from_slice(&[7u8; 512]);
    let mut bytes_b = bytes_a.clone();
    let last = bytes_b.len() - 1;
    bytes_b[last] = bytes_b[last].wrapping_add(1);
    let a = tmp.path().join("a.bin");
    let b = tmp.path().join("b.bin");
    std::fs::write(&a, &bytes_a).unwrap();
    std::fs::write(&b, &bytes_b).unwrap();

    assert_eq!(
        compute_image_hash_first_1mb(&a).unwrap(),
        compute_image_hash_first_1mb(&b).unwrap(),
        "v1 prefix digest must collide for an identical first MiB (regression pin)"
    );
    assert_ne!(
        compute_image_hash_v2(&a).unwrap(),
        compute_image_hash_v2(&b).unwrap(),
        "v2 full-content digest must distinguish tail edits"
    );

    // Truncation: same visible prefix, one byte shorter -> v2 differs
    // even though the hashed prefix bytes are a strict subset.
    let mut bytes_trunc = bytes_a.clone();
    bytes_trunc.pop();
    let c = tmp.path().join("c.bin");
    std::fs::write(&c, &bytes_trunc).unwrap();
    assert_ne!(
        compute_image_hash_v2(&a).unwrap(),
        compute_image_hash_v2(&c).unwrap()
    );
}

/// v2 is content-agnostic bytes-wise: a RAW/DNG-shaped binary blob
/// (II* TIFF header, thumbnail strip, trailing metadata) hashes fine.
#[test]
fn v2_hashes_binary_raw_blob() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("raw.dng");
    let mut bytes = vec![0x49u8, 0x49, 0x2a, 0x00, 0x08, 0x00, 0x00, 0x00];
    bytes.extend(vec![0xa5u8; 700 * 1024]);
    std::fs::write(&path, &bytes).unwrap();
    let h = compute_image_hash_v2(&path).unwrap();
    assert_eq!(h.len(), 64);
    // Any content change (including the tail) changes the digest.
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&path, &bytes).unwrap();
    assert_ne!(h, compute_image_hash_v2(&path).unwrap());
}

/// The camera-solution fingerprint treats identity as the
/// (hash_algorithm, content_hash) pair: the same digest
/// under a different algorithm is a different identity, so the v1 -> v2
/// migration invalidates stored solutions. Images without a content hash
/// keep their historical fingerprint bytes (path-based term, no
/// algorithm).
#[test]
fn camera_solution_inputs_hash_is_sensitive_to_hash_algorithm() {
    let mut project = fixture_project(vec![tiny_image(0, "a.jpg"), tiny_image(1, "b.jpg")]);
    project.images[0].image.content_hash = Some("cafe1234".to_string());
    project.images[1].image.content_hash = Some("beef5678".to_string());
    project.images[0].image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
    project.images[1].image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();

    let base = camera_solution_inputs_hash(&project);

    // Same digest strings, v2 algorithm: different identity -> different
    // fingerprint (this is exactly what the migration refresh produces).
    project.images[0].image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
    assert_ne!(
        base,
        camera_solution_inputs_hash(&project),
        "algorithm change must invalidate the fingerprint"
    );

    // Reverting restores the base fingerprint byte-for-byte.
    project.images[0].image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
    assert_eq!(base, camera_solution_inputs_hash(&project));

    // Content-hash-less images: the algorithm field is not part of the
    // fingerprint (path term only), keeping historical bytes stable.
    let mut path_only = project.clone();
    for img in &mut path_only.images {
        img.image.content_hash = None;
        img.image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
    }
    let base_path_only = camera_solution_inputs_hash(&path_only);
    for img in &mut path_only.images {
        img.image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
    }
    assert_eq!(base_path_only, camera_solution_inputs_hash(&path_only));
}

#[test]
fn vignetting_edits_preserve_loaded_camera_solution() {
    let mut project = fixture_project(vec![tiny_image(0, "a.jpg")]);
    let poses = [panobella_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 20.0,
        lens: None,
        ca: None,
        translation: None,
    }];
    let plain = camera_solution_inputs_hash(&project);
    project.optimize = Some(ProjectOptimizeV1 {
        vignetting: "estimate".into(),
        ..Default::default()
    });
    assert_eq!(plain, camera_solution_inputs_hash(&project));
    let mut solution = build_camera_solution(&project, &poses, "fixture", 0.0).unwrap();
    let old_hash = camera_solution_inputs_hash_impl(&project, InputsHashRevision::WholeOptimize);
    assert_ne!(plain, old_hash);
    solution.inputs_hash = old_hash;
    project.camera_solution = Some(solution);
    let mut loaded =
        PanobellaProjectV1::parse_bytes(&serde_json::to_vec(&project).unwrap()).unwrap();
    assert_eq!(loaded.camera_solution.as_ref().unwrap().inputs_hash, plain);
    let optimize = loaded.optimize.as_mut().unwrap();
    optimize.vignetting_terms = 2;
    optimize.vignetting_endlimit = 0.4;
    assert_eq!(camera_solution_inputs_hash(&loaded), plain);
    loaded.optimize.as_mut().unwrap().optimize_distortion = true;
    assert_ne!(camera_solution_inputs_hash(&loaded), plain);
}

/// The embedded profile of a RAW image bends the pixels the poses were solved
/// on. Its vignetting does not, and other formats ignore the profile.
#[test]
fn embedded_lens_geometry_is_part_of_the_camera_solution_inputs() {
    let hash = camera_solution_inputs_hash;
    let old = |p: &PanobellaProjectV1| {
        camera_solution_inputs_hash_impl(p, InputsHashRevision::NoEmbeddedProfiles)
    };
    let plain = fixture_project(vec![tiny_image(0, "a.dng"), tiny_image(1, "b.dng")]);
    let with_profile = |path: &str, distortion: &[f64], vignetting: &[f64]| {
        let mut p = plain.clone();
        p.images[1].image.path = path.into();
        p.images[1].embedded_lens_profile = Some(panobella_core::raw::EmbeddedLensProfile {
            distortion: distortion.to_vec(),
            vignetting: vignetting.to_vec(),
            rectilinear_warp: None,
        });
        p
    };
    let project = with_profile("b.dng", &[0.01], &[]);
    assert_eq!(hash(&plain), old(&plain));
    assert_ne!(hash(&project), hash(&plain));
    assert_ne!(hash(&project), hash(&with_profile("b.dng", &[0.02], &[])));
    assert_eq!(
        hash(&project),
        hash(&with_profile("b.dng", &[0.01], &[0.3]))
    );
    assert_eq!(hash(&plain), hash(&with_profile("b.dng", &[], &[0.3])));
    let jpeg = with_profile("b.jpg", &[0.01], &[]);
    assert_eq!(hash(&jpeg), old(&jpeg));

    let mut denoised = project.clone();
    denoised.photometric.raw_preprocess.noise_reduction = true;
    assert_eq!(hash(&project), hash(&denoised));

    // A solution that was fresh before profiles were covered stays usable.
    let pose = panobella_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 20.0,
        lens: None,
        ca: None,
        translation: None,
    };
    let mut saved = project.clone();
    let mut solution = build_camera_solution(&saved, &[pose.clone(), pose], "t", 0.0).unwrap();
    solution.inputs_hash = old(&project);
    saved.camera_solution = Some(solution);
    let loaded = PanobellaProjectV1::parse_bytes(&serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_eq!(loaded.camera_solution.unwrap().inputs_hash, hash(&project));
}

/// Without lens groups the solve groups the images and starts the focal
/// search from their metadata; editing it must retire a stored solution,
/// while solutions saved before that was covered stay usable.
#[test]
fn inferred_lens_metadata_is_part_of_the_camera_solution_inputs() {
    type Exif = panobella_core::exif::ExifSummary;
    let plain = fixture_project(vec![tiny_image(0, "a.jpg"), tiny_image(1, "b.jpg")]);
    let hash = camera_solution_inputs_hash;
    let old = |p: &PanobellaProjectV1| {
        camera_solution_inputs_hash_impl(p, InputsHashRevision::NoLensMetadata)
    };
    assert_eq!(hash(&plain), old(&plain), "no metadata, same fingerprint");

    let mut project = plain.clone();
    for image in &mut project.images {
        image.exif = Some(Exif {
            has_exif: true,
            lens_model: Some("Lens A".into()),
            focal_length_mm: Some(24.0),
            fov_horiz_deg_35mm: Some(73.7),
            ..Default::default()
        });
    }
    let edit = |change: fn(&mut Exif)| {
        let mut edited = project.clone();
        change(edited.images[1].exif.as_mut().unwrap());
        edited
    };
    let lens = edit(|e| e.lens_model = Some("Lens B".into()));
    let focal = edit(|e| e.focal_length_mm = Some(50.0));
    let fov = edit(|e| e.fov_horiz_deg_35mm = Some(39.6));
    for edited in [&lens, &focal, &fov] {
        assert_ne!(hash(&project), hash(edited));
    }
    let unrelated = edit(|e| {
        e.lens_model = Some("LENS a".into());
        e.iso = Some(800);
    });
    assert_eq!(hash(&project), hash(&unrelated));

    // One group for all: only the starting focal is read.
    let single = |p: &PanobellaProjectV1| {
        let mut p = p.clone();
        p.optimize = Some(ProjectOptimizeV1 {
            lens_grouping: "single".into(),
            ..Default::default()
        });
        hash(&p)
    };
    assert_eq!(single(&project), single(&lens));
    assert_eq!(single(&project), single(&focal));
    assert_ne!(single(&project), single(&fov));

    // The project's own groups replace the inferred ones.
    let grouped = |p: &PanobellaProjectV1| {
        let mut p = p.clone();
        p.lens_groups = panobella_core::lens::grouping::infer_lens_groups(
            &[(40, 30); 2],
            &[None, None],
            &Default::default(),
        )
        .0;
        (hash(&p), old(&p))
    };
    assert_eq!(grouped(&project), grouped(&fov));
    assert_eq!(grouped(&project).0, grouped(&project).1);

    // Saving and loading keeps the fingerprint, and a solution that was
    // fresh under the old one is carried over instead of solved again.
    let poses = vec![
        panobella_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 20.0,
            lens: None,
            ca: None,
            translation: None,
        };
        2
    ];
    let reload = |p: &PanobellaProjectV1, inputs_hash: String| {
        let mut p = p.clone();
        let mut solution = build_camera_solution(&p, &poses, "fixture", 0.0).unwrap();
        solution.inputs_hash = inputs_hash;
        p.camera_solution = Some(solution);
        let p = PanobellaProjectV1::parse_bytes(&serde_json::to_vec(&p).unwrap()).unwrap();
        hash(&p) == p.camera_solution.unwrap().inputs_hash
    };
    assert!(reload(&project, hash(&project)));
    assert!(reload(&project, old(&project)));
    assert!(!reload(&fov, hash(&project)), "stale stays stale");
    let mut source_only = project.clone();
    for image in &mut source_only.images {
        image.source_metadata = image.exif.take();
    }
    assert!(reload(&source_only, hash(&source_only)));
}

#[test]
fn record_image_hash_v2_sets_algorithm_discriminator() {
    let mut img = tiny_image(0, "x.jpg");
    img.image.content_hash = Some("legacy".to_string());
    img.image.hash_algorithm = HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
    img.image.hash_mtime = Some(123);
    record_image_hash_v2(
        &mut img.image,
        "newdigest".to_string(),
        Some(456),
        Some(4096),
    );
    assert_eq!(img.image.content_hash.as_deref(), Some("newdigest"));
    assert_eq!(img.image.hash_algorithm, HASH_ALGORITHM_FULL_V2);
    assert_eq!(img.image.hash_mtime, Some(456));
    assert_eq!(img.image.hash_size, Some(4096));
    assert!(is_known_image_hash_algorithm(&img.image.hash_algorithm));
    assert!(is_known_image_hash_algorithm(HASH_ALGORITHM_PREFIX_1MB_V1));
    // Derived/synthetic algorithms are not refreshable file identities.
    assert!(!is_known_image_hash_algorithm("synthetic-bracket"));
}

/// Policy unit test: a v2 + mtime + size
/// record matching the file's current stat takes the metadata hint —
/// no re-hash, identity untouched.
#[test]
fn refresh_hint_hit_skips_rehash_when_metadata_matches() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.raw");
    std::fs::write(&path, b"pretend image bytes").unwrap();
    let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
    let h = compute_image_hash_v2(&path).unwrap();
    let mtime = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    record_image_hash_v2(
        &mut project.images[0].image,
        h,
        Some(image_mtime_key(&mtime)),
        Some(std::fs::metadata(&path).unwrap().len()),
    );

    let summary = refresh_image_hash_identities(tmp.path(), &mut project);
    assert_eq!(summary.verified_hint, 1);
    assert_eq!(summary.rehashed_changed, 0);
    assert_eq!(summary.rehashed_same_digest, 0);
    assert_eq!(summary.invalidated, 0);
}

/// A recorded size that no longer matches the file forces a full
/// re-verification even when the mtime still matches (the mtime+size
/// pair is the policy marker; either mismatch means "verify bytes").
/// The file here is unchanged, so the re-hash finds the same digest
/// (rehashed_same_digest, no invalidation).
#[test]
fn refresh_size_mismatch_forces_full_reverify() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.raw");
    std::fs::write(&path, b"pretend image bytes").unwrap();
    let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
    let h = compute_image_hash_v2(&path).unwrap();
    let mtime = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    record_image_hash_v2(
        &mut project.images[0].image,
        h.clone(),
        Some(image_mtime_key(&mtime)),
        // Simulate a replacement with a restored mtime and a different
        // size: the recorded size no longer matches the file's stat, so
        // the metadata hint must NOT be taken (the real attack is
        // covered end-to-end in the pipeline tests).
        Some(std::fs::metadata(&path).unwrap().len() + 1),
    );

    let summary = refresh_image_hash_identities(tmp.path(), &mut project);
    assert_eq!(summary.verified_hint, 0);
    assert_eq!(summary.rehashed_same_digest, 1);
    assert_eq!(summary.invalidated, 0);
    assert_eq!(
        project.images[0].image.content_hash.as_deref(),
        Some(h.as_str())
    );
    assert_eq!(
        project.images[0].image.hash_size,
        Some(std::fs::metadata(&path).unwrap().len()),
        "the verified size must be re-recorded"
    );
}

/// A v2 digest recorded by the pre-P1 policy (no size metadata) can
/// never take the hint: it is re-verified once, the size is recorded,
/// and the NEXT pass is a hint hit (refresh-once).
#[test]
fn refresh_reverifies_pre_policy_v2_without_size_once() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.raw");
    std::fs::write(&path, b"pretend image bytes").unwrap();
    let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
    let h = compute_image_hash_v2(&path).unwrap();
    let mtime = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    project.images[0].image.content_hash = Some(h);
    project.images[0].image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();
    project.images[0].image.hash_mtime = Some(image_mtime_key(&mtime));
    project.images[0].image.hash_size = None;

    let summary = refresh_image_hash_identities(tmp.path(), &mut project);
    assert_eq!(summary.rehashed_same_digest, 1);
    assert_eq!(
        project.images[0].image.hash_size,
        Some(std::fs::metadata(&path).unwrap().len())
    );
    let summary2 = refresh_image_hash_identities(tmp.path(), &mut project);
    assert_eq!(summary2.verified_hint, 1, "second pass takes the hint");
}

/// Safe failure: an unreadable source (directory in place of the file)
/// must drop the recorded digest, never keep it as if current.
#[test]
fn refresh_invalidates_when_verification_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.raw");
    std::fs::write(&path, b"pretend image bytes").unwrap();
    let mut project = fixture_project(vec![tiny_image(0, "a.raw")]);
    let h = compute_image_hash_v2(&path).unwrap();
    project.images[0].image.content_hash = Some(h);
    project.images[0].image.hash_algorithm = HASH_ALGORITHM_FULL_V2.to_string();

    // Replace the file with a directory: stat succeeds but the hash
    // read fails (EISDIR).
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();

    let summary = refresh_image_hash_identities(tmp.path(), &mut project);
    assert_eq!(summary.invalidated, 1);
    assert_eq!(project.images[0].image.content_hash, None);
    assert_eq!(project.images[0].image.hash_mtime, None);
    assert_eq!(project.images[0].image.hash_size, None);
}

/// Hashless images and derived (synthetic bracket) identities are left
/// untouched by the refresh.
#[test]
fn refresh_skips_hashless_and_derived_identities() {
    let tmp = tempfile::tempdir().unwrap();
    let mut project = fixture_project(vec![tiny_image(0, "a.raw"), tiny_image(1, "b.raw")]);
    project.images[0].image.content_hash = None;
    project.images[1].image.content_hash = Some("bracket:xyz".to_string());
    project.images[1].image.hash_algorithm = "synthetic-bracket".to_string();

    let summary = refresh_image_hash_identities(tmp.path(), &mut project);
    assert_eq!(summary.verified_hint, 0);
    assert_eq!(summary.rehashed_changed, 0);
    assert_eq!(summary.invalidated, 0);
    assert_eq!(project.images[0].image.content_hash, None);
    assert_eq!(
        project.images[1].image.content_hash.as_deref(),
        Some("bracket:xyz")
    );
}

#[test]
fn raw_hdr_motion_rejection_is_opt_in_and_roundtrips() {
    let defaults = PhotometricSettingsV1::default();
    let json = serde_json::to_value(&defaults).unwrap();
    assert!(json.get("hdr_raw_motion_rejection").is_none());
    let decoded: PhotometricSettingsV1 = serde_json::from_value(json).unwrap();
    assert!(!decoded.hdr_raw_motion_rejection);
    let enabled = PhotometricSettingsV1 {
        hdr_raw_motion_rejection: true,
        ..defaults
    };
    let decoded: PhotometricSettingsV1 =
        serde_json::from_str(&serde_json::to_string(&enabled).unwrap()).unwrap();
    assert!(decoded.hdr_raw_motion_rejection);
}

#[test]
fn photometric_feather_radius_roundtrip_preserves_value() {
    let photometric = PhotometricSettingsV1 {
        feather_radius: 8,
        ..Default::default()
    };
    let json = serde_json::to_string(&photometric).unwrap();
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.feather_radius, 8);
}

#[test]
fn photometric_feather_radius_missing_field_deserializes_to_zero() {
    let photometric: PhotometricSettingsV1 =
        serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
    assert_eq!(photometric.feather_radius, 0);
    let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(photometric.feather_radius, 0);
}

#[test]
fn photometric_seam_mincut_band_roundtrip_preserves_value() {
    let photometric = PhotometricSettingsV1 {
        seam_mincut_band: 8,
        ..Default::default()
    };
    let json = serde_json::to_string(&photometric).unwrap();
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.seam_mincut_band, 8);
}

#[test]
fn photometric_seam_mincut_band_missing_field_deserializes_to_zero() {
    let photometric: PhotometricSettingsV1 =
        serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
    assert_eq!(photometric.seam_mincut_band, 0);
    let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(photometric.seam_mincut_band, 0);
}

#[test]
fn photometric_seam_precision_roundtrip_preserves_value() {
    let photometric = PhotometricSettingsV1 {
        seam_precision: -3,
        ..Default::default()
    };
    let json = serde_json::to_string(&photometric).unwrap();
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.seam_precision, -3);
}

#[test]
fn photometric_seam_precision_missing_field_deserializes_to_zero() {
    let photometric: PhotometricSettingsV1 =
        serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
    assert_eq!(photometric.seam_precision, 0);
    let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(photometric.seam_precision, 0);
}

#[test]
fn photometric_seam_init_roundtrip_preserves_value() {
    let photometric = PhotometricSettingsV1 {
        seam_init: panobella_core::seam::SeamInit::Watershed,
        ..Default::default()
    };
    let json = serde_json::to_string(&photometric).unwrap();
    assert!(
        json.contains("\"seam_init\":\"watershed\""),
        "unexpected serialization: {json}"
    );
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.seam_init, panobella_core::seam::SeamInit::Watershed);
}

#[test]
fn photometric_seam_init_missing_field_deserializes_to_greedy() {
    let photometric: PhotometricSettingsV1 =
        serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
    assert_eq!(
        photometric.seam_init,
        panobella_core::seam::SeamInit::Greedy
    );
    let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(
        photometric.seam_init,
        panobella_core::seam::SeamInit::Greedy
    );
}

#[test]
fn validate_rejects_positive_seam_precision() {
    // Positive values are
    // meaningless for a negative log2 downscale and are rejected with a
    // clear error.
    let mut p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.photometric.seam_precision = 1;
    let err = p.validate_basic().unwrap_err();
    assert!(format!("{err:#}").contains("seam_precision must be <= 0"));
}

#[test]
fn photometric_exposure_fusion_roundtrip_preserves_value() {
    let photometric = PhotometricSettingsV1 {
        exposure_fusion: true,
        ..Default::default()
    };
    let json = serde_json::to_string(&photometric).unwrap();
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert!(back.exposure_fusion);
}

#[test]
fn photometric_exposure_fusion_missing_field_deserializes_to_false() {
    let photometric: PhotometricSettingsV1 =
        serde_json::from_str("{\"blend\":\"feather\"}").unwrap();
    assert!(!photometric.exposure_fusion);
    let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
    assert!(!photometric.exposure_fusion);
}

// ---- Epic fusion sigma + algorithm parity ----

/// (a) Old project JSON without the new fields must round-trip
/// byte-identically: the fields skip serialization at their defaults,
/// so previous projects keep their exact serialized shape.
#[test]
fn photometric_exposure_fusion_sigma_algorithm_default_roundtrip_is_byte_identical() {
    let legacy_json = r#"{"blend":"multiband","exposure_fusion":true,"feather_radius":0}"#;
    let photometric: PhotometricSettingsV1 = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(
        photometric.exposure_fusion_sigma,
        panobella_core::blend::score::WELL_EXPOSED_SIGMA
    );
    assert_eq!(
        photometric.exposure_fusion_algorithm,
        panobella_core::blend::score::FusionAlgorithm::Default
    );
    let out = serde_json::to_string(&photometric).unwrap();
    // Byte-identity property: re-serializing a legacy project emits
    // neither new key (skip-at-default), so its serialized shape is
    // exactly what the previous build would have written.
    assert!(!out.contains("exposure_fusion_sigma"));
    assert!(!out.contains("exposure_fusion_algorithm"));
    let back: PhotometricSettingsV1 = serde_json::from_str(&out).unwrap();
    assert_eq!(
        back.exposure_fusion_sigma,
        photometric.exposure_fusion_sigma
    );
    assert_eq!(
        back.exposure_fusion_algorithm,
        photometric.exposure_fusion_algorithm
    );
}

/// A custom sigma round-trips (emitted only when != default) and the
/// algorithm field stays absent at its single default variant.
#[test]
fn photometric_exposure_fusion_sigma_custom_roundtrips() {
    let photometric = PhotometricSettingsV1 {
        exposure_fusion_sigma: 0.35,
        ..Default::default()
    };
    let json = serde_json::to_string(&photometric).unwrap();
    assert!(json.contains("exposure_fusion_sigma\":0.35"));
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.exposure_fusion_sigma, 0.35);
}

/// Fusion-single (`exposurefusesinglebrackets`): skip-at-default
/// round trip, validation (requires explicit fusion), and the effective
/// predicate (inert on bracketed projects).
#[test]
fn photometric_exposure_fusion_single_default_is_absent_and_false() {
    let photometric = PhotometricSettingsV1::default();
    assert!(!photometric.exposure_fusion_single);
    let json = serde_json::to_string(&photometric).unwrap();
    assert!(
        !json.contains("exposure_fusion_single"),
        "default must be skipped for byte-identical legacy JSON: {json}"
    );
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert!(!back.exposure_fusion_single);
    // Legacy project JSON without the field loads as false.
    let legacy: PhotometricSettingsV1 =
        serde_json::from_str(r#"{"blend":"multiband","exposure_fusion":true}"#).unwrap();
    assert!(!legacy.exposure_fusion_single);
}

#[test]
fn photometric_exposure_fusion_single_true_roundtrips() {
    let photometric = PhotometricSettingsV1 {
        exposure_fusion: true,
        exposure_fusion_single: true,
        ..Default::default()
    };
    let json = serde_json::to_string(&photometric).unwrap();
    assert!(json.contains("exposure_fusion_single\":true"));
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert!(back.exposure_fusion_single);
}

#[test]
fn exposure_fusion_single_requires_exposure_fusion() {
    let mut project = constraint_test_project();
    project.photometric.exposure_fusion_single = true;
    let err = project.validate_basic().unwrap_err().to_string();
    assert!(
        err.contains("exposure_fusion_single requires photometric.exposure_fusion = true"),
        "unexpected error: {err}"
    );
    // Explicit fusion satisfies the requirement...
    project.photometric.exposure_fusion = true;
    project.validate_basic().unwrap();
    // ...auto-fusion alone does not.
    let mut auto_only = constraint_test_project();
    auto_only.photometric.exposure_fusion_single = true;
    auto_only.photometric.exposure_fusion = false;
    auto_only.photometric.exposure_fusion_auto = true;
    assert!(auto_only.validate_basic().is_err());
}

#[test]
fn fusion_single_effective_is_inert_on_bracketed_projects() {
    let mut project = constraint_test_project();
    project.photometric.exposure_fusion = true;
    project.photometric.exposure_fusion_single = true;
    assert!(project.fusion_single_effective());

    // HDR workflow off: bracket labels are ignored (every image renders
    // as its own single exposure), matching the pipeline grouping.
    let mut brackets = constraint_test_project();
    brackets.photometric.exposure_fusion = true;
    brackets.photometric.exposure_fusion_single = true;
    brackets.photometric.hdr_workflow = panobella_core::hdr::HdrWorkflow::None;
    for (i, image) in brackets.images.iter_mut().enumerate() {
        image.bracket_id = Some(format!("set{}", i / 2));
    }
    assert!(brackets.fusion_single_effective());

    // HDR workflow on + two images sharing a bracket set: inert.
    brackets.photometric.hdr_workflow = panobella_core::hdr::HdrWorkflow::ExposureFusion;
    assert!(!brackets.fusion_single_effective());

    // Distinct bracket ids per image keep every image its own input.
    for (i, image) in brackets.images.iter_mut().enumerate() {
        image.bracket_id = Some(format!("solo{}", i));
    }
    assert!(brackets.fusion_single_effective());

    // And the flag off is always off.
    brackets.photometric.exposure_fusion_single = false;
    assert!(!brackets.fusion_single_effective());
}

/// Algorithm strings validate strictly at deserialize time (serde enum
/// validation, like `seam_init`): both values parse, unknown strings are
/// rejected, and `ptgui12` round-trips (emitted only when != default).
#[test]
fn photometric_exposure_fusion_algorithm_rejects_unknown_values() {
    let err = serde_json::from_str::<PhotometricSettingsV1>(
        "{\"exposure_fusion_algorithm\":\"ptgui11\"}",
    )
    .unwrap_err();
    assert!(format!("{err}").contains("unknown variant"));
    let ok: PhotometricSettingsV1 =
        serde_json::from_str("{\"exposure_fusion_algorithm\":\"default\"}").unwrap();
    assert_eq!(
        ok.exposure_fusion_algorithm,
        panobella_core::blend::score::FusionAlgorithm::Default
    );
    // The compat arm parses and round-trips (skip-at-default keeps
    // default projects' serialized shape unchanged).
    let compat: PhotometricSettingsV1 =
        serde_json::from_str("{\"exposure_fusion_algorithm\":\"ptgui12\"}").unwrap();
    assert_eq!(
        compat.exposure_fusion_algorithm,
        panobella_core::blend::score::FusionAlgorithm::ExposureWeighted
    );
    let json = serde_json::to_string(&compat).unwrap();
    assert!(json.contains("exposure_fusion_algorithm\":\"ptgui12"));
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(
        back.exposure_fusion_algorithm,
        panobella_core::blend::score::FusionAlgorithm::ExposureWeighted
    );
}

/// Project-level validation gates sigma to the slider range (0, 1];
/// zero/overshoot error, the default 0.2 passes.
#[test]
fn validate_rejects_out_of_range_exposure_fusion_sigma() {
    let mut p = PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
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
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    p.photometric.exposure_fusion_sigma = 0.0;
    let err = p.validate_basic().unwrap_err();
    assert!(format!("{err:#}").contains("exposure_fusion_sigma must be within"));
    p.photometric.exposure_fusion_sigma = 1.2;
    let err = p.validate_basic().unwrap_err();
    assert!(format!("{err:#}").contains("exposure_fusion_sigma must be within"));
    p.photometric.exposure_fusion_sigma = 0.2;
    assert!(p.validate_basic().is_ok());
}

#[test]
fn default_photometric_settings_keep_seam_solver_opt_in() {
    let settings = PhotometricSettingsV1::default();
    assert_eq!(settings.seam, "off");
    assert_eq!(settings.blend, "multiband");
}

#[test]
fn new_capture_uses_source_white_balance_and_old_json_keeps_its_default() {
    let legacy: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(legacy.wb_kelvin, 5500);
    let fresh = PhotometricSettingsV1::for_new_capture();
    assert_eq!(fresh.wb_kelvin, 0);
    let round_trip: PhotometricSettingsV1 =
        serde_json::from_value(serde_json::to_value(&fresh).unwrap()).unwrap();
    assert_eq!(round_trip.wb_kelvin, 0);
    assert_eq!(round_trip.wb_tint, 0.0);
    assert_eq!(
        (
            fresh.seam.as_str(),
            fresh.seam_mode.as_str(),
            fresh.deghost.as_str()
        ),
        ("on", "graphcut", "auto")
    );
    assert_eq!((fresh.seam_precision, fresh.seam_mincut_band), (-1, 8));
    assert!(fresh.seam_align && round_trip.seam_align);
    assert!(fresh.seam_level && round_trip.seam_level);
    // An older project says nothing about it and keeps its picture, and
    // its settings (which are cache keys) read as before.
    assert!(!legacy.seam_align && !legacy.seam_level);
    let written = serde_json::to_string(&legacy).unwrap();
    assert!(!written.contains("\"seam_align\"") && !written.contains("\"seam_level\""));
    assert_eq!(
        (legacy.seam.as_str(), legacy.deghost.as_str()),
        ("off", "off")
    );
}

// ---- metadata output flags ----

/// Golden migration: an older project file (no `use_source_gps` /
/// `use_source_orientation` / `resolution_ppi` keys) loads with the new
/// fields defaulting to `None` — i.e. byte-identical historical behavior.
#[test]
fn metadata_output_flags_missing_in_old_project_json_default_to_none() {
    let old_shape: &str = r#"{
            "version": 1,
            "images": [
                {
                    "id": 0,
                    "image": { "path": "boat1.jpg", "hash_algorithm": "sha256-first-1mb" }
                }
            ],
            "metadata": {
                "gps": { "lat_deg": 41.3874, "lon_deg": 2.1686, "alt_m": 18.0 },
                "heading_deg": 128.0,
                "pitch_deg": -1.2,
                "roll_deg": 0.8
            }
        }"#;
    let project: PanobellaProjectV1 = serde_json::from_str(old_shape).unwrap();
    let meta = &project.metadata;
    assert_eq!(meta.gps.as_ref().unwrap().lat_deg, 41.3874);
    assert_eq!(meta.heading_deg, Some(128.0));
    assert_eq!(meta.pitch_deg, Some(-1.2));
    assert_eq!(meta.roll_deg, Some(0.8));
    assert_eq!(meta.use_source_gps, None);
    assert_eq!(meta.use_source_orientation, None);
    assert_eq!(meta.resolution_ppi, None);
}

/// The new flags round-trip through serialization and an explicit `{}`
/// metadata block keeps everything `None`/default.
#[test]
fn metadata_output_flags_roundtrip_and_default() {
    let meta: ProjectMetadataV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(meta, ProjectMetadataV1::default());

    let meta = ProjectMetadataV1 {
        use_source_gps: Some(false),
        use_source_orientation: Some(true),
        resolution_ppi: Some(300.0),
        ..Default::default()
    };
    let json = serde_json::to_string(&meta).unwrap();
    let back: ProjectMetadataV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.use_source_gps, Some(false));
    assert_eq!(back.use_source_orientation, Some(true));
    assert_eq!(back.resolution_ppi, Some(300.0));
}

// ---- optimizer per-image exclusions ----

/// Golden migration: an optimize block written before `excluded_images`
/// existed loads with `excluded_images: None` — i.e. every image is
/// optimized, exactly the historical behavior.
#[test]
fn optimize_excluded_images_missing_in_old_project_json_default_to_none() {
    let old_shape: &str = r#"{
            "version": 1,
            "images": [],
            "optimize": {
                "optimize_lens": true,
                "fixed_images": [0]
            }
        }"#;
    let project: PanobellaProjectV1 = serde_json::from_str(old_shape).unwrap();
    let optimize = project.optimize.as_ref().unwrap();
    assert!(optimize.optimize_lens);
    assert_eq!(optimize.fixed_images, vec![0]);
    assert_eq!(optimize.excluded_images, None);
}

/// `excluded_images` round-trips, an explicit `None` stays `None`, and —
/// critically for on-disk byte stability — `None` is skipped when
/// serializing so untouched projects keep their previous bytes.
#[test]
fn optimize_excluded_images_roundtrip_and_none_is_skipped() {
    let optimize: ProjectOptimizeV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(optimize.excluded_images, None);

    let mut optimize = ProjectOptimizeV1::default();
    let without = serde_json::to_string(&optimize).unwrap();
    assert!(!without.contains("excluded_images"));

    optimize.excluded_images = Some(vec![1, 4]);
    let json = serde_json::to_string(&optimize).unwrap();
    assert!(json.contains("excluded_images"));
    let back: ProjectOptimizeV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.excluded_images, Some(vec![1, 4]));
}

/// Photometric exclusions (08b) round-trip the same way: `None` is the
/// migration default, stays `None`, and is skipped when serializing so
/// untouched projects keep their previous bytes.
#[test]
fn photometric_excluded_images_roundtrip_and_none_is_skipped() {
    let photometric: PhotometricSettingsV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(photometric.excluded_images, None);

    let mut photometric = PhotometricSettingsV1::default();
    let without = serde_json::to_string(&photometric).unwrap();
    assert!(!without.contains("excluded_images"));

    photometric.excluded_images = Some(vec![2, 5]);
    let json = serde_json::to_string(&photometric).unwrap();
    assert!(json.contains("excluded_images"));
    let back: PhotometricSettingsV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(back.excluded_images, Some(vec![2, 5]));
}

// ---- optimizer parity ----

/// `level_second_pass` defaults to false and is skipped when serializing
/// so legacy optimize blocks round-trip byte-identically.
#[test]
fn optimize_level_second_pass_default_false_and_skipped() {
    let mut optimize: ProjectOptimizeV1 = serde_json::from_str("{}").unwrap();
    assert!(!optimize.level_second_pass);

    let without = serde_json::to_string(&optimize).unwrap();
    assert!(!without.contains("level_second_pass"));

    optimize.level_second_pass = true;
    let json = serde_json::to_string(&optimize).unwrap();
    assert!(json.contains("level_second_pass"));
    let back: ProjectOptimizeV1 = serde_json::from_str(&json).unwrap();
    assert!(back.level_second_pass);
}

/// `viewpoint_modes` defaults to `None` (every image Optimize), is
/// skipped when serializing, and round-trips with its enum values.
#[test]
fn optimize_viewpoint_modes_roundtrip_and_none_is_skipped() {
    use panobella_core::observations::schema::ImageViewpointMode;
    let mut optimize: ProjectOptimizeV1 = serde_json::from_str("{}").unwrap();
    assert_eq!(optimize.viewpoint_modes, None);

    let without = serde_json::to_string(&optimize).unwrap();
    assert!(!without.contains("viewpoint_modes"));

    optimize.viewpoint_modes = Some(BTreeMap::from([
        (1, ImageViewpointMode::Reset),
        (2, ImageViewpointMode::Keep),
    ]));
    let json = serde_json::to_string(&optimize).unwrap();
    assert!(json.contains("viewpoint_modes"));
    assert!(json.contains("\"reset\""));
    assert!(json.contains("\"keep\""));
    let back: ProjectOptimizeV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(
        back.viewpoint_modes,
        Some(BTreeMap::from([
            (1, ImageViewpointMode::Reset),
            (2, ImageViewpointMode::Keep),
        ]))
    );
}

/// The per-image viewpoint modes validate their image-id keys.
#[test]
fn validate_rejects_unknown_viewpoint_mode_image() {
    let mut project = constraint_test_project();
    let mut optimize = project.optimize.take().unwrap_or_default();
    optimize.viewpoint_modes = Some(BTreeMap::from([(
        99,
        panobella_core::observations::schema::ImageViewpointMode::Reset,
    )]));
    project.optimize = Some(optimize);
    let err = project.validate_basic().unwrap_err();
    assert!(err
        .to_string()
        .contains("viewpoint_modes references unknown image id 99"));

    let mut optimize = project.optimize.take().unwrap_or_default();
    optimize.viewpoint_modes = Some(BTreeMap::from([(
        0,
        panobella_core::observations::schema::ImageViewpointMode::Keep,
    )]));
    project.optimize = Some(optimize);
    project.validate_basic().expect("in-range key is valid");
}

/// The persisted-solution inputs hash covers `level_second_pass` (the
/// flag itself changes the serialized optimize block); while the flag is
/// on, the straighten constraints it levels from are hashed too — and
/// while it is off they keep the historical hash bytes.
#[test]
fn camera_solution_inputs_hash_covers_level_second_pass_inputs() {
    let base = constraint_test_project();
    let mut plain = base.clone();
    plain.optimize = Some(ProjectOptimizeV1::default());
    let mut leveled = plain.clone();
    leveled.optimize.as_mut().unwrap().level_second_pass = true;
    assert_ne!(
        camera_solution_inputs_hash(&plain),
        camera_solution_inputs_hash(&leveled),
        "enabling the flag must invalidate stored solutions"
    );

    // Flag on: constraints participate in the hash.
    let mut with_constraints = leveled.clone();
    with_constraints.straighten_constraints = Some(vec![
        panobella_core::types::StraightenConstraint::VerticalLine {
            image_idx: 0,
            point_a: [1.0, 2.0],
            point_b: [3.0, 4.0],
        },
    ]);
    assert_ne!(
        camera_solution_inputs_hash(&leveled),
        camera_solution_inputs_hash(&with_constraints),
        "constraint edits must invalidate stored solutions while the flag is on"
    );

    // Flag off: constraints keep the historical hash (render-time
    // straightening only).
    let mut plain_with_constraints = plain.clone();
    plain_with_constraints.straighten_constraints = with_constraints.straighten_constraints.clone();
    assert_eq!(
        camera_solution_inputs_hash(&plain),
        camera_solution_inputs_hash(&plain_with_constraints),
        "flag-off projects must keep their historical hash bytes"
    );
}

#[test]
fn image_line_leveling_is_opt_in_and_invalidates_only_relevant_solutions() {
    let base = constraint_test_project();
    let old_json = serde_json::to_string(&base.metadata_placement).unwrap();
    assert!(!old_json.contains("level_from_lines"));
    let old_settings: MetadataPlacementSettingsV1 = serde_json::from_str(&old_json).unwrap();
    assert!(!old_settings.level_from_lines);

    let mut opted_in = base.clone();
    opted_in.metadata_placement.level_from_lines = true;
    let opted_in_hash = camera_solution_inputs_hash(&opted_in);
    assert_ne!(camera_solution_inputs_hash(&base), opted_in_hash);
    opted_in.straighten_constraints = Some(vec![
        panobella_core::types::StraightenConstraint::VerticalLine {
            image_idx: 0,
            point_a: [1.0, 2.0],
            point_b: [1.0, 4.0],
        },
    ]);
    assert_ne!(camera_solution_inputs_hash(&opted_in), opted_in_hash);
    opted_in.metadata_placement.level_from_lines = false;
    assert_eq!(
        camera_solution_inputs_hash(&base),
        camera_solution_inputs_hash(&opted_in)
    );
}
// ---
// Seam constraints (ADR-0032)

fn constraint_test_project() -> PanobellaProjectV1 {
    PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: panobella_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![tiny_image(0, "a.png"), tiny_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: OutputSettingsV1::default(),
        color_management: ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

/// Schema roundtrip + golden-JSON byte identity: constraint-free projects
/// must not carry the field at all, and a constrained project survives
/// save/load unchanged.
#[test]
fn seam_constraints_roundtrip_and_absent_field_is_omitted() {
    let project = constraint_test_project();
    let json = serde_json::to_string_pretty(&project).unwrap();
    assert!(
        !json.contains("seam_constraints"),
        "constraint-free projects must omit the field: {json}"
    );
    // And the deserialized project is byte-identical on re-serialization.
    let back: PanobellaProjectV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(
        serde_json::to_string_pretty(&back).unwrap(),
        json,
        "roundtrip must be byte-stable"
    );

    // Constrained project: serializes, reloads, keeps the layer ref.
    let dir = tempfile::tempdir().unwrap();
    let raster = SeamConstraintRasterV1 {
        canvas_width: 8,
        canvas_height: 4,
        pins: {
            let mut p = vec![0u16; 32];
            p[8 + 3] = 2; // canvas (3,1) pinned to image 1
            p
        },
    };
    let sc = write_seam_constraint_asset_png(dir.path(), &raster).unwrap();
    let mut constrained = constraint_test_project();
    constrained.seam_constraints = Some(sc);
    let cjson = serde_json::to_string_pretty(&constrained).unwrap();
    assert!(cjson.contains("seam_constraints"));
    let cback: PanobellaProjectV1 = serde_json::from_str(&cjson).unwrap();
    assert_eq!(cback.seam_constraints, constrained.seam_constraints);
    assert!(cjson.contains("canvas_width"));
}

#[test]
fn seam_constraint_sidecar_roundtrip_and_hash_gate() {
    let dir = tempfile::tempdir().unwrap();
    let raster = SeamConstraintRasterV1 {
        canvas_width: 6,
        canvas_height: 3,
        pins: {
            let mut p = vec![0u16; 18];
            p[2 * 6 + 5] = 65535; // max pin code survives the u16 encode
            p[0] = 1;
            p
        },
    };
    let sc = write_seam_constraint_asset_png(dir.path(), &raster).unwrap();
    // Content-addressed name under assets/.
    assert!(
        sc.layer
            .path
            .to_string_lossy()
            .starts_with("assets/seam_constraints_"),
        "{}",
        sc.layer.path.display()
    );
    assert!(dir.path().join(&sc.layer.path).is_file());

    let back = read_seam_constraint_asset_png(dir.path(), &sc).unwrap();
    assert_eq!(back, raster);

    // Corrupt-file gate: rewrite different content under the original
    // ref — the content-hash check must reject it loudly.
    let abs = dir.path().join(&sc.layer.path);
    let mut img = image::RgbImage::new(6, 3);
    for y in 0..3 {
        for x in 0..6 {
            img.put_pixel(x, y, image::Rgb([9, 0, 0]));
        }
    }
    img.save(&abs).unwrap();
    assert!(read_seam_constraint_asset_png(dir.path(), &sc).is_err());
}

#[test]
fn load_seam_constraints_field_maps_canvas_to_output() {
    let dir = tempfile::tempdir().unwrap();
    // Authored 4x2 canvas: (1,0) pinned to image 0, (3,1) pinned to 1.
    let raster = SeamConstraintRasterV1 {
        canvas_width: 4,
        canvas_height: 2,
        pins: {
            let mut p = vec![0u16; 8];
            p[1] = 1; // authored (1,0) → image 0
            p[4 + 3] = 2; // authored (3,1) → image 1
            p
        },
    };
    let sc = write_seam_constraint_asset_png(dir.path(), &raster).unwrap();

    let mut project = constraint_test_project();
    project.seam_constraints = Some(sc);
    // Current base canvas 8x4 (2x the authored canvas), no crop.
    project.editor.output_width = 8;
    project.editor.output_height = 4;
    project.editor.crop_rect = None;

    let field = load_seam_constraints_field(dir.path(), &project, 8, 4)
        .unwrap()
        .expect("field materialized");
    assert_eq!((field.width, field.height), (8, 4));
    // Authored (1,0) covers base canvas (2..4, 0..2) by nearest scaling.
    assert_eq!(field.pins[2], 1);
    assert_eq!(field.pins[3], 1);
    assert_eq!(field.pins[0], 0);
    assert_eq!(field.pins[1], 0);
    // (3,1) authored → base canvas (6..8, 2..4) by nearest scaling.
    assert_eq!(field.pins[2 * 8 + 6], 2);
    assert_eq!(field.pins[3 * 8 + 7], 2);
    assert_eq!(field.pins[2 * 8 + 5], 0);

    // Crop window: cropping to x 2..8, y 0..4 makes output (0,0) = base
    // (2,0), which nearest-maps to authored (1,0) = pin 1; output pixel
    // (4,2) is base (6,2) = authored (3,1) = pin 2; output (5,3) is base
    // (7,3) = authored (3,1) as well.
    project.editor.crop_rect = Some(panobella_core::panorama::CropRect {
        x: 2,
        y: 0,
        width: 6,
        height: 4,
    });
    let cropped = load_seam_constraints_field(dir.path(), &project, 6, 4)
        .unwrap()
        .expect("cropped field");
    assert_eq!(
        cropped.pins[0], 1,
        "output (0,0) -> base (2,0) -> authored (1,0)"
    );
    assert_eq!(
        cropped.pins[2 * 6 + 4],
        2,
        "output (4,2) -> base (6,2) -> authored (3,1)"
    );
    assert_eq!(
        cropped.pins[3 * 6 + 5],
        2,
        "output (5,3) -> base (7,3) -> authored (3,1)"
    );
}

#[test]
fn load_seam_constraints_missing_sidecar_is_clean_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = constraint_test_project();
    project.seam_constraints = Some(SeamConstraintsV1 {
        canvas_width: 4,
        canvas_height: 2,
        layer: SeamConstraintLayerRefV1 {
            path: PathBuf::from("assets/seam_constraints_missing.png"),
            content_hash: Some("deadbeef".to_string()),
            width: Some(4),
            height: Some(2),
        },
        image_map: None,
    });
    let field = load_seam_constraints_field(dir.path(), &project, 4, 2).unwrap();
    assert!(
        field.is_none(),
        "a missing sidecar drops constraints cleanly"
    );
}

/// E2 stroke semantics: a canvas-size change rescales the authored raster
/// proportionally (deterministic nearest-neighbor), and the resampled
/// raster re-encodes through the sidecar roundtrip.
#[test]
fn resample_seam_constraint_raster_scales_proportionally() {
    // 2x2 authored: bottom-right pixel pinned to image 0.
    let raster = SeamConstraintRasterV1 {
        canvas_width: 2,
        canvas_height: 2,
        pins: vec![0, 0, 0, 1],
    };
    // Identity at equal dims.
    assert_eq!(
        resample_seam_constraint_raster(&raster, 2, 2),
        raster,
        "same dims must be the identity"
    );
    // Upscale 2x: the pin covers the bottom-right quadrant.
    let up = resample_seam_constraint_raster(&raster, 4, 4);
    assert_eq!(up.canvas_width, 4);
    assert_eq!(up.canvas_height, 4);
    assert_eq!(
        up.pins,
        vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1]
    );
    // Downscale back to the authored size: byte-identical pin codes.
    let down = resample_seam_constraint_raster(&up, 2, 2);
    assert_eq!(down, raster);

    // Degenerate inputs produce an all-free raster at the new size.
    let empty = resample_seam_constraint_raster(
        &SeamConstraintRasterV1 {
            canvas_width: 0,
            canvas_height: 0,
            pins: Vec::new(),
        },
        3,
        3,
    );
    assert_eq!(empty.pins, vec![0u16; 9]);
}

/// A saved camera solution must still match its project after a save and
/// reload. Control-point coordinates are arbitrary f64 sub-pixel values;
/// without serde_json's `float_roundtrip` feature some of them reload one
/// ulp off, the inputs hash changes and every export silently re-solves
/// (seen on the 14-DNG Slovenia set: align's framing, a different solve's
/// cameras).
#[test]
fn camera_solution_inputs_hash_survives_a_json_round_trip() {
    let mut project = constraint_test_project();
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 11) as f64 / (1u64 << 53) as f64 * 4000.0
    };
    let points = (0..5000)
        .map(|_| panobella_core::control_points::ControlPoint {
            id: None,
            image_i: 0,
            image_j: 1,
            point_i: [next(), next()],
            point_j: [next(), next()],
            enabled: None,
            weight: None,
        })
        .collect();
    project.control_points = Some(panobella_core::control_points::ControlPoints::V1(
        panobella_core::control_points::ControlPointsV1 { version: 1, points },
    ));
    let before = camera_solution_inputs_hash(&project);
    let json = serde_json::to_string_pretty(&project).unwrap();
    let reloaded: PanobellaProjectV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(camera_solution_inputs_hash(&reloaded), before);
}
