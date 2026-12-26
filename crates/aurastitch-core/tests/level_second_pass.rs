//! Level-in-second-pass: the horizon solved from line constraints.
//!
//! Synthetic tilted-world fixtures: a shared world rotation is solved from
//! horizontal/vertical line constraints only after the main solve, mirroring
//! the engine's y-up conventions (`lens::bearing_from_pixel_yup`), and the
//! degenerate-input skip reasons are pinned.

use aurastitch_core::ba::{
    apply_level_second_pass, level_second_pass_plan, level_second_pass_plan_v2,
};
use aurastitch_core::lens::LensParams;
use aurastitch_core::observations::schema::ObservationsV1;
use aurastitch_core::types::{CameraPose, StraightenConstraint};
use nalgebra::{Matrix3, Vector3};

/// Pixel for a camera-frame bearing under the engine's y-up convention
/// (`lens::bearing_from_pixel_yup`): v negates camera y at the pixel boundary.
fn pixel_for_bearing(p: &LensParams, b: Vector3<f64>) -> [f64; 2] {
    let b = b.normalize();
    [p.cx + p.fx * (b.x / b.z), p.cy - p.fx * (b.y / b.z)]
}

fn identity_pose(focal: f64) -> CameraPose {
    CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    }
}

/// Observations schema with a single identity camera (only image sizes and
/// initial cameras feed the constraint bearing math).
fn single_camera_obs(focal: f64) -> ObservationsV1 {
    ObservationsV1 {
        version: 1,
        observations: vec![],
        image_sizes: vec![(1000, 1000)],
        initial_cameras: vec![identity_pose(focal)],
    }
}

struct TiltedFixture {
    obs: ObservationsV1,
    constraints: Vec<StraightenConstraint>,
    /// Camera-frame bearings of the horizontal-line endpoints (the pixels in
    /// `constraints` were projected from these).
    horizontal_bearings: [Vector3<f64>; 2],
    /// Camera-frame bearings of the vertical-line endpoints.
    vertical_bearings: [Vector3<f64>; 2],
    /// The tilt applied to the world content; the constraint-derived up is
    /// `tilt * world_up`.
    tilt: Matrix3<f64>,
}

/// Build a fixture whose world content is tilted by `Rx(pitch) * Rz(roll)`
/// (the render-time straightening composition): one horizontal line (on the
/// true horizon y=0 plane, tilted) and one vertical line (spanning the true
/// up direction, tilted), both observed by an identity camera.
fn tilted_fixture(pitch_deg: f64, roll_deg: f64) -> TiltedFixture {
    let p = LensParams::from_image_size_default(1000, 1000);
    let pitch = pitch_deg.to_radians();
    let roll = roll_deg.to_radians();
    let (sp, cp) = pitch.sin_cos();
    let (sr, cr) = roll.sin_cos();
    let tilt = Matrix3::new(cp * cr, -sr, sp * cr, cp * sr, cr, sp * sr, -sp, 0.0, cp);

    let world_h = [Vector3::new(0.3, 0.0, 1.0), Vector3::new(-0.25, 0.0, 1.2)];
    let world_v = [Vector3::new(0.2, -0.5, 1.0), Vector3::new(0.2, 0.5, 1.0)];

    let horizontal_bearings = [tilt * world_h[0], tilt * world_h[1]];
    let vertical_bearings = [tilt * world_v[0], tilt * world_v[1]];

    let constraints = vec![
        StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: pixel_for_bearing(&p, horizontal_bearings[0]),
            point_b: pixel_for_bearing(&p, horizontal_bearings[1]),
        },
        StraightenConstraint::VerticalLine {
            image_idx: 0,
            point_a: pixel_for_bearing(&p, vertical_bearings[0]),
            point_b: pixel_for_bearing(&p, vertical_bearings[1]),
        },
    ];

    TiltedFixture {
        obs: single_camera_obs(p.fx),
        constraints,
        horizontal_bearings,
        vertical_bearings,
        tilt,
    }
}

fn camera_rotation(cam: &CameraPose) -> Matrix3<f64> {
    Matrix3::new(
        cam.rotation[0][0],
        cam.rotation[0][1],
        cam.rotation[0][2],
        cam.rotation[1][0],
        cam.rotation[1][1],
        cam.rotation[1][2],
        cam.rotation[2][0],
        cam.rotation[2][1],
        cam.rotation[2][2],
    )
}

#[test]
fn second_pass_levels_a_tilted_world() {
    let fixture = tilted_fixture(6.0, 4.0);
    let cameras = vec![identity_pose(
        fixture.obs.initial_cameras[0].focal_length_px,
    )];

    let plan = level_second_pass_plan(&fixture.obs, &cameras, &fixture.constraints).unwrap();
    assert!(
        plan.applied,
        "tilted fixture must produce a plan: {:?}",
        plan.skipped_reason
    );
    assert_eq!(plan.skipped_reason, None);
    assert_eq!(plan.horizontal_lines, 1);
    assert_eq!(plan.vertical_lines, 1);

    // The constraint-derived up is the tilted world up; its tilt from world
    // up must be reported.
    let tilted_up = fixture.tilt * Vector3::new(0.0, 1.0, 0.0);
    let expected_tilt = tilted_up.y.clamp(-1.0, 1.0).acos().to_degrees();
    assert!(
        (plan.mean_tilt_before_deg - expected_tilt).abs() < 1e-6,
        "mean_tilt_before_deg {} vs expected {}",
        plan.mean_tilt_before_deg,
        expected_tilt
    );

    // Applying the shared rotation to the solved poses levels every
    // constraint: horizontal endpoints land on the horizon plane (y = 0),
    // the vertical line's plane normal becomes horizontal (the line is
    // vertical).
    let mut solved = cameras.clone();
    apply_level_second_pass(&mut solved, &plan);
    let leveled = camera_rotation(&solved[0]);
    for b in fixture.horizontal_bearings.iter() {
        let w = leveled * b;
        assert!(
            w.y.abs() < 1e-6,
            "horizontal endpoint must be on the horizon after leveling, got y={}",
            w.y
        );
    }
    let n = (leveled * fixture.vertical_bearings[0])
        .cross(&(leveled * fixture.vertical_bearings[1]))
        .normalize();
    assert!(
        n.y.abs() < 1e-6,
        "vertical line normal must be horizontal after leveling, got y={}",
        n.y
    );
}

#[test]
fn second_pass_is_idempotent_after_application() {
    let fixture = tilted_fixture(-3.0, 7.0);
    let cameras = vec![identity_pose(
        fixture.obs.initial_cameras[0].focal_length_px,
    )];

    let plan = level_second_pass_plan(&fixture.obs, &cameras, &fixture.constraints).unwrap();
    assert!(plan.applied);
    let mut solved = cameras.clone();
    apply_level_second_pass(&mut solved, &plan);

    let re = level_second_pass_plan(&fixture.obs, &solved, &fixture.constraints).unwrap();
    assert!(!re.applied);
    assert_eq!(re.skipped_reason, Some("already_level"));
    assert!(re.mean_tilt_before_deg < 1e-4);
}

#[test]
fn second_pass_translations_rotate_with_the_world() {
    let fixture = tilted_fixture(5.0, 5.0);
    let mut cameras = vec![identity_pose(
        fixture.obs.initial_cameras[0].focal_length_px,
    )];
    cameras[0].translation = Some([0.1, 0.2, 0.3]);

    let plan = level_second_pass_plan(&fixture.obs, &cameras, &fixture.constraints).unwrap();
    assert!(plan.applied);
    apply_level_second_pass(&mut cameras, &plan);

    let t = cameras[0].translation.expect("translation stays set");
    let expected = plan.rotation * Vector3::new(0.1, 0.2, 0.3);
    for (a, b) in t.iter().zip(expected.iter()) {
        assert!(
            (a - b).abs() < 1e-12,
            "translation must rotate with the world"
        );
    }
}

#[test]
fn second_pass_no_constraints_is_a_skip() {
    let fixture = tilted_fixture(6.0, 4.0);
    let cameras = vec![identity_pose(
        fixture.obs.initial_cameras[0].focal_length_px,
    )];
    let plan = level_second_pass_plan(&fixture.obs, &cameras, &[]).unwrap();
    assert!(!plan.applied);
    assert_eq!(
        plan.skipped_reason,
        Some("no_horizontal_vertical_constraints")
    );
    assert_eq!(plan.rotation, Matrix3::identity());
}

#[test]
fn second_pass_single_vertical_line_is_insufficient() {
    let p = LensParams::from_image_size_default(1000, 1000);
    // One (tilted) vertical line: its plane normal is a single constraint
    // direction, which underdetermines the horizon.
    let tilted_v = [
        pixel_for_bearing(&p, Vector3::new(0.25, -0.45, 1.0)),
        pixel_for_bearing(&p, Vector3::new(0.18, 0.52, 1.0)),
    ];
    let obs = single_camera_obs(p.fx);
    let cameras = vec![identity_pose(p.fx)];
    let plan = level_second_pass_plan(
        &obs,
        &cameras,
        &[StraightenConstraint::VerticalLine {
            image_idx: 0,
            point_a: tilted_v[0],
            point_b: tilted_v[1],
        }],
    )
    .unwrap();
    assert!(!plan.applied);
    assert_eq!(plan.skipped_reason, Some("insufficient_constraints"));
    assert_eq!(plan.vertical_lines, 1);
}

#[test]
fn second_pass_degenerate_line_is_insufficient() {
    let p = LensParams::from_image_size_default(1000, 1000);
    let obs = single_camera_obs(p.fx);
    let cameras = vec![identity_pose(p.fx)];
    // Two identical points: the "line" carries no direction at all.
    let plan = level_second_pass_plan(
        &obs,
        &cameras,
        &[StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: [500.0, 300.0],
            point_b: [500.0, 300.0],
        }],
    )
    .unwrap();
    assert!(!plan.applied);
    assert_eq!(plan.skipped_reason, Some("insufficient_constraints"));
}

#[test]
fn second_pass_already_level_world_is_a_silent_skip() {
    let p = LensParams::from_image_size_default(1000, 1000);
    // Constraints that are already level (horizontal line on y=0, vertical
    // line along up): the plan must not rotate anything.
    let h = [
        pixel_for_bearing(&p, Vector3::new(0.3, 0.0, 1.0)),
        pixel_for_bearing(&p, Vector3::new(-0.25, 0.0, 1.2)),
    ];
    let v = [
        pixel_for_bearing(&p, Vector3::new(0.2, -0.5, 1.0)),
        pixel_for_bearing(&p, Vector3::new(0.2, 0.5, 1.0)),
    ];
    let obs = single_camera_obs(p.fx);
    let cameras = vec![identity_pose(p.fx)];
    let plan = level_second_pass_plan(
        &obs,
        &cameras,
        &[
            StraightenConstraint::HorizontalLine {
                image_idx: 0,
                point_a: h[0],
                point_b: h[1],
            },
            StraightenConstraint::VerticalLine {
                image_idx: 0,
                point_a: v[0],
                point_b: v[1],
            },
        ],
    )
    .unwrap();
    assert!(!plan.applied);
    assert_eq!(plan.skipped_reason, Some("already_level"));
    assert_eq!(plan.rotation, Matrix3::identity());
}

#[test]
fn second_pass_is_deterministic_and_v2_matches_v1() {
    let fixture = tilted_fixture(6.0, 4.0);
    let cameras = vec![identity_pose(
        fixture.obs.initial_cameras[0].focal_length_px,
    )];

    let a = level_second_pass_plan(&fixture.obs, &cameras, &fixture.constraints).unwrap();
    let b = level_second_pass_plan(&fixture.obs, &cameras, &fixture.constraints).unwrap();
    assert_eq!(a, b);
    for i in 0..3 {
        for j in 0..3 {
            assert_eq!(a.rotation[(i, j)].to_bits(), b.rotation[(i, j)].to_bits());
        }
    }

    let obs_v2 = aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations: vec![],
        image_sizes: fixture.obs.image_sizes.clone(),
        initial_cameras: fixture.obs.initial_cameras.clone(),
        lens_groups: vec![],
        image_lens_group_ids: vec![],
        optimize: Default::default(),
        viewpoint_images: vec![],
        rig: None,
    };
    let v2 = level_second_pass_plan_v2(&obs_v2, &cameras, &fixture.constraints).unwrap();
    assert_eq!(v2, a);
}

/// Vertical lines seen by a camera looking `pitch_deg` above the horizon, each through
/// two points at elevations around the view direction.
fn verticals_seen_at(pitch_deg: f64) -> (LensParams, Matrix3<f64>, [[[f64; 2]; 2]; 2]) {
    let p = LensParams::from_image_size_default(1000, 1000);
    let (s, c) = pitch_deg.to_radians().sin_cos();
    // World from camera: forward (0, sin, cos), up (0, cos, -sin).
    let truth = Matrix3::new(1.0, 0.0, 0.0, 0.0, c, s, 0.0, -s, c);
    let lines = [-0.25, 0.25].map(|x| {
        [-12.0f64, 12.0].map(|offset| {
            let elevation = (pitch_deg + offset).to_radians();
            pixel_for_bearing(
                &p,
                truth.transpose() * Vector3::new(x, elevation.tan(), 1.0),
            )
        })
    });
    (p, truth, lines)
}

#[test]
fn second_pass_keeps_a_steeply_pitched_view_upright() {
    for pitch_deg in [65.0f64, 46.0, 30.0, -30.0, -46.0, -65.0] {
        let (p, truth, lines) = verticals_seen_at(pitch_deg);
        let constraints = lines.map(|[point_a, point_b]| StraightenConstraint::VerticalLine {
            image_idx: 0,
            point_a,
            point_b,
        });
        let plan = level_second_pass_plan(
            &single_camera_obs(p.fx),
            &[identity_pose(p.fx)],
            &constraints,
        )
        .unwrap();
        assert!(plan.applied, "{:?}", plan.skipped_reason);
        assert!(
            (plan.mean_tilt_before_deg - pitch_deg.abs()).abs() < 1e-6,
            "pitch {pitch_deg}: tilt {}",
            plan.mean_tilt_before_deg
        );
        let up = plan.rotation * (truth.transpose() * Vector3::y());
        assert!((up - Vector3::y()).norm() < 1e-9, "pitch {pitch_deg}: {up}");
    }
}

#[test]
fn second_pass_ignores_a_vertical_line_without_length() {
    let (p, truth, lines) = verticals_seen_at(10.0);
    let line = |point_a, point_b| StraightenConstraint::VerticalLine {
        image_idx: 0,
        point_a,
        point_b,
    };
    // Both ends on (almost) the same spot: the direction between them is
    // rounding noise, here across the real verticals.
    let spot = [700.0, 450.0];
    let constraints = [
        line(lines[0][0], lines[0][1]),
        line(lines[1][0], lines[1][1]),
        line(spot, [spot[0] + 1e-9, spot[1]]),
    ];
    let plan = level_second_pass_plan(
        &single_camera_obs(p.fx),
        &[identity_pose(p.fx)],
        &constraints,
    )
    .unwrap();
    let up = plan.rotation * (truth.transpose() * Vector3::y());
    let tilt = up.y.clamp(-1.0, 1.0).acos().to_degrees();
    assert!(tilt < 0.01, "a line without length tilts by {tilt} degrees");
}
