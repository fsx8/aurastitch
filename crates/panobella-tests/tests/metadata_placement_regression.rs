use std::collections::BTreeMap;
use std::path::PathBuf;

use panobella_project::{
    build_alignment_metadata_placement_config, refresh_project_metadata_placement, ImageRef,
    PanobellaProjectV1, PhotometricSettingsV1, ProjectImageV1,
};

fn drone_pose(yaw_deg: f64) -> panobella_core::exif::ExifSummary {
    panobella_core::exif::ExifSummary {
        has_exif: true,
        capture_pose: Some(panobella_core::exif::CapturePoseSummary {
            yaw_deg: Some(yaw_deg),
            pitch_deg: Some(-2.0),
            roll_deg: Some(0.5),
            confidence: 0.95,
            source_kind: panobella_core::exif::CapturePoseSourceKind::Drone,
            tags_used: vec![
                "drone-dji:GimbalYawDegree".to_string(),
                "drone-dji:GimbalPitchDegree".to_string(),
                "drone-dji:GimbalRollDegree".to_string(),
            ],
        }),
        provenance: panobella_core::exif::ExifSummaryProvenance {
            capture_pose: panobella_core::exif::MetadataValueSource::Xmp,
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
        images: vec![0.0, 120.0, 240.0]
            .into_iter()
            .enumerate()
            .map(|(id, yaw_deg)| ProjectImageV1 {
                id: id as u32,
                image: ImageRef {
                    path: PathBuf::from(format!("drone-{id}.jpg")),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: Some(drone_pose(yaw_deg)),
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
            })
            .collect(),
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
fn metadata_placement_regression_pack_roundtrips_drone_priors() {
    let mut project = make_project();
    refresh_project_metadata_placement(&mut project, None, true);
    assert!(project.metadata_placement.detected_already_positioned);
    assert_eq!(project.metadata_placement.images.len(), 3);

    let cfg = build_alignment_metadata_placement_config(&project).unwrap();
    assert!(cfg.already_positioned);
    assert_eq!(cfg.priors.len(), 3);
    assert!(cfg
        .priors
        .iter()
        .all(|prior| prior.source_kind == panobella_core::exif::CapturePoseSourceKind::Drone));

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("m19-e3.project.json");
    project.save_json(&path).unwrap();
    let loaded = PanobellaProjectV1::load_json(&path).unwrap();
    let loaded_cfg = build_alignment_metadata_placement_config(&loaded).unwrap();
    assert!(loaded_cfg.already_positioned);
    assert_eq!(loaded_cfg.priors.len(), 3);
    assert!(loaded
        .metadata_placement
        .detection_reason
        .as_ref()
        .is_some_and(|text| text.contains("Detected already-positioned drone set")));
}
