use std::path::PathBuf;

use aurastitch_core::ba_backend::BaBackend;
use aurastitch_pipeline::Pipeline;
use aurastitch_project::{
    AuraProjectV1, ColorManagementSettingsV1, EditorUiStateV1, ImageRef,
    MetadataPlacementSettingsV1, OutputSettingsV1, PhotometricSettingsV1, ProjectImageV1,
    ProjectMetadataV1, SequenceAlignmentLockV1, SequenceCameraSeedV1, SequenceLockPolicyV1,
    SequenceSettingsV1,
};
use image::{Rgba, RgbaImage};
use tempfile::tempdir;

fn identity_rot() -> [[f64; 3]; 3] {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
}

fn rot_z_90() -> [[f64; 3]; 3] {
    [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]
}

fn write_test_images(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let img0 = RgbaImage::from_pixel(32, 16, Rgba([10, 20, 30, 255]));
    let img1 = RgbaImage::from_pixel(32, 16, Rgba([30, 40, 50, 255]));
    img0.save(dir.join("a.png")).unwrap();
    img1.save(dir.join("b.png")).unwrap();
}

fn base_project(_project_dir: &std::path::Path) -> AuraProjectV1 {
    AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            ProjectImageV1 {
                id: 0,
                image: ImageRef {
                    path: PathBuf::from("a.png"),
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
            },
            ProjectImageV1 {
                id: 1,
                image: ImageRef {
                    path: PathBuf::from("b.png"),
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
        metadata: ProjectMetadataV1::default(),
        metadata_placement: MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
            output_width: 64,
            output_height: 32,
            projection: aurastitch_core::Projection::Spherical,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

#[test]
fn observations_cache_key_includes_sequence_lock_camera_seeds() {
    let tmp = tempdir().unwrap();
    let proj_dir = tmp.path().join("proj");
    write_test_images(&proj_dir);
    let project_path = proj_dir.join("project.json");

    let mut p1 = base_project(&proj_dir);
    p1.sequence = Some(SequenceSettingsV1 {
        enabled: true,
        lock: SequenceLockPolicyV1 {
            lock_poses: true,
            ..Default::default()
        },
        alignment_lock: Some(SequenceAlignmentLockV1 {
            version: 1,
            created_at: None,
            cameras: vec![
                SequenceCameraSeedV1 {
                    rotation: identity_rot(),
                    translation: None,
                    focal_length_px: None,
                    lens: None,
                    ca: None,
                },
                SequenceCameraSeedV1 {
                    rotation: identity_rot(),
                    translation: None,
                    focal_length_px: None,
                    lens: None,
                    ca: None,
                },
            ],
            connected_pairs: vec![],
            reference_mean_reprojection_error_px: None,
        }),
    });

    let mut p2 = p1.clone();
    if let Some(seq) = p2.sequence.as_mut() {
        if let Some(lock) = seq.alignment_lock.as_mut() {
            lock.cameras[1].rotation = rot_z_90();
        }
    }

    // Shared cache directory so reuse would happen if the key is wrong.
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    let mut pipe = Pipeline::new(cache_dir);

    let a1 = pipe
        .compute_alignment_artifacts(&project_path, &p1, BaBackend::Noop)
        .unwrap();
    assert_eq!(a1.obs_schema.initial_cameras[1].rotation, identity_rot());

    let a2 = pipe
        .compute_alignment_artifacts(&project_path, &p2, BaBackend::Noop)
        .unwrap();

    // If the observation schema cache key does not include the sequence lock, this would reuse
    // the cached schema from p1 and keep identity rotation.
    assert_eq!(a2.obs_schema.initial_cameras[1].rotation, rot_z_90());
}
