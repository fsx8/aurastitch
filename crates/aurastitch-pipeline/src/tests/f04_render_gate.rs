//! A failed automatic alignment is rejected before rendering.

// ---
// Render gate: a failed
// automatic alignment must be rejected before rendering instead of silently
// producing an identity panorama (every image stacked at the identity
// rotation). Explicit intentional geometry must keep rendering.

use super::*;
use crate::{check_failed_auto_align_render, Pipeline, PipelineRunStats};
use aurastitch_core::ba_backend::BaBackend;
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_core::types::CameraPose;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

fn yaw_pose(yaw_deg: f64, focal: f64) -> CameraPose {
    let r = aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, 0.0, 0.0);
    CameraPose {
        rotation: [
            [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
            [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
            [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
        ],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    }
}

/// Extend [`minimal_project`] to `n` solid-color images (mutually
/// unalignable: no texture, so the real detector finds nothing).
fn minimal_project_n(tmp: &Path, n: usize) -> aurastitch_project::AuraProjectV1 {
    let mut project = minimal_project(tmp);
    project.images.clear();
    for i in 0..n {
        let path = tmp.join(format!("g{i}.png"));
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([(37 * (i + 1)) as u8, 0, 0, 255]),
        ))
        .save(&path)
        .unwrap();
        project.images.push(aurastitch_project::ProjectImageV1 {
            id: i as u32,
            image: aurastitch_project::ImageRef {
                path: PathBuf::from(format!("g{i}.png")),
                content_hash: Some(format!("h{i}")),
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
    project
}

fn identity_control_points_between_0_and_1() -> aurastitch_core::control_points::ControlPoints {
    aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![aurastitch_core::control_points::ControlPoint {
                id: Some("cp0".into()),
                image_i: 0,
                image_j: 1,
                point_i: [4.0, 4.0],
                point_j: [4.0, 4.0],
                enabled: Some(true),
                weight: Some(1.0),
            }],
        },
    )
}

#[test]
fn failed_auto_align_is_rejected_with_actionable_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project_n(dir.path(), 2);
    let images: Vec<image::DynamicImage> = (0..2)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let err = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect_err("failed auto-align must not render as identity");

    let msg = format!("{err:#}");
    assert!(
        msg.contains("render refused"),
        "message must say the render was refused: {msg}"
    );
    assert!(
        msg.contains("identity panorama"),
        "message must explain the identity-panorama consequence: {msg}"
    );
    assert!(
        msg.contains("Automatic alignment was attempted and failed"),
        "message must report the failed attempt: {msg}"
    );
    assert!(
        msg.contains("aurastitch align"),
        "message must list the alignment remedy: {msg}"
    );
    assert!(
        msg.contains("[1]") || msg.contains("1]"),
        "message should name the unlinked image(s): {msg}"
    );
}

#[test]
fn failed_auto_align_through_preview_and_final_render_entrypoints() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project_n(dir.path(), 2);
    let project_path = dir.path().join("p.aurastitch.json");
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    // Preview entrypoint.
    let preview_err = pipeline
        .stitch_preview(&project_path, &project, BaBackend::InProcess)
        .expect_err("preview must refuse a failed auto-align");
    assert!(
        format!("{preview_err:#}").contains("render refused"),
        "preview diagnostic: {preview_err:#}"
    );
    // Final-render entrypoint (the export paths funnel through it).
    let mut out = InMemoryTiledOutput::default();
    let render_err = pipeline
        .render_final_to_output(&project_path, &project, BaBackend::InProcess, &mut out)
        .expect_err("final render must refuse a failed auto-align");
    assert!(
        format!("{render_err:#}").contains("identity panorama"),
        "final render diagnostic: {render_err:#}"
    );
}

#[test]
fn persisted_camera_solution_renders_without_control_points() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project_n(dir.path(), 2);
    let cameras = vec![yaw_pose(0.0, 200.0), yaw_pose(90.0, 200.0)];
    let solution =
        aurastitch_project::build_camera_solution(&project, &cameras, "f04-test:solution", 0.5)
            .expect("solution must build for matching counts");
    let mut project = project;
    project.camera_solution = Some(solution);

    let images: Vec<image::DynamicImage> = (0..2)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let graph = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("explicit persisted geometry must keep rendering");
    assert!(graph.tracks.is_empty());
    // The persisted poses are seeded untouched.
    for (got, want) in graph.initial_cameras.iter().zip(cameras.iter()) {
        assert_eq!(&got.rotation, &want.rotation);
    }
}

#[test]
fn persisted_solution_covers_final_render_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project_n(dir.path(), 2);
    let cameras = vec![yaw_pose(0.0, 200.0), yaw_pose(45.0, 200.0)];
    let solution =
        aurastitch_project::build_camera_solution(&project, &cameras, "f04-test:solution", 0.5)
            .unwrap();
    let mut project = project;
    project.camera_solution = Some(solution);
    let project_path = dir.path().join("p.aurastitch.json");
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut out = InMemoryTiledOutput::default();
    pipeline
        .render_final_to_output(&project_path, &project, BaBackend::InProcess, &mut out)
        .expect("valid persisted solution must render with zero control points");
}

#[test]
fn sequence_alignment_lock_counts_as_explicit_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project_n(dir.path(), 2);
    project.sequence = Some(aurastitch_project::SequenceSettingsV1 {
        enabled: true,
        lock: aurastitch_project::SequenceLockPolicyV1 {
            lock_poses: true,
            ..Default::default()
        },
        alignment_lock: Some(aurastitch_project::SequenceAlignmentLockV1 {
            version: 1,
            created_at: None,
            cameras: vec![
                aurastitch_project::SequenceCameraSeedV1 {
                    rotation: yaw_pose(0.0, 200.0).rotation,
                    translation: None,
                    focal_length_px: Some(200.0),
                    lens: None,
                    ca: None,
                },
                aurastitch_project::SequenceCameraSeedV1 {
                    rotation: yaw_pose(60.0, 200.0).rotation,
                    translation: None,
                    focal_length_px: Some(200.0),
                    lens: None,
                    ca: None,
                },
            ],
            connected_pairs: Vec::new(),
            reference_mean_reprojection_error_px: None,
        }),
    });

    let images: Vec<image::DynamicImage> = (0..2)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("sequence alignment lock is explicit per-image geometry");
}

#[test]
fn metadata_placement_priors_covering_every_image_pass_gate() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project_n(dir.path(), 2);
    let prior = |idx: u32, yaw: f64| aurastitch_core::alignment::MetadataPlacementPrior {
        image_idx: idx,
        yaw_deg: Some(yaw),
        pitch_deg: Some(0.0),
        roll_deg: Some(0.0),
        confidence: 1.0,
        source_kind: aurastitch_core::exif::CapturePoseSourceKind::Drone,
        tags_used: Vec::new(),
    };
    project.metadata_placement = aurastitch_project::MetadataPlacementSettingsV1 {
        enabled: true,
        images: BTreeMap::from([
            (
                0,
                aurastitch_project::MetadataPlacementImageV1 {
                    enabled: true,
                    prior: Some(prior(0, 0.0)),
                    warning: None,
                },
            ),
            (
                1,
                aurastitch_project::MetadataPlacementImageV1 {
                    enabled: true,
                    prior: Some(prior(1, 60.0)),
                    warning: None,
                },
            ),
        ]),
        ..Default::default()
    };

    let images: Vec<image::DynamicImage> = (0..2)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("full-coverage per-image placement priors are explicit geometry");
}

#[test]
fn partial_metadata_placement_priors_do_not_pass_gate() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project_n(dir.path(), 2);
    project.metadata_placement = aurastitch_project::MetadataPlacementSettingsV1 {
        enabled: true,
        images: BTreeMap::from([(
            0,
            aurastitch_project::MetadataPlacementImageV1 {
                enabled: true,
                prior: Some(aurastitch_core::alignment::MetadataPlacementPrior {
                    image_idx: 0,
                    yaw_deg: Some(0.0),
                    pitch_deg: Some(0.0),
                    roll_deg: Some(0.0),
                    confidence: 1.0,
                    source_kind: aurastitch_core::exif::CapturePoseSourceKind::Drone,
                    tags_used: Vec::new(),
                }),
                warning: None,
            },
        )]),
        ..Default::default()
    };

    let images: Vec<image::DynamicImage> = (0..2)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let err = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect_err("partial priors leave image 1 at identity");
    assert!(format!("{err:#}").contains("render refused"));
}

#[test]
fn single_image_project_renders_without_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project_n(dir.path(), 1);
    let images = vec![image::open(dir.path().join("g0.png")).unwrap()];
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("single-image render is legitimate without alignment");
}

#[test]
fn planar_mosaic_mode_is_not_gated() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project_n(dir.path(), 2);
    project.stitch_mode = aurastitch_core::types::StitchMode::PlanarMosaic;
    let images: Vec<image::DynamicImage> = (0..2)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("planar mosaic geometry does not come from rotation BA");
}

#[test]
fn manual_control_points_connecting_all_images_pass_gate() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project_n(dir.path(), 2);
    project.control_points = Some(identity_control_points_between_0_and_1());
    let images: Vec<image::DynamicImage> = (0..2)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("connected manual control points are usable geometry");
}

#[test]
fn manual_control_points_leaving_an_image_unconnected_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project_n(dir.path(), 3);
    project.control_points = Some(identity_control_points_between_0_and_1());
    let images: Vec<image::DynamicImage> = (0..3)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let err = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect_err("image 2 would stay identity-pinned");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("[2]"),
        "message must name the unconnected image: {msg}"
    );
    assert!(
        msg.contains("control points"),
        "message must reference the control-point state: {msg}"
    );
}

#[test]
fn disabled_image_is_exempt_from_connectivity_requirement() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project_n(dir.path(), 3);
    project.images[2].enabled = false;
    project.control_points = Some(identity_control_points_between_0_and_1());
    let images: Vec<image::DynamicImage> = (0..3)
        .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
        .collect();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .expect("a disabled image must not fail an otherwise-connected render");
}

#[test]
fn gate_helper_unit_cases() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project_n(dir.path(), 2);

    // Zero tracks over two required images: rejected.
    let err = check_failed_auto_align_render(&project, 2, &[], Some("no pairs"))
        .expect_err("empty tracks must be rejected");
    assert!(format!("{err:#}").contains("no pairs"));

    // Two tracks linking 0-1 and 1-2 over three images: connected.
    let obs = |idx: u32| aurastitch_core::observations::Observation2D {
        image_idx: idx,
        x_px: 1.0,
        y_px: 1.0,
        weight: 1.0,
        enabled: true,
        source: aurastitch_core::observations::ObsSource::ManualControlPoint,
        user_id: None,
    };
    let tracks = vec![vec![obs(0), obs(1)], vec![obs(1), obs(2)]];
    let project3 = minimal_project_n(dir.path(), 3);
    check_failed_auto_align_render(&project3, 3, &tracks, None)
        .expect("a chain 0-1-2 connects all three images");

    // Tracks linking only 0-1 over three images: rejected, 2 stranded.
    let tracks = vec![vec![obs(0), obs(1)]];
    let err = check_failed_auto_align_render(&project3, 3, &tracks, None)
        .expect_err("image 2 unconnected");
    assert!(format!("{err:#}").contains("[2]"));

    // Disabled image 2: exempt, same tracks pass.
    let mut project3_disabled = project3.clone();
    project3_disabled.images[2].enabled = false;
    check_failed_auto_align_render(&project3_disabled, 3, &tracks, None)
        .expect("disabled image is exempt");
}
