use std::path::PathBuf;

use aurastitch_core::ba_backend::BaBackend;

fn rot_diff_l1(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
    let mut s = 0.0;
    for r in 0..3 {
        for c in 0..3 {
            s += (a[r][c] - b[r][c]).abs();
        }
    }
    s
}

#[test]
fn keep_existing_fixed_prefix_seeds_initial_cameras_from_prefix_ba() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();

    // Create three tiny inputs.
    let a = proj_dir.join("a.png");
    let b = proj_dir.join("b.png");
    let c = proj_dir.join("c.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([0, 255, 0, 255]),
    ))
    .save(&b)
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([0, 0, 255, 255]),
    ))
    .save(&c)
    .unwrap();

    // Base project with 2 images and manual CPs (slightly shifted) so BA produces a non-identity.
    let mut base = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: Some("ha".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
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
                    path: PathBuf::from("b.png"),
                    content_hash: Some("hb".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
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
        optimize: Some(aurastitch_project::ProjectOptimizeV1::default()),
        sequence: None,
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: (0..8)
                    .map(|k| {
                        let x = 10.0 + (k as f64) * 3.0;
                        let y = 5.0 + (k as f64) * 2.0;
                        aurastitch_core::control_points::ControlPoint {
                            id: Some(format!("cp{k}")),
                            image_i: 0,
                            image_j: 1,
                            point_i: [x, y],
                            point_j: [x + 2.0, y],
                            enabled: Some(true),
                            weight: Some(1.0),
                        }
                    })
                    .collect(),
            },
        )),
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
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    let base_path = proj_dir.join("project.json");
    base.save_json(&base_path).unwrap();

    let mut pipe = aurastitch_pipeline::Pipeline::new(cache);

    // First, compute BA for the base project.
    let base_art = pipe
        .compute_alignment_artifacts(&base_path, &base, BaBackend::InProcess)
        .unwrap();
    assert_eq!(base_art.cameras.len(), 2);
    let id_rot = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    assert!(
        rot_diff_l1(&base_art.cameras[1].rotation, &id_rot) > 1e-6,
        "expected non-identity rotation for image 1"
    );

    // Extend the project by appending an image and adding CPs to connect it.
    base.images.push(aurastitch_project::ProjectImageV1 {
        id: 2,
        image: aurastitch_project::ImageRef {
            path: PathBuf::from("c.png"),
            content_hash: Some("hc".into()),
            hash_algorithm: "sha256-first-1mb".into(),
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
    });
    // Lock the existing prefix [0,1] ("keep existing").
    base.optimize.as_mut().unwrap().fixed_images = vec![0, 1];

    // Add control points between image 1 and 2 so the new image can be placed.
    let cps = base.control_points.as_mut().unwrap();
    let aurastitch_core::control_points::ControlPoints::V1(v1) = cps else {
        panic!("expected V1 control points");
    };
    for k in 0..8 {
        let x = 12.0 + (k as f64) * 2.0;
        let y = 6.0 + (k as f64) * 2.0;
        v1.points
            .push(aurastitch_core::control_points::ControlPoint {
                id: Some(format!("cp12_{k}")),
                image_i: 1,
                image_j: 2,
                point_i: [x, y],
                point_j: [x + 1.5, y],
                enabled: Some(true),
                weight: Some(1.0),
            });
    }

    let ext_art = pipe
        .compute_alignment_artifacts(&base_path, &base, BaBackend::InProcess)
        .unwrap();
    assert_eq!(ext_art.cameras.len(), 3);

    // The fixed prefix should be seeded from the base BA and remain stable.
    assert!(
        rot_diff_l1(&ext_art.cameras[0].rotation, &base_art.cameras[0].rotation) < 1e-9,
        "image 0 rotation changed despite keep-existing"
    );
    assert!(
        rot_diff_l1(&ext_art.cameras[1].rotation, &base_art.cameras[1].rotation) < 1e-9,
        "image 1 rotation changed despite keep-existing"
    );
}
