use std::collections::BTreeMap;
use std::path::PathBuf;

use panobella_project::{
    load_or_create_global_camera_sensor_db, resolve_project_camera_metadata, CameraSensorDbV1,
    ImageRef, PanobellaProjectV1, PhotometricSettingsV1, ProjectImageV1,
};

fn source_metadata() -> panobella_core::exif::ExifSummary {
    panobella_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Sony Corporation".to_string()),
        model_name: Some("ILCE-7RM5".to_string()),
        lens_model: Some("FE 24-70mm F2.8 GM II".to_string()),
        focal_length_mm: Some(24.0),
        provenance: panobella_core::exif::ExifSummaryProvenance {
            make_name: panobella_core::exif::MetadataValueSource::Exif,
            model_name: panobella_core::exif::MetadataValueSource::Exif,
            lens_model: panobella_core::exif::MetadataValueSource::Exif,
            focal_length_mm: panobella_core::exif::MetadataValueSource::Exif,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn make_project() -> PanobellaProjectV1 {
    PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![ProjectImageV1 {
            id: 0,
            image: ImageRef {
                path: PathBuf::from("ä/日本/image.jpg"),
                content_hash: None,
                hash_algorithm: "sha256-first-1mb".to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exif: None,
            source_metadata: Some(source_metadata()),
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
        lens_groups: vec![panobella_core::lens::LensGroup {
            id: "lg-main".to_string(),
            kind: panobella_core::lens::LensModelKind::PinholeRadtan,
            params: panobella_core::lens::LensParams::from_image_size_default(640, 480),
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
        output: panobella_project::OutputSettingsV1::default(),
        color_management: panobella_project::ColorManagementSettingsV1::default(),
        metadata: panobella_project::ProjectMetadataV1::default(),
        metadata_placement: panobella_project::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: panobella_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

#[test]
fn camera_db_regression_pack_persists_resolved_metadata_until_reapplied() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("camera_sensor_db.json");
    let db = load_or_create_global_camera_sensor_db(Some(&db_path)).unwrap();

    let mut project = make_project();
    resolve_project_camera_metadata(
        &mut project,
        &db,
        None,
        panobella_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
    )
    .unwrap();
    let initial = project.images[0].exif.clone().unwrap();
    assert_eq!(
        initial
            .matched_camera_sensor_db
            .as_ref()
            .map(|value| value.stable_id.as_str()),
        Some("sony-ilce-7rm5")
    );
    assert_eq!(initial.sensor_width_mm, Some(35.7));

    let path = tmp.path().join("m19-e1.project.json");
    project.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(
        loaded.images[0].image.path,
        PathBuf::from("ä/日本/image.jpg")
    );
    assert_eq!(
        loaded.images[0].exif.as_ref().unwrap().sensor_width_mm,
        Some(35.7)
    );

    let mut changed_db = CameraSensorDbV1::load_json(&db_path).unwrap();
    changed_db.entries[2].sensor_width_mm = 50.0;
    changed_db.entries[2].sensor_height_mm = 40.0;
    changed_db.save_json(&db_path).unwrap();

    let reloaded = PanobellaProjectV1::load_json(&path).unwrap();
    assert_eq!(
        reloaded.images[0].exif.as_ref().unwrap().sensor_width_mm,
        Some(35.7)
    );

    let mut reapplied = reloaded.clone();
    let changed_db = CameraSensorDbV1::load_json(&db_path).unwrap();
    resolve_project_camera_metadata(
        &mut reapplied,
        &changed_db,
        None,
        panobella_project::camera_db::CameraDbModelOnlyFallbackPolicy::Deny,
    )
    .unwrap();
    assert_eq!(
        reapplied.images[0].exif.as_ref().unwrap().sensor_width_mm,
        Some(50.0)
    );
}
