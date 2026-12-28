use std::collections::BTreeMap;
use std::path::PathBuf;

use aurastitch_core::ba_backend::BaBackend;
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_pipeline::Pipeline;

fn write_pattern(path: &std::path::Path, seed: u8) {
    let mut img = image::RgbaImage::new(64, 32);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x.wrapping_mul(13) ^ y.wrapping_mul(7)) as u8).wrapping_add(seed);
            img.put_pixel(x, y, image::Rgba([v, 255 - v, v ^ 0x5A, 255]));
        }
    }
    img.save(path).unwrap();
}

fn img_ref(path: &str) -> aurastitch_project::ImageRef {
    aurastitch_project::ImageRef {
        path: PathBuf::from(path),
        content_hash: None,
        hash_algorithm: "sha256-first-1mb".to_string(),
        hash_mtime: None,
        hash_size: None,
    }
}

fn proj_img(id: u32, path: &str) -> aurastitch_project::ProjectImageV1 {
    aurastitch_project::ProjectImageV1 {
        id,
        image: img_ref(path),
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
fn stereo_final_render_outputs_two_eyes_with_locked_seams_and_baseline_translations() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();

    // Two capture instances (inst0, inst1), each with left/right.
    write_pattern(&job.join("l0.png"), 1);
    write_pattern(&job.join("r0.png"), 2);
    write_pattern(&job.join("l1.png"), 3);
    write_pattern(&job.join("r1.png"), 4);

    let rig = aurastitch_project::ProjectRigV1 {
        version: 1,
        name: "stereo".to_string(),
        slots: vec![
            aurastitch_project::RigSlotV1 {
                id: "left".to_string(),
                label: "Left".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
            aurastitch_project::RigSlotV1 {
                id: "right".to_string(),
                label: "Right".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec![
            aurastitch_project::RigInstanceV1 {
                id: "inst0".to_string(),
                slots: BTreeMap::from_iter([
                    ("left".to_string(), 0u32),
                    ("right".to_string(), 1u32),
                ]),
            },
            aurastitch_project::RigInstanceV1 {
                id: "inst1".to_string(),
                slots: BTreeMap::from_iter([
                    ("left".to_string(), 2u32),
                    ("right".to_string(), 3u32),
                ]),
            },
        ],
    };

    let stereo = aurastitch_project::StereoSettingsV1 {
        enabled: true,
        baseline_m: 0.064,
        left_slot_id: "left".to_string(),
        right_slot_id: "right".to_string(),
        convergence: aurastitch_project::StereoConvergenceV1::default(),
        lock_seams_across_eyes: true,
    };

    // Minimal manual control points to connect instances within each eye.
    let cps = aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![
                // left eye: l0(0) <-> l1(2)
                aurastitch_core::control_points::ControlPoint {
                    id: Some("l_cp0".to_string()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [10.0, 10.0],
                    point_j: [10.0, 10.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("l_cp1".to_string()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [30.0, 12.0],
                    point_j: [30.0, 12.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                // right eye: r0(1) <-> r1(3)
                aurastitch_core::control_points::ControlPoint {
                    id: Some("r_cp0".to_string()),
                    image_i: 1,
                    image_j: 3,
                    point_i: [12.0, 9.0],
                    point_j: [12.0, 9.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("r_cp1".to_string()),
                    image_i: 1,
                    image_j: 3,
                    point_i: [28.0, 15.0],
                    point_j: [28.0, 15.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
            ],
        },
    );

    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: vec![
            proj_img(0, "l0.png"),
            proj_img(1, "r0.png"),
            proj_img(2, "l1.png"),
            proj_img(3, "r1.png"),
        ],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: Some(cps),
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: Some(rig),
        stereo: Some(stereo),
        photometric: {
            // This test exercises seam locking across eyes; the seam
            // solver is opt-in (default off), so enable it explicitly.
            aurastitch_project::PhotometricSettingsV1 {
                seam: "on".to_string(),
                ..Default::default()
            }
        },
        output: aurastitch_project::OutputSettingsV1 {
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
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 128,
            output_height: 64,
            projection: aurastitch_core::types::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    project.validate_basic().unwrap();

    let project_path = job.join("project.json");
    // Only used to establish project_dir.
    project.save_json(&project_path).unwrap();

    let cache_dir = tmp.path().join(".aurastitch-cache");
    let mut pipe = Pipeline::new(cache_dir);
    pipe.set_gpu_enabled(false);
    pipe.set_metrics_enabled(false);

    let mut out_l = InMemoryTiledOutput::default();
    let mut out_r = InMemoryTiledOutput::default();
    let (left_res, right_res) = pipe
        .render_final_stereo_to_outputs(
            &project_path,
            &project,
            BaBackend::InProcess,
            &mut out_l,
            &mut out_r,
        )
        .unwrap();

    // Capture run-1 artifacts for determinism checks.
    let (seam_w1, seam_h1, seam_labels_l1) = match left_res.3.as_ref().expect("left seam") {
        aurastitch_core::seam::SeamMap::LabelMap {
            width,
            height,
            labels,
        } => (*width, *height, labels.clone()),
    };
    let (_seam_w1r, _seam_h1r, seam_labels_r1) = match right_res.3.as_ref().expect("right seam") {
        aurastitch_core::seam::SeamMap::LabelMap {
            width,
            height,
            labels,
        } => (*width, *height, labels.clone()),
    };
    let img_l1 = out_l.into_image_rgba8().unwrap();
    let img_r1 = out_r.into_image_rgba8().unwrap();
    let img_l1_raw = img_l1.as_raw().to_vec();
    let img_r1_raw = img_r1.as_raw().to_vec();

    // Seam locking: the same seam boundaries/labels are reused.
    assert_eq!(seam_labels_l1, seam_labels_r1);

    assert_eq!(img_l1.dimensions(), img_r1.dimensions());

    // Parallax/baseline: images should not be identical.
    assert_ne!(img_l1_raw, img_r1_raw);

    // BA should have propagated rig baseline into per-image translations.
    for cam in &left_res.1 {
        let t = cam.translation.expect("left camera translation");
        assert!(t[0] < 0.0, "expected left eye translation x<0, got {:?}", t);
    }
    for cam in &right_res.1 {
        let t = cam.translation.expect("right camera translation");
        assert!(
            t[0] > 0.0,
            "expected right eye translation x>0, got {:?}",
            t
        );
    }

    // Determinism: rerun and compare seams + pixels.
    let mut out_l2 = InMemoryTiledOutput::default();
    let mut out_r2 = InMemoryTiledOutput::default();
    let (left_res2, right_res2) = pipe
        .render_final_stereo_to_outputs(
            &project_path,
            &project,
            BaBackend::InProcess,
            &mut out_l2,
            &mut out_r2,
        )
        .unwrap();

    let (seam_w2, seam_h2, seam_labels_l2) = match left_res2.3.as_ref().expect("left seam") {
        aurastitch_core::seam::SeamMap::LabelMap {
            width,
            height,
            labels,
        } => (*width, *height, labels.clone()),
    };
    let (_seam_w2r, _seam_h2r, seam_labels_r2) = match right_res2.3.as_ref().expect("right seam") {
        aurastitch_core::seam::SeamMap::LabelMap {
            width,
            height,
            labels,
        } => (*width, *height, labels.clone()),
    };
    assert_eq!((seam_w1, seam_h1), (seam_w2, seam_h2));
    assert_eq!(seam_labels_l1, seam_labels_l2);
    assert_eq!(seam_labels_r1, seam_labels_r2);

    let img_l2 = out_l2.into_image_rgba8().unwrap();
    let img_r2 = out_r2.into_image_rgba8().unwrap();
    assert_eq!(img_l1_raw, img_l2.as_raw().to_vec());
    assert_eq!(img_r1_raw, img_r2.as_raw().to_vec());
}
