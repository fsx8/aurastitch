//! Gravity leveling, end to end on synthetic captures.
//!
//! The solver pins image 0 to the identity, so the solved world inherits that
//! frame's roll and pitch. The capture metadata says where up is in each
//! camera; leveling must turn the solved world so that this direction is +y.

use aurastitch_core::alignment::initial_placement::{InitialPlacement, InitialPlacementConfig};
use aurastitch_core::alignment::matching::ControlPointMatch;
use aurastitch_core::alignment::metadata_placement::{
    MetadataPlacementConfig, MetadataPlacementPrior,
};
use aurastitch_core::exif::CapturePoseSourceKind;
use aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg as ypr;
use nalgebra::{Matrix3, Vector3};

const W: u32 = 1200;
const H: u32 = 900;
const F: f64 = 900.0;

fn project(rotation: &Matrix3<f64>, dir: &Vector3<f64>) -> Option<(f64, f64)> {
    let b = rotation.transpose() * dir;
    if b.z < 0.1 {
        return None;
    }
    let x = (f64::from(W) - 1.0) * 0.5 + F * b.x / b.z;
    let y = (f64::from(H) - 1.0) * 0.5 - F * b.y / b.z;
    (x >= 0.0 && y >= 0.0 && x < f64::from(W) && y < f64::from(H)).then_some((x, y))
}

/// Matches between consecutive images, from a deterministic cloud of
/// directions seen by the given world-from-camera rotations.
fn matches(rotations: &[Matrix3<f64>]) -> Vec<ControlPointMatch> {
    let mut out = Vec::new();
    for lat in (-88..=88).step_by(4) {
        for lon in (0..360).step_by(4) {
            let dir = ypr(f64::from(lon), f64::from(lat), 0.0) * Vector3::z();
            for i in 0..rotations.len() - 1 {
                if let (Some(a), Some(b)) = (
                    project(&rotations[i], &dir),
                    project(&rotations[i + 1], &dir),
                ) {
                    out.push(ControlPointMatch {
                        image_i: i as u32,
                        image_j: i as u32 + 1,
                        x_i: a.0 as f32,
                        y_i: a.1 as f32,
                        x_j: b.0 as f32,
                        y_j: b.1 as f32,
                        residual_px: 0.0,
                    });
                }
            }
        }
    }
    out
}

/// One prior per image, written the way `tag_prefix`'s metadata states it.
fn priors(
    poses: &[(f64, f64, f64)],
    source_kind: CapturePoseSourceKind,
    tags: &[&str],
    prior: impl Fn(f64, f64, f64) -> (Option<f64>, f64, f64),
) -> MetadataPlacementConfig {
    MetadataPlacementConfig {
        priors: poses
            .iter()
            .enumerate()
            .map(|(i, &(yaw, pitch, roll))| {
                let (yaw_deg, pitch, roll) = prior(yaw, pitch, roll);
                MetadataPlacementPrior {
                    image_idx: i as u32,
                    yaw_deg,
                    pitch_deg: Some(pitch),
                    roll_deg: Some(roll),
                    confidence: 0.9,
                    source_kind,
                    tags_used: tags.iter().map(|t| t.to_string()).collect(),
                }
            })
            .collect(),
        ..Default::default()
    }
}

/// Phone accelerometer: pitch and roll in the solver's convention, no yaw.
fn phone(poses: &[(f64, f64, f64)]) -> MetadataPlacementConfig {
    priors(
        poses,
        CapturePoseSourceKind::PhoneImu,
        &["apple-mn:AccelerationVector"],
        |_, pitch, roll| (None, pitch, roll),
    )
}

/// Largest angle between where a camera's true up ends up and +y.
fn worst_horizon_tilt_deg(
    poses: &[(f64, f64, f64)],
    config: Option<&MetadataPlacementConfig>,
) -> f64 {
    let truth: Vec<_> = poses.iter().map(|&(y, p, r)| ypr(y, p, r)).collect();
    let result = InitialPlacement::new(InitialPlacementConfig {
        initial_focal_length_px: F,
        ..Default::default()
    })
    .compute(&vec![(W, H); poses.len()], &matches(&truth), config)
    .unwrap();
    assert!(
        result.mean_reprojection_error < 1.0,
        "the fixture must solve, got {} px",
        result.mean_reprojection_error
    );
    result
        .cameras
        .iter()
        .zip(&truth)
        .map(|(camera, truth)| {
            let solved = Matrix3::from_fn(|i, j| camera.rotation[i][j]);
            let up = solved * truth.transpose() * Vector3::y();
            up.y.clamp(-1.0, 1.0).acos().to_degrees()
        })
        .fold(0.0, f64::max)
}

#[test]
fn a_rolled_phone_row_comes_out_level() {
    let poses: Vec<_> = (0..5).map(|i| (25.0 * f64::from(i), 0.0, 10.0)).collect();
    // Without gravity the world keeps image 0's roll.
    let raw = worst_horizon_tilt_deg(&poses, None);
    assert!((raw - 10.0).abs() < 0.5, "raw tilt {raw}");
    let leveled = worst_horizon_tilt_deg(&poses, Some(&phone(&poses)));
    assert!(leveled < 0.5, "horizon still {leveled} degrees off");
}

#[test]
fn a_pitched_ring_comes_out_level() {
    // Camera ups of a pitched ring fan out around the vertical and average to
    // it, so an estimate that ignores the solved poses sees no tilt here.
    let poses: Vec<_> = (0..12).map(|i| (30.0 * f64::from(i), -10.0, 0.0)).collect();
    let leveled = worst_horizon_tilt_deg(&poses, Some(&phone(&poses)));
    assert!(leveled < 0.5, "horizon still {leveled} degrees off");
}

#[test]
fn a_handheld_row_with_uneven_tilts_comes_out_level() {
    let poses = [
        (0.0, -7.0, 6.0),
        (24.0, 3.0, -2.0),
        (50.0, 5.0, 4.0),
        (71.0, -4.0, -5.0),
        (97.0, 2.0, 1.0),
    ];
    let leveled = worst_horizon_tilt_deg(&poses, Some(&phone(&poses)));
    assert!(leveled < 0.5, "horizon still {leveled} degrees off");
}

#[test]
fn a_set_starting_on_a_steep_frame_comes_out_level() {
    let poses = [
        (0.0, -60.0, 0.0),
        (10.0, -30.0, 0.0),
        (20.0, 0.0, 0.0),
        (45.0, 0.0, 0.0),
    ];
    let leveled = worst_horizon_tilt_deg(&poses, Some(&phone(&poses)));
    assert!(leveled < 0.5, "horizon still {leveled} degrees off");
}

#[test]
fn drone_and_photo_sphere_angles_use_their_own_signs() {
    // Both count pitch upwards (a gimbal at -90 looks straight down) and roll
    // clockwise, the opposite of the solver's pitch and roll.
    let poses: Vec<_> = (0..5).map(|i| (25.0 * f64::from(i), 12.0, 3.0)).collect();
    for (kind, tags) in [
        (
            CapturePoseSourceKind::Drone,
            [
                "drone-dji:GimbalPitchDegree",
                "drone-dji:GimbalRollDegree",
                "drone-dji:GimbalYawDegree",
            ],
        ),
        (
            CapturePoseSourceKind::PanoXmp,
            [
                "GPano:PoseHeadingDegrees",
                "GPano:PosePitchDegrees",
                "GPano:PoseRollDegrees",
            ],
        ),
    ] {
        let config = priors(&poses, kind, &tags, |yaw, pitch, roll| {
            (Some(yaw), -pitch, -roll)
        });
        let leveled = worst_horizon_tilt_deg(&poses, Some(&config));
        assert!(leveled < 0.5, "{kind:?}: horizon {leveled} degrees off");
    }
}
