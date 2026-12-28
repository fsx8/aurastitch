//! A stereo rig with per-eye control points keeps rendering.

// Gate: rig support. A stereo rig with only per-eye control points is
// connected through the rig's locked slot rotations (the solver groups each
// locked instance onto one anchor rotation), so it must keep rendering.

use super::*;
use crate::Pipeline;
use std::path::PathBuf;

fn stereo_like_project(
    dir: &std::path::Path,
    lock_rotation: bool,
) -> aurastitch_project::AuraProjectV1 {
    let mut project = minimal_project(dir);
    // Third/forth images: two instances x two slots.
    for i in 2..4 {
        let path = dir.join(format!("s{i}.png"));
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([i as u8 * 40, 90, 90, 255]),
        ))
        .save(&path)
        .unwrap();
        project.images.push(aurastitch_project::ProjectImageV1 {
            id: i,
            image: aurastitch_project::ImageRef {
                path: PathBuf::from(format!("s{i}.png")),
                content_hash: Some(format!("hs{i}")),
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
    }
    let identity = [[1.0f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    project.rig = Some(aurastitch_project::ProjectRigV1 {
        version: 1,
        name: "stereo".into(),
        slots: vec![
            aurastitch_project::RigSlotV1 {
                id: "left".into(),
                label: "Left".into(),
                rotation_rig_from_cam: identity,
                translation_rig: Some([0.0, 0.0, 0.0]),
                lock_rotation,
                lock_translation: true,
            },
            aurastitch_project::RigSlotV1 {
                id: "right".into(),
                label: "Right".into(),
                rotation_rig_from_cam: identity,
                translation_rig: Some([0.06, 0.0, 0.0]),
                lock_rotation,
                lock_translation: true,
            },
        ],
        instances: vec![
            aurastitch_project::RigInstanceV1 {
                id: "shot0001".into(),
                slots: BTreeMap::from([("left".to_string(), 0u32), ("right".to_string(), 1u32)]),
            },
            aurastitch_project::RigInstanceV1 {
                id: "shot0002".into(),
                slots: BTreeMap::from([("left".to_string(), 2u32), ("right".to_string(), 3u32)]),
            },
        ],
    });
    // Per-eye control points only: left images link to each other, right
    // images link to each other, no cross-eye CPs.
    project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![
                aurastitch_core::control_points::ControlPoint {
                    id: Some("l".into()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [8.0, 8.0],
                    point_j: [8.0, 8.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
                aurastitch_core::control_points::ControlPoint {
                    id: Some("r".into()),
                    image_i: 1,
                    image_j: 3,
                    point_i: [8.0, 8.0],
                    point_j: [8.0, 8.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                },
            ],
        },
    ));
    project
}

fn images_for(dir: &std::path::Path, n: u32) -> Vec<image::DynamicImage> {
    (0..n)
        .map(|i| {
            let p = if i < 2 {
                dir.join(if i == 0 { "a.png" } else { "b.png" })
            } else {
                dir.join(format!("s{i}.png"))
            };
            image::open(p).unwrap()
        })
        .collect()
}

#[test]
fn rig_locked_slots_join_disconnected_eye_components() {
    let dir = tempfile::tempdir().unwrap();
    let project = stereo_like_project(dir.path(), true);
    let images = images_for(dir.path(), 4);
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("locked rig slots provide the cross-eye geometry");
}

#[test]
fn unlocked_rig_slots_do_not_join_components() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = stereo_like_project(dir.path(), false);
    // An unlocked-rotation rig provides no relative rotation geometry: the
    // right-eye rotations are free parameters, so the per-eye components
    // remain unlinked and the gate must fire.
    project.stereo = None;
    let images = images_for(dir.path(), 4);
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let err = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect_err("unlocked rig slots leave the eye components unlinked");
    assert!(format!("{err:#}").contains("render refused"));
}
