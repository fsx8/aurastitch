//! Tests of the solvers.

use nalgebra::{Matrix3, Vector3};

use crate::lens::bearing_to_pixel_yup;
use crate::observations::schema as obs_schema;
use crate::types::{CameraPose, Observation, ObservationsV1, StraightenConstraint};

use super::geometry::bearing_to_pixel_pinhole_yup;
use super::rotation_init::{
    kabsch_rotation, kabsch_rotation_weighted, max_spanning_tree, PairAccum,
};
use super::v2_camera::rs_apply_for_projection_v2;
use super::v2_lens::optimize_lens_groups_v2;
use super::v2_objective::objective_tracks_v2;
use super::v2_pose::rotations_from_tracks_v2;
use super::*;

#[test]
fn fixed_prefix_keeps_its_seeds_and_carries_new_images_along() {
    let arr = |m: Matrix3<f64>| -> [[f64; 3]; 3] {
        std::array::from_fn(|i| std::array::from_fn(|j| m[(i, j)]))
    };
    let pose = |m: Matrix3<f64>, f: f64| CameraPose {
        rotation: arr(m),
        focal_length_px: f,
        lens: None,
        ca: None,
        translation: None,
    };
    let yaw = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
    };
    let pitch = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        Matrix3::new(1.0, 0.0, 0.0, 0.0, c, -s, 0.0, s, c)
    };
    // The solve's frame differs from the seeds' by `offset`.
    let offset = pitch(7.0) * yaw(-12.0);
    let seeds = [pose(yaw(0.0), 900.0), pose(yaw(20.0), 900.0)];
    let mut solved = vec![
        pose(offset * yaw(0.0), 880.0),
        pose(offset * yaw(20.0), 880.0),
        pose(offset * yaw(40.0), 880.0),
    ];
    anchor_to_fixed_prefix(&mut solved, &seeds, 2);
    assert_eq!(solved[0].rotation, seeds[0].rotation);
    assert_eq!(solved[1].rotation, seeds[1].rotation);
    assert_eq!(solved[1].focal_length_px, 900.0);
    let carried = rotation_array_to_matrix(&solved[2].rotation);
    assert!((carried - yaw(40.0)).abs().max() < 1e-12, "{carried}");
    assert_eq!(solved[2].focal_length_px, 880.0);
}

#[test]
fn diagnostics_and_straightening_use_solved_intrinsics() {
    let (w, h) = (1000, 800);
    let pose = |f, rotation, translation| CameraPose {
        rotation: mat3_to_arr(rotation),
        focal_length_px: f,
        lens: None,
        ca: None,
        translation,
    };
    let solved = vec![
        pose(600.0, Matrix3::identity(), Some([0.0, 0.0, 0.0])),
        pose(600.0, rot_y(0.15), Some([0.08, 0.0, 0.0])),
    ];
    let point = Vector3::new(0.3, 0.18, 1.0);
    let observations = solved
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let t = Vector3::from_row_slice(&c.translation.unwrap());
            let bearing = rotation_array_to_matrix(&c.rotation).transpose() * (point - t);
            let (x_px, y_px) = bearing_to_pixel_pinhole_yup(w, h, c.focal_length_px, bearing);
            obs_schema::ObservationV1 {
                image_idx: i as u32,
                point_idx: 0,
                x_px,
                y_px,
                weight: 1.0,
                enabled: true,
                source: "manual".into(),
                user_id: None,
            }
        })
        .collect();
    let mut obs = obs_schema::ObservationsV1 {
        version: 1,
        observations,
        image_sizes: vec![(w, h); 2],
        initial_cameras: solved.clone(),
    };
    for c in &mut obs.initial_cameras {
        c.focal_length_px = 300.0;
    }
    let result = compute_track_diagnostics(&obs, &solved, "z").unwrap();
    assert_eq!(result[0].points, 2);
    assert!(result[0].max_error_px < 1e-8, "{:?}", result[0]);
    let wrong = compute_track_diagnostics(&obs, &obs.initial_cameras, "z").unwrap();
    assert!(wrong[0].max_error_px > 1.0);

    let constraints = vec![
        StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: [200.0, 270.0],
            point_b: [800.0, 300.0],
        },
        StraightenConstraint::VerticalLine {
            image_idx: 1,
            point_a: [450.0, 150.0],
            point_b: [480.0, 650.0],
        },
    ];
    let seeded_plan = level_second_pass_plan(&obs, &solved, &constraints).unwrap();
    let seeded_angles = compute_straightening_rotation_angles(&obs, &solved, &constraints).unwrap();
    obs.initial_cameras = solved.clone();
    let solved_plan = level_second_pass_plan(&obs, &solved, &constraints).unwrap();
    let solved_angles = compute_straightening_rotation_angles(&obs, &solved, &constraints).unwrap();
    assert_eq!(seeded_plan, solved_plan);
    assert_eq!(seeded_angles, solved_angles);
    let different = level_second_pass_plan(
        &obs,
        &obs.initial_cameras
            .iter()
            .cloned()
            .map(|mut c| {
                c.focal_length_px = 300.0;
                c
            })
            .collect::<Vec<_>>(),
        &constraints,
    )
    .unwrap();
    assert!((different.rotation - solved_plan.rotation).norm() > 1e-3);
}

#[test]
fn diagnostics_use_solved_lens_parameters() {
    let lens = crate::lens::LensParams {
        fx: 600.0,
        fy: 610.0,
        cx: 499.5,
        cy: 399.5,
        k1: 0.03,
        ..crate::lens::LensParams::from_image_size_default(1000, 800)
    };
    let cameras: Vec<_> = [Matrix3::identity(), rot_y(0.15)]
        .into_iter()
        .map(|r| CameraPose {
            rotation: mat3_to_arr(r),
            focal_length_px: 600.0,
            lens: Some(lens),
            ca: None,
            translation: None,
        })
        .collect();
    let world = Vector3::new(0.2, 0.1, 1.0);
    let observations = cameras
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let bearing = rotation_array_to_matrix(&c.rotation).transpose() * world;
            let (x_px, y_px) = bearing_to_pixel_yup(c.lens.as_ref().unwrap(), bearing).unwrap();
            obs_schema::ObservationV1 {
                image_idx: i as u32,
                point_idx: 0,
                x_px,
                y_px,
                weight: 1.0,
                enabled: true,
                source: "manual".into(),
                user_id: None,
            }
        })
        .collect();
    let mut seeds = cameras.clone();
    for c in &mut seeds {
        c.lens.as_mut().unwrap().fx = 300.0;
    }
    let obs = obs_schema::ObservationsV1 {
        version: 1,
        observations,
        image_sizes: vec![(1000, 800); 2],
        initial_cameras: seeds,
    };
    let result = compute_track_diagnostics(&obs, &cameras, "z").unwrap();
    assert!(result[0].max_error_px < 1e-5, "{:?}", result[0]);
    let wrong = compute_track_diagnostics(&obs, &obs.initial_cameras, "z").unwrap();
    assert!(wrong[0].max_error_px > 1.0);
}

/// Expected bits for `objective_tracks_v2_value_is_bit_stable`, captured
/// from the pre-refactor implementation (see the test's doc comment for
/// why these bits are platform-independent).
// Re-pin (2026-11-03): the radtan valid-domain guard made the old
// generated-at-400 90°-yaw construction (off-frame x ≈ 1800) score the
// ADR-0010 invalid sentinel on every pair; the fixture now generates the
// yaw camera at f=50 (in-frame, x ≈ 400) with per-group objective focals
// (412.5 / 49) so the pin stays a real-arithmetic residual (mixed huber
// branches). Rotation entries remain exactly representable and the lens
// path uses only correctly-rounded ops, so the bits stay
// platform-independent. Old pin: "4082b87ec6f37683".
const PINNED_OBJECTIVE_BITS: &str = "40135e51866da81f";

/// End-to-end orientation guard for the solve: synthetic observations are
/// generated from physically-placed world points (y-up, z-forward) through
/// the same y-up pixel convention the render uses. The solved rotations
/// must equal the ground-truth physical rotations — if the solver's world
/// frame ever drifts back to the pixel-space y-down convention, the solved
/// rotations come out y-reflected (F·R·F) and every rendered panorama is
/// vertically flipped (sky at the bottom) while this test fails here.
#[test]
fn solved_rotations_match_physical_yup_world() {
    let (w, h) = (400u32, 300u32);
    let f = 400.0;
    let truth_a = Matrix3::identity();
    let truth_b = rot_y(0.12);

    // World points on the z=1 plane, y-up (sky points have y > 0).
    let world = [
        Vector3::new(-0.20, 0.15, 1.0),
        Vector3::new(0.10, 0.18, 1.0),
        Vector3::new(-0.05, -0.10, 1.0),
        Vector3::new(0.22, -0.05, 1.0),
        Vector3::new(0.02, 0.02, 1.0),
    ];
    let project = |r: Matrix3<f64>, p: Vector3<f64>| -> (f64, f64) {
        let b_cam = (r.transpose() * p).normalize();
        bearing_to_pixel_pinhole_yup(w, h, f, b_cam)
    };

    let mut observations = Vec::new();
    for p in world {
        let (xa, ya) = project(truth_a, p);
        let (xb, yb) = project(truth_b, p);
        observations.push(Observation {
            image_i: 0,
            point_i: [xa, ya],
            image_j: 1,
            point_j: [xb, yb],
        });
    }

    let obs = ObservationsV1 {
        version: 1,
        observations,
        image_sizes: vec![(w, h), (w, h)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: f,
                lens: None,
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: f,
                lens: None,
                ca: None,
                translation: None,
            },
        ],
    };

    let res = solve_observations_v1(&obs, BaOptions { root: 0 }).unwrap();
    assert!(
        res.mean_reprojection_error < 0.5,
        "synthetic inliers must solve cleanly, got {}",
        res.mean_reprojection_error
    );

    // The solved rotation for camera B must be the physical yaw rotation,
    // not its y-reflection. Compare element-wise against the truth.
    let got = res.cameras[1].rotation;
    let want = mat3_to_arr(truth_b);
    for i in 0..3 {
        for j in 0..3 {
            assert!(
                (got[i][j] - want[i][j]).abs() < 1e-6,
                "solved rotation[{i}][{j}] = {} != physical {} (solver world frame flipped?)",
                got[i][j],
                want[i][j]
            );
        }
    }

    // And through the render boundary: world-up must land in the top half
    // of the solved camera's image.
    let up_dir = Vector3::new(0.0, 0.5f64.sin(), 0.5f64.cos());
    let b_cam = rotation_array_to_matrix(&res.cameras[0].rotation).transpose() * up_dir;
    let (_, sy) = bearing_to_pixel_pinhole_yup(w, h, f, b_cam);
    assert!(
        sy < h as f64 * 0.5,
        "world-up must sample the source top half; got sy={sy}"
    );
}

fn mat3_to_arr(m: Matrix3<f64>) -> [[f64; 3]; 3] {
    [
        [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
        [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
        [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
    ]
}

fn rot_y(yaw: f64) -> Matrix3<f64> {
    let (s, c) = yaw.sin_cos();
    Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
}

fn project_pixel_with_rs(
    p: &crate::lens::LensParams,
    rs: Option<&crate::lens::RollingShutterParamsV1>,
    w: u32,
    h: u32,
    bearing_ref: Vector3<f64>,
) -> Option<[f64; 2]> {
    let mut y = (h as f64 - 1.0) * 0.5;
    let mut out = None;
    for _ in 0..3 {
        let b_row = rs_apply_for_projection_v2(rs, y, h, bearing_ref);
        let (u, v) = bearing_to_pixel_yup(p, b_row)?;
        if !(u.is_finite() && v.is_finite()) {
            return None;
        }
        // Clamp y into the valid image range to keep iteration stable.
        y = v.clamp(0.0, (h as f64 - 1.0).max(0.0));
        if u < 0.0 || v < 0.0 || u > (w as f64 - 1.0) || v > (h as f64 - 1.0) {
            return None;
        }
        out = Some([u, v]);
    }
    out
}

fn synthetic_obs_v2_with_rs(
    rs_for_generation: crate::lens::RollingShutterParamsV1,
    rs_in_group: Option<crate::lens::RollingShutterParamsV1>,
    optimize_rolling_shutter: bool,
) -> obs_schema::ObservationsV2 {
    let (w, h) = (640u32, 480u32);
    let p = crate::lens::LensParams {
        fx: 800.0,
        fy: 800.0,
        cx: (w as f64 - 1.0) * 0.5,
        cy: (h as f64 - 1.0) * 0.5,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..crate::lens::LensParams::from_image_size_default(1, 1)
    };
    // Use 3 fixed cameras so RS-induced row-dependent motion cannot be
    // perfectly explained away by per-track 3D point placement.
    let r0 = Matrix3::identity();
    let r1 = rot_y(0.12);
    let r2 = rot_y(-0.12);
    let cams = vec![
        CameraPose {
            rotation: mat3_to_arr(r0),
            focal_length_px: p.fx,
            lens: Some(p),
            ca: None,
            translation: None,
        },
        CameraPose {
            rotation: mat3_to_arr(r1),
            focal_length_px: p.fx,
            lens: Some(p),
            ca: None,
            translation: None,
        },
        CameraPose {
            rotation: mat3_to_arr(r2),
            focal_length_px: p.fx,
            lens: Some(p),
            ca: None,
            translation: None,
        },
    ];

    let mut observations = Vec::new();
    let mut track_id = 0u32;
    // Deterministic grid of points on the Z=1 plane.
    for gy in 0..6 {
        for gx in 0..8 {
            let x = -0.5 + (gx as f64) * (1.0 / 7.0);
            let y = -0.35 + (gy as f64) * (0.7 / 5.0);
            let world_pos = Vector3::new(x, y, 1.0);

            // Require visibility in all cameras to ensure multi-view
            // inconsistency shows up as reprojection error when RS is not modeled.
            let mut per_cam = Vec::with_capacity(3);
            for (img_idx, r) in [r0, r1, r2].iter().enumerate() {
                let b_ref = (r.transpose() * world_pos).normalize();
                let Some([u, v]) = project_pixel_with_rs(&p, Some(&rs_for_generation), w, h, b_ref)
                else {
                    per_cam.clear();
                    break;
                };
                per_cam.push((img_idx as u32, u, v));
            }

            if per_cam.len() == 3 {
                for (image_idx, u, v) in per_cam {
                    observations.push(obs_schema::ObservationV1 {
                        image_idx,
                        point_idx: track_id,
                        x_px: u,
                        y_px: v,
                        weight: 1.0,
                        enabled: true,
                        source: "auto".to_string(),
                        user_id: None,
                    });
                }
            }
            track_id += 1;
        }
    }

    obs_schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w, h), (w, h), (w, h)],
        initial_cameras: cams,
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: rs_in_group,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string(), "lg0".to_string()],
        optimize: obs_schema::OptimizeV1 {
            optimize_poses: false,
            optimize_lens: false,
            optimize_rolling_shutter,
            ..obs_schema::OptimizeV1::default()
        },
        viewpoint_images: vec![],
        rig: None,
    }
}

#[test]
fn solve_observations_returns_one_camera_per_image() {
    let obs = ObservationsV1 {
        version: 1,
        observations: vec![Observation {
            image_i: 0,
            image_j: 1,
            point_i: [10.0, 10.0],
            point_j: [12.0, 10.0],
        }],
        image_sizes: vec![(100, 100), (100, 100)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: None,
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: None,
                ca: None,
                translation: None,
            },
        ],
    };

    let res = solve_observations_v1(&obs, BaOptions::default()).unwrap();
    assert_eq!(res.version, 1);
    assert_eq!(res.cameras.len(), 2);
    assert!(res.mean_reprojection_error.is_finite());
}

#[test]
fn solve_tracks_v1_changes_camera_when_constraints_present() {
    let obs = obs_schema::ObservationsV1 {
        version: 1,
        observations: vec![
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: 50.0,
                y_px: 50.0,
                weight: 3.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 0,
                x_px: 60.0,
                y_px: 50.0,
                weight: 3.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 1,
                x_px: 40.0,
                y_px: 30.0,
                weight: 3.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 1,
                x_px: 52.0,
                y_px: 29.0,
                weight: 3.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
        ],
        image_sizes: vec![(100, 100), (100, 100)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: None,
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: None,
                ca: None,
                translation: None,
            },
        ],
    };

    let res = solve_observations_tracks_v1(&obs, BaOptions::default()).unwrap();
    assert_eq!(res.cameras.len(), 2);
    // Root stays identity; second should not be exactly identity in general.
    assert_ne!(
        res.cameras[1].rotation,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    );
}

#[test]
fn solve_tracks_v2_respects_fixed_images() {
    let p = crate::lens::LensParams::from_image_size_default(100, 100);
    let mut obs = obs_schema::ObservationsV2 {
        version: 2,
        observations: vec![
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 0,
                x_px: 60.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
        ],
        image_sizes: vec![(100, 100), (100, 100)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: Some(p),
                ca: None,
                translation: None,
            },
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
        optimize: obs_schema::OptimizeV1::default(),
        viewpoint_images: vec![],
        rig: None,
    };

    // Fix image 1.
    obs.optimize.fixed_images = vec![1];

    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    // Image 1 rotation should remain identity.
    assert_eq!(
        res.cameras[1].rotation,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    );
}

#[test]
fn rig_mode_enforces_fixed_relative_rotations_and_derives_translations() {
    let p = crate::lens::LensParams::from_image_size_default(640, 480);

    let slot0 = Matrix3::<f64>::identity();
    let slot1 = rot_y(0.2);

    let inst0 = Matrix3::<f64>::identity();
    let inst1 = rot_y(0.35);

    // Two world points on the configured plane.
    let w0 = Vector3::new(0.02, 0.01, 1.0);
    let w1 = Vector3::new(-0.03, 0.015, 1.0);

    let world_from_cam = |inst: Matrix3<f64>, slot: Matrix3<f64>| inst * slot;

    let project = |r_wc: Matrix3<f64>, wpos: Vector3<f64>| -> (f64, f64) {
        let b_cam = (r_wc.transpose() * wpos).normalize();
        bearing_to_pixel_yup(&p, b_cam).unwrap()
    };

    // Image order: i0s0, i0s1, i1s0, i1s1
    let (u00, v00) = project(world_from_cam(inst0, slot0), w0);
    let (u20, v20) = project(world_from_cam(inst1, slot0), w0);
    let (u11, v11) = project(world_from_cam(inst0, slot1), w1);
    let (u31, v31) = project(world_from_cam(inst1, slot1), w1);

    let observations = vec![
        obs_schema::ObservationV1 {
            image_idx: 0,
            point_idx: 0,
            x_px: u00,
            y_px: v00,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        },
        obs_schema::ObservationV1 {
            image_idx: 2,
            point_idx: 0,
            x_px: u20,
            y_px: v20,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        },
        obs_schema::ObservationV1 {
            image_idx: 1,
            point_idx: 1,
            x_px: u11,
            y_px: v11,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        },
        obs_schema::ObservationV1 {
            image_idx: 3,
            point_idx: 1,
            x_px: u31,
            y_px: v31,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        },
    ];

    let cams = (0..4)
        .map(|_| CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: p.fx.max(1.0),
            lens: Some(p),
            ca: None,
            translation: None,
        })
        .collect::<Vec<_>>();

    let rig = obs_schema::RigConstraintsV1 {
        version: 1,
        slots: vec![
            obs_schema::RigSlotConstraintV1 {
                id: "s0".to_string(),
                rotation_rig_from_cam: mat3_to_arr(slot0),
                translation_rig: Some([0.10, 0.0, 0.0]),
                lock_rotation: true,
                lock_translation: true,
            },
            obs_schema::RigSlotConstraintV1 {
                id: "s1".to_string(),
                rotation_rig_from_cam: mat3_to_arr(slot1),
                translation_rig: Some([-0.10, 0.0, 0.0]),
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec!["i0".to_string(), "i1".to_string()],
        image_instance: vec![Some(0), Some(0), Some(1), Some(1)],
        image_slot: vec![Some(0), Some(1), Some(0), Some(1)],
    };

    let obs = obs_schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(640, 480), (640, 480), (640, 480), (640, 480)],
        initial_cameras: cams,
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec![
            "lg0".to_string(),
            "lg0".to_string(),
            "lg0".to_string(),
            "lg0".to_string(),
        ],
        optimize: obs_schema::OptimizeV1 {
            optimize_lens: false,
            optimize_viewpoint: true,
            ..obs_schema::OptimizeV1::default()
        },
        viewpoint_images: vec![0, 1, 2, 3],
        rig: Some(rig),
    };

    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    assert_eq!(res.cameras.len(), 4);

    let r = |i: usize| {
        let rr = res.cameras[i].rotation;
        rotation_array_to_matrix(&rr)
    };
    let rel01 = r(0).transpose() * r(1);
    let rel23 = r(2).transpose() * r(3);

    // Relative rotations are fixed by the slot transforms.
    let expect_rel = slot0.transpose() * slot1;
    let max_abs = |m: &Matrix3<f64>| m.iter().map(|x| x.abs()).fold(0.0, f64::max);
    assert!(
        max_abs(&(rel01 - expect_rel)) < 1e-6,
        "rel01={rel01:?} expect={expect_rel:?}"
    );
    assert!(
        max_abs(&(rel23 - expect_rel)) < 1e-6,
        "rel23={rel23:?} expect={expect_rel:?}"
    );

    // The second instance should have a non-identity global rotation in this gauge.
    assert!(max_abs(&(r(2) - Matrix3::identity())) > 1e-3);

    // Derived translations are rotated by the solved instance pose.
    for (img_idx, slot_idx, t_slot) in [
        (0usize, 0usize, Vector3::new(0.10, 0.0, 0.0)),
        (1usize, 1usize, Vector3::new(-0.10, 0.0, 0.0)),
        (2usize, 0usize, Vector3::new(0.10, 0.0, 0.0)),
        (3usize, 1usize, Vector3::new(-0.10, 0.0, 0.0)),
    ] {
        let rt_slot = if slot_idx == 0 { slot0 } else { slot1 };
        let r_group = r(img_idx) * rt_slot.transpose();
        let t_pred = r_group * t_slot;
        let t = res.cameras[img_idx].translation.unwrap();
        let t_out = Vector3::new(t[0], t[1], t[2]);
        assert!(
            (t_out - t_pred).norm() < 1e-6,
            "img {img_idx} t_out={t_out:?} t_pred={t_pred:?}"
        );
    }
}

#[test]
fn rig_slot_translations_do_not_implicitly_enable_viewpoint_rendering() {
    let p = crate::lens::LensParams::from_image_size_default(640, 480);

    let observations = vec![
        obs_schema::ObservationV1 {
            image_idx: 0,
            point_idx: 0,
            x_px: 100.0,
            y_px: 100.0,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        },
        obs_schema::ObservationV1 {
            image_idx: 1,
            point_idx: 0,
            x_px: 110.0,
            y_px: 100.0,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        },
    ];
    let cams = (0..2)
        .map(|_| CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: p.fx.max(1.0),
            lens: Some(p),
            ca: None,
            translation: None,
        })
        .collect::<Vec<_>>();

    let rig = obs_schema::RigConstraintsV1 {
        version: 1,
        slots: vec![
            obs_schema::RigSlotConstraintV1 {
                id: "s0".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: Some([0.1, 0.0, 0.0]),
                lock_rotation: true,
                lock_translation: true,
            },
            obs_schema::RigSlotConstraintV1 {
                id: "s1".to_string(),
                rotation_rig_from_cam: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                translation_rig: Some([-0.1, 0.0, 0.0]),
                lock_rotation: true,
                lock_translation: true,
            },
        ],
        instances: vec!["i0".to_string()],
        image_instance: vec![Some(0), Some(0)],
        image_slot: vec![Some(0), Some(1)],
    };

    let obs = obs_schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(640, 480), (640, 480)],
        initial_cameras: cams,
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
        optimize: obs_schema::OptimizeV1 {
            optimize_lens: false,
            optimize_viewpoint: false,
            ..obs_schema::OptimizeV1::default()
        },
        viewpoint_images: vec![],
        rig: Some(rig),
    };

    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    assert_eq!(res.cameras.len(), 2);
    assert!(res.cameras[0].translation.is_none());
    assert!(res.cameras[1].translation.is_none());
}

#[test]
fn solve_tracks_v2_respects_optimize_poses_false() {
    let p = crate::lens::LensParams::from_image_size_default(100, 100);
    let mut obs = obs_schema::ObservationsV2 {
        version: 2,
        observations: vec![
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 0,
                x_px: 60.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
        ],
        image_sizes: vec![(100, 100), (100, 100)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: Some(p),
                ca: None,
                translation: None,
            },
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
        optimize: obs_schema::OptimizeV1::default(),
        viewpoint_images: vec![],
        rig: None,
    };

    obs.optimize.optimize_poses = false;

    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    // Both images should remain identity.
    assert_eq!(
        res.cameras[0].rotation,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    );
    assert_eq!(
        res.cameras[1].rotation,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    );
}

/// self_calib="focal" must optimize per-group focal on its own
/// (optimize_lens stays false): this is what the pipeline's opportunistic
/// V2 refine sets. The outer gate once ignored self_calib, so the request
/// silently did nothing.
#[test]
fn probe_pose_fit_quality_at_true_focal() {
    let true_fx = 400.0f64;
    let (w, h) = (400.0f64, 300.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
    let yaw_deg = [0.0, 14.0, 28.0];
    let rot_y = |deg: f64| {
        let t = deg.to_radians();
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..12 {
        for px in 1..16 {
            let bx = ((px as f64 / 15.0) * (w - 1.0) - cx) / true_fx;
            let by = ((py as f64 / 11.0) * (h - 1.0) - cy) / true_fx;
            let n = (bx * bx + by * by + 1.0).sqrt();
            let d = [bx / n, by / n, 1.0 / n];
            for (i, r) in gt.iter().enumerate() {
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + true_fx * (b[0] / b[2]);
                let y = cy + true_fx * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
            }
            point_idx += 1;
        }
    }
    let p = crate::lens::LensParams {
        fx: true_fx,
        fy: true_fx,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..crate::lens::LensParams::from_image_size_default(1, 1)
    };
    let obs = obs_schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w as u32, h as u32); 3],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: true_fx,
                lens: Some(p),
                ca: None,
                translation: None,
            };
            3
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(); 3],
        optimize: Default::default(),
        viewpoint_images: vec![],
        rig: None,
    };
    let translations = vec![nalgebra::Vector3::<f64>::zeros(); 3];
    let gidx = [("lg0".to_string(), 0usize)].into_iter().collect();
    let gt_mats: Vec<Matrix3<f64>> = gt.iter().map(rotation_array_to_matrix).collect();
    // Feed the true rotations as the "current" estimate: the alternating
    // fit must hold them as a fixed point.
    let fitted = rotations_from_tracks_v2(
        &obs,
        &translations,
        &gt_mats,
        &obs.lens_groups,
        &gidx,
        BaOptions::default(),
    )
    .unwrap();
    for (i, r) in fitted.iter().enumerate() {
        let gt_m = rotation_array_to_matrix(&gt[i]);
        let err = (r - gt_m).norm();
        let err_t = (r - gt_m.transpose()).norm();
        println!("image {i}: |R-gt|={err:.4}  |R-gt^T|={err_t:.4}");
    }
}

/// Rear-facing V2 refit: in a rotation-only scene (no viewpoint images),
/// a rear camera at a converged pose must HOLD as a fixed point of
/// rotations_from_tracks_v2. The old track-position pass intersected
/// every observation with the +z plane even with t = 0, discarding the
/// entire rear hemisphere — a rear camera then kept zero tracks and the
/// fallback reset it to its initial (identity) rotation every iteration.
#[test]
fn rotations_v2_rear_camera_holds_converged_pose() {
    let true_fx = 400.0f64;
    let (w, h) = (400.0f64, 300.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);

    let yaw = |deg: f64| {
        let t = deg.to_radians();
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    // cam0 yaw 0, cam1 yaw 60, cam2 yaw 180. FOV ±~28°: the three visible
    // sectors are disjoint, so every cam2 track is rear-only in the root
    // frame (w.z < 0) — exactly the observations the plane intersection
    // used to throw away.
    let gt = [yaw(0.0), yaw(60.0), yaw(180.0)];

    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for (i, r) in gt.iter().enumerate() {
        for bxi in -4..=4 {
            for byi in -3..=3 {
                let bx = (bxi as f64) * 0.08;
                let by = (byi as f64) * 0.08;
                let n = (bx * bx + by * by + 1.0).sqrt();
                let d = [bx / n, by / n, 1.0 / n];
                // World direction of this track (shared identity across
                // cameras; here the sectors are disjoint so each track is
                // observed by exactly one camera).
                let wd = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                let _ = wd;
                let x = cx + true_fx * d[0];
                let y = cy + true_fx * d[1];
                observations.push(obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
                point_idx += 1;
            }
        }
    }

    let p = crate::lens::LensParams {
        fx: true_fx,
        fy: true_fx,
        cx,
        cy,
        k1: -0.1,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..crate::lens::LensParams::from_image_size_default(1, 1)
    };
    let obs = obs_schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w as u32, h as u32); 3],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: true_fx,
                lens: Some(p),
                ca: None,
                translation: None,
            };
            3
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(); 3],
        optimize: Default::default(),
        viewpoint_images: vec![],
        rig: None,
    };
    let translations = vec![nalgebra::Vector3::<f64>::zeros(); 3];
    let gidx = [("lg0".to_string(), 0usize)].into_iter().collect();
    let gt_mats: Vec<Matrix3<f64>> = gt.iter().map(rotation_array_to_matrix).collect();

    // All cameras at their converged poses: the refit must hold cam2 at
    // yaw 180 instead of resetting it to identity.
    let fitted = rotations_from_tracks_v2(
        &obs,
        &translations,
        &gt_mats,
        &obs.lens_groups,
        &gidx,
        BaOptions::default(),
    )
    .unwrap();
    for (i, r) in fitted.iter().enumerate() {
        let gt_m = gt_mats[i];
        let cos = ((r.transpose() * gt_m).diagonal().sum() - 1.0) * 0.5;
        let angle_deg = cos.clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            angle_deg < 1.0,
            "image {i} must hold its converged pose, off by {angle_deg:.3}°"
        );
    }
    // The decisive one: cam2 (rear-facing) is NOT identity.
    let cos_id = ((fitted[2].transpose() * Matrix3::identity())
        .diagonal()
        .sum()
        - 1.0)
        * 0.5;
    let angle_to_identity = cos_id.clamp(-1.0, 1.0).acos().to_degrees();
    assert!(
        angle_to_identity > 90.0,
        "rear camera must not collapse toward identity (angle {angle_to_identity:.3}°)"
    );
}

#[test]
fn probe_objective_vs_focal_at_true_rotations() {
    let true_fx = 400.0f64;
    let (w, h) = (400.0f64, 300.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
    let yaw_deg = [0.0, 14.0, 28.0];
    let rot_y = |deg: f64| {
        let t = deg.to_radians();
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..12 {
        for px in 1..16 {
            let bx = ((px as f64 / 15.0) * (w - 1.0) - cx) / true_fx;
            let by = ((py as f64 / 11.0) * (h - 1.0) - cy) / true_fx;
            let n = (bx * bx + by * by + 1.0).sqrt();
            let d = [bx / n, by / n, 1.0 / n];
            for (i, r) in gt.iter().enumerate() {
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + true_fx * (b[0] / b[2]);
                let y = cy + true_fx * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
            }
            point_idx += 1;
        }
    }
    let true_rots: Vec<nalgebra::Matrix3<f64>> = gt.iter().map(rotation_array_to_matrix).collect();
    for fx in [
        250.0, 300.0, 350.0, 370.0, 400.0, 450.0, 500.0, 600.0, 800.0, 1000.0,
    ] {
        let p = crate::lens::LensParams {
            fx,
            fy: fx,
            cx,
            cy,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..crate::lens::LensParams::from_image_size_default(1, 1)
        };
        let obs = obs_schema::ObservationsV2 {
            version: 2,
            observations: observations.clone(),
            image_sizes: vec![(w as u32, h as u32); 3],
            initial_cameras: vec![
                CameraPose {
                    rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    focal_length_px: fx,
                    lens: Some(p),
                    ca: None,
                    translation: None,
                };
                3
            ],
            lens_groups: vec![crate::lens::LensGroup {
                id: "lg0".to_string(),
                kind: crate::lens::LensModelKind::PinholeRadtan,
                params: p,
                locks: Default::default(),
                priors: Default::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            }],
            image_lens_group_ids: vec!["lg0".to_string(); 3],
            optimize: Default::default(),
            viewpoint_images: vec![],
            rig: None,
        };
        let gidx = [("lg0".to_string(), 0usize)].into_iter().collect();
        let groups = obs.lens_groups.clone();
        let obj = objective_tracks_v2(&obs, &true_rots, &groups, &gidx).unwrap();
        println!("fx={fx:>7.1}  objective={obj:.2}");
    }
}

#[test]
fn solve_tracks_v2_self_calib_focal_optimizes_group_focal_alone() {
    // 3 yaw-only images sharing many tracks; observations generated at
    // the true focal 400px, initial focal deliberately wrong (280px).
    let true_fx = 400.0f64;
    let init_fx = 370.0f64; // EXIF-plausible: ~7% off the truth.
    let (w, h) = (400.0f64, 300.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
    let yaw_deg = [0.0, 14.0, 28.0];
    let rot_y = |deg: f64| {
        let t = deg.to_radians();
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..12 {
        for px in 1..16 {
            let bx = ((px as f64 / 15.0) * (w - 1.0) - cx) / true_fx;
            let by = ((py as f64 / 11.0) * (h - 1.0) - cy) / true_fx;
            let n = (bx * bx + by * by + 1.0).sqrt();
            let d = [bx / n, by / n, 1.0 / n];
            let mut any = false;
            for (i, r) in gt.iter().enumerate() {
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + true_fx * (b[0] / b[2]);
                let y = cy + true_fx * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
                any = true;
            }
            if any {
                point_idx += 1;
            }
        }
    }
    assert!(point_idx >= 30, "tracks too sparse: {point_idx}");
    let p = crate::lens::LensParams {
        fx: init_fx,
        fy: init_fx,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..crate::lens::LensParams::from_image_size_default(1, 1)
    };
    let mk_obs = |self_calib: &str| obs_schema::ObservationsV2 {
        version: 2,
        observations: observations.clone(),
        image_sizes: vec![(w as u32, h as u32); 3],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: init_fx,
                lens: Some(p),
                ca: None,
                translation: None,
            };
            3
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(); 3],
        optimize: obs_schema::OptimizeV1 {
            self_calib: self_calib.to_string(),
            optimize_poses: true,
            // Project defaults map optimize_lens=false through; the
            // self_calib request alone must drive the optimization.
            optimize_lens: false,
            ..Default::default()
        },
        viewpoint_images: vec![],
        rig: None,
    };

    // self_calib="off" + optimize_lens=false: lens stays exactly initial.
    let res_off = solve_observations_tracks_v2(&mk_obs("off"), BaOptions::default()).unwrap();
    assert_eq!(res_off.lens_groups[0].params, p);

    // self_calib="focal" alone (optimize_lens=false): the group focal
    // must move toward the truth and cut reprojection error.
    let res = solve_observations_tracks_v2(&mk_obs("focal"), BaOptions::default()).unwrap();
    let fx = res.lens_groups[0].params.fx;
    assert!(
        (fx - true_fx).abs() < (init_fx - true_fx).abs(),
        "self-calibrated focal {fx:.1} did not refine from {init_fx:.1} toward {true_fx:.1}"
    );
    assert!(
        (fx - true_fx).abs() < 20.0,
        "self-calibrated focal {fx:.1} not within 20px of truth {true_fx:.1}"
    );
    assert!(
        res.mean_reprojection_error < res_off.mean_reprojection_error,
        "self-calibrated error {:.3} must beat inert {:.3}",
        res.mean_reprojection_error,
        res_off.mean_reprojection_error
    );
}

#[test]
fn rolling_shutter_model_improves_reprojection_error() {
    let rs = crate::lens::RollingShutterParamsV1 {
        enabled: true,
        scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
        yaw_rad: 0.12,
        pitch_rad: 0.0,
        roll_rad: 0.0,
    };

    let obs_with = synthetic_obs_v2_with_rs(rs, Some(rs), false);
    let res_with = solve_observations_tracks_v2(&obs_with, BaOptions::default()).unwrap();
    assert!(res_with.mean_reprojection_error < 0.5, "{res_with:?}");

    let obs_without = synthetic_obs_v2_with_rs(rs, None, false);
    let res_without = solve_observations_tracks_v2(&obs_without, BaOptions::default()).unwrap();

    assert!(
        res_without.mean_reprojection_error > 0.3,
        "expected non-trivial error when RS is unmodeled: {res_without:?}"
    );
    assert!(
        res_without.mean_reprojection_error > res_with.mean_reprojection_error + 0.2,
        "expected RS model to reduce error: with={:?} without={:?}",
        res_with,
        res_without
    );
}

#[test]
fn rolling_shutter_optimizer_estimates_yaw() {
    let rs_true = crate::lens::RollingShutterParamsV1 {
        enabled: true,
        scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
        yaw_rad: 0.10,
        pitch_rad: 0.0,
        roll_rad: 0.0,
    };
    let rs_init = crate::lens::RollingShutterParamsV1 {
        enabled: true,
        scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
        yaw_rad: 0.0,
        pitch_rad: 0.0,
        roll_rad: 0.0,
    };

    let obs_base = synthetic_obs_v2_with_rs(rs_true, Some(rs_init), false);
    let res_base = solve_observations_tracks_v2(&obs_base, BaOptions::default()).unwrap();

    let obs_opt = synthetic_obs_v2_with_rs(rs_true, Some(rs_init), true);
    let res_opt = solve_observations_tracks_v2(&obs_opt, BaOptions::default()).unwrap();

    assert!(res_opt.mean_reprojection_error < res_base.mean_reprojection_error);
    let rs_est = res_opt.lens_groups[0].rolling_shutter.unwrap();
    assert!((rs_est.yaw_rad - 0.10).abs() < 0.06, "est={:?}", rs_est);
}

#[test]
fn max_spanning_tree_attaches_disconnected_components_with_identity() {
    let r01 = rot_y(0.1);
    let r23 = rot_y(0.2);
    let edges = vec![
        PairAccum {
            a: 0,
            b: 1,
            weight: 5,
            rot_a_to_b: r01,
        },
        PairAccum {
            a: 2,
            b: 3,
            weight: 5,
            rot_a_to_b: r23,
        },
    ];

    let tree = max_spanning_tree(4, 0, &edges);
    assert_eq!(tree.len(), 3);
    assert!(tree.contains(&(0, 1, r01)));
    assert!(tree.contains(&(2, 3, r23)));
    let identity_edges: Vec<_> = tree
        .iter()
        .filter(|(_, _, r)| *r == Matrix3::identity())
        .collect();
    assert_eq!(identity_edges.len(), 1);
    assert_eq!(*identity_edges[0], (0, 2, Matrix3::identity()));
}

#[test]
fn max_spanning_tree_connected_graph_has_no_identity_attachments() {
    let r01 = rot_y(0.1);
    let r12 = rot_y(0.3);
    let edges = vec![
        PairAccum {
            a: 0,
            b: 1,
            weight: 5,
            rot_a_to_b: r01,
        },
        PairAccum {
            a: 1,
            b: 2,
            weight: 5,
            rot_a_to_b: r12,
        },
    ];

    let tree = max_spanning_tree(3, 0, &edges);
    assert_eq!(tree.len(), 2);
    assert!(tree.contains(&(0, 1, r01)));
    assert!(tree.contains(&(1, 2, r12)));
    assert!(tree.iter().all(|(_, _, r)| *r != Matrix3::identity()));
}

#[test]
fn solve_tracks_v1_sparse_pair_edge_uses_identity_rotation() {
    let obs = obs_schema::ObservationsV1 {
        version: 1,
        observations: vec![
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 0,
                x_px: 55.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
        ],
        image_sizes: vec![(100, 100), (100, 100)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: None,
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 200.0,
                lens: None,
                ca: None,
                translation: None,
            },
        ],
    };

    let res = solve_observations_tracks_v1(&obs, BaOptions::default()).unwrap();
    assert_eq!(res.cameras.len(), 2);
    assert_eq!(
        res.cameras[0].rotation,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    );
    assert_eq!(
        res.cameras[1].rotation,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    );
    assert!(res.mean_reprojection_error.is_finite());
}

#[test]
fn solve_tracks_v2_error_stats_plane_fallback_keeps_stats_deterministic() {
    let p = crate::lens::LensParams::from_image_size_default(100, 100);
    let back = rot_y(std::f64::consts::PI);
    let obs = obs_schema::ObservationsV2 {
        version: 2,
        observations: vec![
            obs_schema::ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
            obs_schema::ObservationV1 {
                image_idx: 1,
                point_idx: 0,
                x_px: 50.0,
                y_px: 50.0,
                weight: 1.0,
                enabled: true,
                source: "auto".to_string(),
                user_id: None,
            },
        ],
        image_sizes: vec![(100, 100), (100, 100)],
        initial_cameras: vec![
            CameraPose {
                rotation: mat3_to_arr(back),
                focal_length_px: p.fx,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: p.fx,
                lens: Some(p),
                ca: None,
                translation: None,
            },
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
        optimize: obs_schema::OptimizeV1 {
            optimize_poses: false,
            optimize_lens: false,
            ..obs_schema::OptimizeV1::default()
        },
        viewpoint_images: vec![],
        rig: None,
    };

    let res_a = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    let res_b = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    assert_eq!(res_a.cameras.len(), 2);
    assert!(res_a.mean_reprojection_error.is_finite());
    assert_eq!(res_a.mean_reprojection_error, res_b.mean_reprojection_error);
}

/// Deterministic yaw-scene fixture shared by the hot-loop probes below.
/// Returns an `mk_obs` closure so each probe can pick its own optimize
/// settings without re-deriving the geometry.
// Test-only fixture; the boxed closure signature is the natural shape here.
#[allow(clippy::type_complexity)]
fn probe_yaw_fixture() -> Box<dyn Fn(&str, bool) -> obs_schema::ObservationsV2> {
    let true_fx = 750.0f64;
    let init_fx = 650.0f64;
    let (w, h) = (640.0f64, 480.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
    let yaw_deg = [0.0, 11.0, 22.0, 33.0, 44.0];
    let rot_y = |deg: f64| {
        let t = deg.to_radians();
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..14 {
        for px in 1..20 {
            let bx = ((px as f64 / 19.0) * (w - 1.0) - cx) / true_fx;
            let by = ((py as f64 / 13.0) * (h - 1.0) - cy) / true_fx;
            let n = (bx * bx + by * by + 1.0).sqrt();
            let d = [bx / n, by / n, 1.0 / n];
            let mut any = false;
            for (i, r) in gt.iter().enumerate() {
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + true_fx * (b[0] / b[2]);
                let y = cy + true_fx * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
                any = true;
            }
            if any {
                point_idx += 1;
            }
        }
    }
    let p = crate::lens::LensParams {
        fx: init_fx,
        fy: init_fx,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..crate::lens::LensParams::from_image_size_default(1, 1)
    };
    let observations_for_closure = observations.clone();
    let mk_obs = move |self_calib: &str, rs: bool| obs_schema::ObservationsV2 {
        version: 2,
        observations: observations_for_closure.clone(),
        image_sizes: vec![(w as u32, h as u32); 5],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: init_fx,
                lens: Some(p),
                ca: None,
                translation: None,
            };
            5
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: if rs {
                Some(crate::lens::RollingShutterParamsV1 {
                    enabled: true,
                    scan_direction: crate::lens::RollingShutterScanDirectionV1::TopToBottom,
                    yaw_rad: 0.0,
                    pitch_rad: 0.0,
                    roll_rad: 0.0,
                })
            } else {
                None
            },
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(); 5],
        optimize: obs_schema::OptimizeV1 {
            self_calib: self_calib.to_string(),
            optimize_poses: true,
            optimize_lens: false,
            optimize_rolling_shutter: rs,
            optimize_distortion: rs,
            ..Default::default()
        },
        viewpoint_images: vec![],
        rig: None,
    };
    Box::new(mk_obs)
}

/// Timing/identity probe for the V2 lens-group optimizer hot loop.
///
/// Prints DEBUG-mode wall time of `optimize_lens_groups_v2` for both
/// scoring modes plus a bit-exact fingerprint of the accepted outcome
/// (group lens params + rolling shutter as f64 bit patterns). The elapsed
/// lines are informational; the fingerprint must stay byte-identical
/// across allocation-only refactors of the optimizer on the same build.
#[test]
fn optimize_lens_groups_v2_hot_loop_probe() {
    use std::time::Instant;

    let mk_obs = probe_yaw_fixture();
    let gidx: std::collections::BTreeMap<String, usize> =
        [("lg0".to_string(), 0usize)].into_iter().collect();

    let run = |obs: &obs_schema::ObservationsV2,
               refit: bool,
               phase: &str,
               rep: usize|
     -> std::time::Duration {
        let rots: Vec<Matrix3<f64>> = obs
            .initial_cameras
            .iter()
            .map(|c| rotation_array_to_matrix(&c.rotation))
            .collect();
        let mut groups = obs.lens_groups.clone();
        let t0 = Instant::now();
        let changed = optimize_lens_groups_v2(
            obs,
            &rots,
            &[],
            &mut groups,
            &gidx,
            BaOptions::default(),
            refit,
        )
        .unwrap();
        let dt = t0.elapsed();
        let mut fp = format!("changed={changed}");
        for g in &groups {
            for v in [
                g.params.fx,
                g.params.fy,
                g.params.cx,
                g.params.cy,
                g.params.k1,
                g.params.k2,
                g.params.k3,
                g.params.p1,
                g.params.p2,
            ] {
                fp.push_str(&format!(" {:016x}", v.to_bits()));
            }
            if let Some(rs) = &g.rolling_shutter {
                for v in [rs.yaw_rad, rs.pitch_rad, rs.roll_rad] {
                    fp.push_str(&format!(" {:016x}", v.to_bits()));
                }
            }
        }
        println!("phase={phase} rep={rep} elapsed_ms={} {fp}", dt.as_millis());
        dt
    };

    // Phase A: pure-focal scenes score every candidate with a closed-form
    // V1 rotation refit — the dominant per-candidate cost path.
    let obs_focal = mk_obs("focal", false);
    for rep in 0..3 {
        run(&obs_focal, true, "refit_scoring", rep);
    }
    // Phase B: legacy scoring (fixed rotations) with the distortion,
    // principal-point and rolling-shutter grids — the widest candidate
    // count against the objective alone.
    let obs_full = mk_obs("full", true);
    for rep in 0..2 {
        run(&obs_full, false, "legacy_scoring", rep);
    }
}

/// Bit-exact pin of `objective_tracks_v2` on an axis-aligned fixture.
///
/// Rotations use only exactly representable entries (0/±1) and the pinhole
/// path uses only +,-,*,/ and sqrt (correctly rounded IEEE-754), so the
/// pinned objective bits are platform-independent. Guards the objective's
/// arithmetic (pair enumeration order, summation order, loss shape,
/// per-group regularization) against accidental changes; allocation-only
/// refactors must leave this value untouched.
#[test]
fn objective_tracks_v2_value_is_bit_stable() {
    let (w, h) = (400u32, 300u32);
    let f = 400.0f64;
    let cx = ((w - 1) as f64) * 0.5;
    let cy = ((h - 1) as f64) * 0.5;
    // Exact axis-aligned rotations: identity and a 90-degree yaw. The
    // second camera's observations are generated at a SHORT focal (50)
    // so the 90°-yaw content lands IN-FRAME (x ≈ 400 on this frame):
    // under the radtan valid-domain guard the previous
    // generated-at-400 construction (x ≈ 1800, off-frame extrapolation)
    // scores the ADR-0010 invalid sentinel on every pair, which reduced
    // this pin to a constant. With in-frame geometry every pair again
    // exercises real residual arithmetic (both huber branches), while
    // the rotations stay exactly representable and the lens path uses
    // only +,-,*,/ and sqrt — the pinned bits stay platform-independent.
    let rots = vec![
        Matrix3::identity(),
        Matrix3::new(0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0),
    ];
    let f_gen_img1 = 50.0f64;
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in [75u32, 150, 225] {
        for px in [100u32, 200, 300] {
            let bx = (px as f64 - cx) / f;
            let by = (cy - py as f64) / f;
            let n = (bx * bx + by * by + 1.0).sqrt();
            let d = [bx / n, by / n, 1.0 / n];
            for (i, r) in rots.iter().enumerate() {
                let b = [
                    r[(0, 0)] * d[0] + r[(1, 0)] * d[1] + r[(2, 0)] * d[2],
                    r[(0, 1)] * d[0] + r[(1, 1)] * d[1] + r[(2, 1)] * d[2],
                    r[(0, 2)] * d[0] + r[(1, 2)] * d[1] + r[(2, 2)] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let f_gen = if i == 0 { f } else { f_gen_img1 };
                let x = cx + f_gen * (b[0] / b[2]);
                let y = cy - f_gen * (b[1] / b[2]);
                observations.push(obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
            }
            point_idx += 1;
        }
    }
    // Objective is evaluated at deliberately mismatched (dyadic) per-group
    // focals: image 0 generated at 400 / scored at 412.5, image 1
    // generated at 50 / scored at 49. Cross-camera pairs therefore carry
    // real per-pair errors (within one camera, inverse→forward at the
    // same focal is an exact fixed point and the residual would be 0).
    let p0 = crate::lens::LensParams {
        fx: 412.5,
        fy: 412.5,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..crate::lens::LensParams::from_image_size_default(1, 1)
    };
    let p1 = crate::lens::LensParams {
        fx: 49.0,
        fy: 49.0,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..crate::lens::LensParams::from_image_size_default(1, 1)
    };
    let mk_group = |id: &str, p: crate::lens::LensParams| crate::lens::LensGroup {
        id: id.to_string(),
        kind: crate::lens::LensModelKind::PinholeRadtan,
        params: p,
        locks: crate::lens::LensLocks::default(),
        priors: crate::lens::LensPriors::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    let obs = obs_schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w, h); 2],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: f,
                lens: Some(p0),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],
                focal_length_px: f_gen_img1,
                lens: Some(p1),
                ca: None,
                translation: None,
            },
        ],
        lens_groups: vec![mk_group("lg0", p0), mk_group("lg1", p1)],
        image_lens_group_ids: vec!["lg0".to_string(), "lg1".to_string()],
        optimize: Default::default(),
        viewpoint_images: vec![],
        rig: None,
    };
    let gidx: std::collections::BTreeMap<String, usize> =
        [("lg0".to_string(), 0usize), ("lg1".to_string(), 1usize)]
            .into_iter()
            .collect();
    let obj = objective_tracks_v2(&obs, &rots, &obs.lens_groups.clone(), &gidx).unwrap();
    let bits = format!("{:016x}", obj.to_bits());
    println!("objective_bits={bits} value={obj:.17}");
    assert_eq!(bits, PINNED_OBJECTIVE_BITS);
}

/// Regression (pre-verified review finding 1): a track whose weighted
/// bearing sum cancels EXACTLY to zero (two equal-weight mirrored world
/// bearings) reached `pos.normalize()` on the zero vector, and the NaN
/// flowed through the Kabsch refit into the output poses. The degenerate
/// track is now skipped before insertion, so the solve surfaces finite
/// poses (or the post-solve finite gate errors) instead of NaN. This test
/// fails against the old code: the returned rotation for image 1 carried
/// NaN entries.
#[test]
fn solve_tracks_v2_cancelling_bearing_sum_skips_track_without_nan() {
    let (w, h) = (640u32, 480u32);
    // k1 != 0 keeps the scene off the pure-focal closed-form path so the
    // world-position alternation (rotations_from_tracks_v2) runs.
    let p = crate::lens::LensParams {
        fx: 400.0,
        fy: 400.0,
        cx: (w as f64 - 1.0) * 0.5,
        cy: (h as f64 - 1.0) * 0.5,
        k1: 0.3,
        ..crate::lens::LensParams::from_image_size_default(w, h)
    };
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let cam = |rotation: [[f64; 3]; 3]| CameraPose {
        rotation,
        focal_length_px: p.fx,
        lens: Some(p),
        ca: None,
        translation: None,
    };
    let mk = |image_idx: u32, point_idx: u32, x_px: f64, y_px: f64| obs_schema::ObservationV1 {
        image_idx,
        point_idx,
        x_px,
        y_px,
        weight: 1.0,
        enabled: true,
        source: "auto".to_string(),
        user_id: None,
    };
    let obs = obs_schema::ObservationsV2 {
        version: 2,
        // Track 0: center pixels in both cameras. Image 1 starts yawed
        // 180 deg, so the two world bearings are exact mirrors and their
        // equal-weight sum cancels to the zero vector. Track 1 uses
        // opposite-side pixels whose rotated bearings do NOT cancel, so a
        // usable track remains for the per-image Kabsch fallback.
        observations: vec![
            mk(0, 0, cx, cy),
            mk(1, 0, cx, cy),
            mk(0, 1, cx + 100.0, cy),
            mk(1, 1, cx - 100.0, cy),
        ],
        image_sizes: vec![(w, h), (w, h)],
        initial_cameras: vec![
            cam([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
            cam([[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]),
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: crate::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
        optimize: obs_schema::OptimizeV1 {
            optimize_poses: true,
            ..obs_schema::OptimizeV1::default()
        },
        viewpoint_images: vec![],
        rig: None,
    };

    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    for (idx, cam) in res.cameras.iter().enumerate() {
        for v in cam.rotation.iter().flatten() {
            assert!(v.is_finite(), "image {idx} rotation entry is not finite");
        }
        if let Some(t) = cam.translation.as_ref() {
            assert!(
                t.iter().all(|v| v.is_finite()),
                "image {idx} translation entry is not finite"
            );
        }
    }
    assert!(res.mean_reprojection_error.is_finite());
}

/// Regression (pre-verified review finding 2): a single control point
/// outside the fisheye image circle (no invertible preimage) aborted the
/// whole rotation-only solve via `?` on the bearing, so the pipeline's
/// per-focal sweep failed at EVERY focal and surfaced "no solution".
/// Unprojectable pairs are now skipped (the V2 objective's invalid
/// -sentinel convention), so the solve succeeds and reproduces the
/// all-good solve exactly. Fails against the old code: the solve returned
/// Err("invalid lens-bearing").
#[test]
fn solve_tracks_v1_one_unprojectable_pair_does_not_abort_the_solve() {
    let (w, h) = (400u32, 400u32);
    let p = crate::lens::LensParams::from_fisheye_circle(
        w,
        h,
        crate::lens::FisheyeCircleParams::default(),
    );
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let r1 = rot_y(30f64.to_radians());
    let cam = |rotation: Matrix3<f64>| CameraPose {
        rotation: mat3_to_arr(rotation),
        focal_length_px: p.fx,
        lens: Some(p),
        ca: None,
        translation: None,
    };
    let mk = |image_idx: u32, point_idx: u32, x_px: f64, y_px: f64| obs_schema::ObservationV1 {
        image_idx,
        point_idx,
        x_px,
        y_px,
        weight: 1.0,
        enabled: true,
        source: "auto".to_string(),
        user_id: None,
    };
    let pixel_in_circle = |b_cam: Vector3<f64>| -> Option<(f64, f64)> {
        let (u, v) = bearing_to_pixel_yup(&p, b_cam)?;
        let dx = u - cx;
        let dy = v - cy;
        if (dx * dx + dy * dy).sqrt() < 0.9 * (w.min(h) as f64) * 0.5 {
            Some((u, v))
        } else {
            None
        }
    };
    let mk_obs = |bad_track: bool| {
        let mut observations = Vec::new();
        let mut tid = 0u32;
        for k in 0..5usize {
            let az = (-16.0 + 8.0 * k as f64).to_radians();
            let dir = Vector3::new(az.sin(), 0.0, az.cos());
            let p0 = pixel_in_circle(dir).expect("track visible in camera 0");
            let p1 = pixel_in_circle(r1.transpose() * dir).expect("track visible in camera 1");
            observations.push(mk(0, tid, p0.0, p0.1));
            observations.push(mk(1, tid, p1.0, p1.1));
            tid += 1;
        }
        if bad_track {
            // Corner pixels: well outside the 200px image circle of the
            // default 180-degree circular fisheye, so both bearings fail.
            observations.push(mk(0, tid, 395.0, 395.0));
            observations.push(mk(1, tid, 395.0, 395.0));
        }
        obs_schema::ObservationsV1 {
            version: 1,
            observations,
            image_sizes: vec![(w, h), (w, h)],
            initial_cameras: vec![cam(Matrix3::identity()), cam(r1)],
        }
    };

    let good = solve_observations_tracks_v1(&mk_obs(false), BaOptions::default()).unwrap();
    let with_bad = solve_observations_tracks_v1(&mk_obs(true), BaOptions::default())
        .expect("one unprojectable pair must not abort the solve");
    for (a, b) in good.cameras.iter().zip(with_bad.cameras.iter()) {
        for (ra, rb) in a.rotation.iter().flatten().zip(b.rotation.iter().flatten()) {
            assert!(
                (ra - rb).abs() < 1e-9,
                "skipped pair must not change the solve: {ra} vs {rb}"
            );
        }
    }
    assert!(with_bad.mean_reprojection_error.is_finite());
}

/// Anti-vacuous counterpart of the test above: when EVERY pair is
/// unprojectable there is no usable geometry, and the solve must still
/// surface the degenerate-geometry error instead of returning a fake
/// identity solution (which would let the focal sweep pick a garbage
/// "best").
#[test]
fn solve_tracks_v1_all_unprojectable_pairs_still_error() {
    let (w, h) = (400u32, 400u32);
    let p = crate::lens::LensParams::from_fisheye_circle(
        w,
        h,
        crate::lens::FisheyeCircleParams::default(),
    );
    let cam = |rotation: Matrix3<f64>| CameraPose {
        rotation: mat3_to_arr(rotation),
        focal_length_px: p.fx,
        lens: Some(p),
        ca: None,
        translation: None,
    };
    let mk = |image_idx: u32, point_idx: u32, x_px: f64, y_px: f64| obs_schema::ObservationV1 {
        image_idx,
        point_idx,
        x_px,
        y_px,
        weight: 1.0,
        enabled: true,
        source: "auto".to_string(),
        user_id: None,
    };
    let obs = obs_schema::ObservationsV1 {
        version: 1,
        observations: vec![mk(0, 0, 395.0, 395.0), mk(1, 0, 395.0, 395.0)],
        image_sizes: vec![(w, h), (w, h)],
        initial_cameras: vec![cam(Matrix3::identity()), cam(rot_y(30f64.to_radians()))],
    };

    let err = solve_observations_tracks_v1(&obs, BaOptions::default())
        .expect_err("all-degenerate pairs must error");
    assert!(
        format!("{err}").contains("degenerate"),
        "unexpected error: {err}"
    );
}

/// Images that turn about one point, at exact poses with the default lens, and
/// a track for every direction that two or more of them see.
fn turning_scene(poses: &[Matrix3<f64>]) -> obs_schema::ObservationsV2 {
    let (w, h) = (640u32, 480u32);
    let lens = crate::lens::LensParams::from_image_size_default(w, h);
    let mut observations = Vec::new();
    let mut point_idx = 0;
    for yaw in (-180..180).step_by(6) {
        for pitch in [-16.0f64, -5.0, 7.0, 15.0] {
            let elevation = Vector3::new(0.0, pitch.to_radians().tan(), 1.0);
            let world = (rot_y((yaw as f64).to_radians()) * elevation).normalize();
            let seen: Vec<_> = poses
                .iter()
                .enumerate()
                .filter_map(|(i, r)| {
                    let (x, y) = bearing_to_pixel_yup(&lens, r.transpose() * world)?;
                    ((0.0..w as f64).contains(&x) && (0.0..h as f64).contains(&y))
                        .then_some((i, x, y))
                })
                .collect();
            if seen.len() < 2 {
                continue;
            }
            for (i, x_px, y_px) in seen {
                observations.push(obs_schema::ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px,
                    y_px,
                    weight: 1.0,
                    enabled: true,
                    source: "auto".to_string(),
                    user_id: None,
                });
            }
            point_idx += 1;
        }
    }
    let n = poses.len();
    obs_schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w, h); n],
        initial_cameras: vec![
            CameraPose {
                rotation: mat3_to_arr(Matrix3::identity()),
                focal_length_px: lens.fx,
                lens: Some(lens),
                ca: None,
                translation: None,
            };
            n
        ],
        lens_groups: vec![crate::lens::LensGroup {
            id: "lg0".to_string(),
            kind: lens.kind,
            params: lens,
            locks: crate::lens::LensLocks::default(),
            priors: crate::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(); n],
        optimize: obs_schema::OptimizeV1 {
            optimize_lens: false,
            ..Default::default()
        },
        viewpoint_images: Vec::new(),
        rig: None,
    }
}

/// Four stations 45 degrees apart with two locked cameras each.
fn four_station_rig() -> (Vec<Matrix3<f64>>, Matrix3<f64>, obs_schema::ObservationsV2) {
    let slot1 = rot_y(40f64.to_radians());
    let poses: Vec<_> = (0..4)
        .flat_map(|k| {
            let station = rot_y((45.0 * k as f64).to_radians());
            [station, station * slot1]
        })
        .collect();
    let mut obs = turning_scene(&poses);
    let slot = |id: &str, r| obs_schema::RigSlotConstraintV1 {
        id: id.to_string(),
        rotation_rig_from_cam: mat3_to_arr(r),
        translation_rig: None,
        lock_rotation: true,
        lock_translation: true,
    };
    obs.rig = Some(obs_schema::RigConstraintsV1 {
        version: 1,
        slots: vec![slot("s0", Matrix3::identity()), slot("s1", slot1)],
        instances: (0..4).map(|k| format!("i{k}")).collect(),
        image_instance: (0..8).map(|i| Some(i / 2)).collect(),
        image_slot: (0..8).map(|i| Some(i % 2)).collect(),
    });
    (poses, slot1, obs)
}

#[test]
fn rig_stations_far_apart_are_placed_exactly() {
    let (poses, _, obs) = four_station_rig();
    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    for (i, (cam, truth)) in res.cameras.iter().zip(&poses).enumerate() {
        let off = (rotation_array_to_matrix(&cam.rotation) - truth).norm();
        assert!(off < 1e-6, "image {i} is off by {off}");
    }
    assert!(res.mean_reprojection_error < 1e-3);
}

/// Moves every point by up to two pixels and starts from a focal that is off.
fn disturb(obs: &mut obs_schema::ObservationsV2) {
    for (k, o) in obs.observations.iter_mut().enumerate() {
        o.x_px += ((k * 7) % 5) as f64 - 2.0;
        o.y_px += ((k * 11) % 5) as f64 - 2.0;
    }
    let lens = &mut obs.lens_groups[0].params;
    (lens.fx, lens.fy) = (lens.fx * 0.93, lens.fy * 0.93);
    obs.optimize.self_calib = "focal+dist".to_string();
}

#[test]
fn calibrating_a_locked_rig_keeps_its_shape() {
    let (_, slot1, mut obs) = four_station_rig();
    disturb(&mut obs);
    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    assert_ne!(res.lens_groups[0].params, obs.lens_groups[0].params);
    let r = |i: usize| rotation_array_to_matrix(&res.cameras[i].rotation);
    for k in 0..4 {
        let bent = (r(2 * k).transpose() * r(2 * k + 1) - slot1).norm();
        assert!(bent < 1e-9, "station {k} is bent by {bent}");
    }
}

#[test]
fn calibration_alone_leaves_the_poses() {
    // The poses are a little off, so that turning them would pay.
    let truth = [0.0, 0.4, 0.8].map(rot_y);
    let held = [0.0, 0.37, 0.75].map(|a| mat3_to_arr(rot_y(a)));
    for self_calib in ["focal", "focal+dist"] {
        let mut obs = turning_scene(&truth);
        disturb(&mut obs);
        obs.optimize.optimize_poses = false;
        for (cam, r) in obs.initial_cameras.iter_mut().zip(held) {
            cam.rotation = r;
        }
        obs.optimize.self_calib = "none".to_string();
        let before = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        obs.optimize.self_calib = self_calib.to_string();
        let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        for (cam, r) in res.cameras.iter().zip(held) {
            assert_eq!(cam.rotation, r, "{self_calib}");
        }
        assert!(
            res.mean_reprojection_error < before.mean_reprojection_error,
            "{self_calib}: {} -> {}",
            before.mean_reprojection_error,
            res.mean_reprojection_error
        );
        // The held poses are too close together for the true focal, so the
        // best one for them is longer.
        if self_calib == "focal" {
            assert!(res.lens_groups[0].params.fx > 1.03 * 512.0);
        }
    }
}

#[test]
fn a_rotation_needs_two_directions() {
    let turn = rot_y(0.3) * Matrix3::new(1.0, 0.0, 0.0, 0.0, 0.8, -0.6, 0.0, 0.6, 0.8);
    let horizon: Vec<_> = (-5..=5)
        .map(|x| Vector3::new(x as f64 * 0.1, 0.0, 1.0).normalize())
        .collect();
    let turned = |from: &[Vector3<f64>]| from.iter().map(|v| turn * v).collect::<Vec<_>>();
    // Points on a line are enough.
    let solved = kabsch_rotation(&horizon, &turned(&horizon)).unwrap();
    assert!((solved - turn).norm() < 1e-9);
    // Points in one spot leave the roll open.
    let spot = vec![horizon[2]; 6];
    assert!(kabsch_rotation(&spot, &turned(&spot)).is_err());
    // So does having no usable weight.
    for w in [0.0, f64::NAN] {
        let weights = vec![w; horizon.len()];
        assert!(kabsch_rotation_weighted(&horizon, &turned(&horizon), &weights).is_err());
    }
}

#[test]
fn stacked_control_points_do_not_roll_an_image() {
    // Six points on one spot at the right edge of image 0 and the left one of
    // image 1, as repeated clicks leave them.
    let mut obs = turning_scene(&[Matrix3::identity(), rot_y(0.5)]);
    let first: Vec<_> = obs.observations.drain(..2).collect();
    obs.observations = (0..6)
        .flat_map(|k| {
            first.iter().cloned().map(move |mut o| {
                o.point_idx = k;
                o
            })
        })
        .collect();
    let schema = super::pair_obs::observations_v2_to_v1(&obs);
    let res = solve_observations_tracks_v1(&schema, BaOptions::default()).unwrap();
    let roll = res.cameras[1].rotation[1][0].asin().to_degrees();
    assert!(roll.abs() < 1.0, "rolled by {roll} degrees");
}
