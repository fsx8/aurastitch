//! Bundle-adjustment regressions on exact synthetic captures: one world frame
//! for pinned and solved images, camera translations in every residual, and
//! honest scores for points that cannot be projected.

use aurastitch_core::ba::{
    compute_track_diagnostics, solve_observations_tracks_v1, solve_observations_tracks_v2,
    solve_observations_v1, BaOptions,
};
use aurastitch_core::lens::{FisheyeCircleParams, LensGroup, LensModelKind, LensParams};
use aurastitch_core::observations::schema::{
    ObservationV1, ObservationsV1, ObservationsV2, OptimizeV1, RigConstraintsV1,
    RigSlotConstraintV1,
};
use aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg as ypr;
use aurastitch_core::types::CameraPose;
use nalgebra::{Matrix3, Vector3};

const W: u32 = 1000;
const H: u32 = 800;

fn array(m: &Matrix3<f64>) -> [[f64; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| m[(i, j)]))
}

fn matrix(c: &CameraPose) -> Matrix3<f64> {
    Matrix3::from_fn(|i, j| c.rotation[i][j])
}

fn camera(rotation: &Matrix3<f64>, lens: LensParams, t: Option<[f64; 3]>) -> CameraPose {
    CameraPose {
        rotation: array(rotation),
        focal_length_px: lens.fx,
        lens: Some(lens),
        ca: None,
        translation: t,
    }
}

fn observation(image_idx: usize, point_idx: u32, [x_px, y_px]: [f64; 2]) -> ObservationV1 {
    ObservationV1 {
        image_idx: image_idx as u32,
        point_idx,
        x_px,
        y_px,
        weight: 1.0,
        enabled: true,
        source: "test".into(),
        user_id: None,
    }
}

/// Pixel of a camera-frame direction (y up), if it lands in the frame.
fn pixel(lens: &LensParams, b: Vector3<f64>) -> Option<[f64; 2]> {
    if b.z < 0.1 {
        return None;
    }
    let (x, y) =
        aurastitch_core::lens::project_bearing_to_pixel(lens, Vector3::new(b.x, -b.y, b.z))?;
    (x >= 0.0 && y >= 0.0 && x < f64::from(W) && y < f64::from(H)).then_some([x, y])
}

fn angle_deg(a: &Matrix3<f64>, b: &Matrix3<f64>) -> f64 {
    let r = a.transpose() * b;
    ((r.trace() - 1.0) * 0.5)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

/// `points` seen by cameras at `rotations`/`translations`, as a V2 problem
/// whose initial poses are the true ones.
fn scene(
    lens: LensParams,
    rotations: &[Matrix3<f64>],
    translations: &[Vector3<f64>],
    points: &[Vector3<f64>],
) -> ObservationsV2 {
    let mut observations = Vec::new();
    for (track, p) in points.iter().enumerate() {
        for (i, (r, t)) in rotations.iter().zip(translations).enumerate() {
            if let Some(px) = pixel(&lens, r.transpose() * (p - t)) {
                observations.push(observation(i, track as u32, px));
            }
        }
    }
    let n = rotations.len();
    ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(W, H); n],
        initial_cameras: rotations
            .iter()
            .zip(translations)
            .map(|(r, t)| camera(r, lens, (t.norm() > 0.0).then_some([t.x, t.y, t.z])))
            .collect(),
        lens_groups: vec![LensGroup {
            id: "lg0".into(),
            kind: LensModelKind::PinholeRadtan,
            params: lens,
            locks: Default::default(),
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".into(); n],
        optimize: OptimizeV1 {
            optimize_lens: false,
            ..Default::default()
        },
        viewpoint_images: Vec::new(),
        rig: None,
    }
}

fn directions() -> Vec<Vector3<f64>> {
    let mut out = Vec::new();
    for lat in (-60..=60).step_by(6) {
        for lon in (-90..=150).step_by(6) {
            out.push(ypr(f64::from(lon), f64::from(lat), 0.0) * Vector3::z());
        }
    }
    out
}

/// Points on the z = 1 plane viewpoint correction assumes.
fn plane_points() -> Vec<Vector3<f64>> {
    (0..49)
        .map(|k| Vector3::new(f64::from(k % 7 - 3) * 0.13, f64::from(k / 7 - 3) * 0.1, 1.0))
        .collect()
}

fn lens() -> LensParams {
    LensParams::from_image_size_default(W, H)
}

fn assert_fixed_frame(name: &str, mut obs: ObservationsV2, truth: &[Matrix3<f64>], fixed: &[u32]) {
    obs.optimize.fixed_images = fixed.to_vec();
    let result = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    for (i, (camera, truth)) in result.cameras.iter().zip(truth).enumerate() {
        let error = angle_deg(&matrix(camera), truth);
        assert!(
            error < 0.05,
            "{name}: image {i} is {error} degrees from the pinned images' frame"
        );
        if fixed.contains(&(i as u32)) {
            assert_eq!(camera.rotation, array(truth), "{name}: image {i} moved");
        }
    }
    assert!(
        result.mean_reprojection_error < 0.5,
        "{name}: {} px",
        result.mean_reprojection_error
    );
}

/// Poses of a leveled earlier solution: the root is not at the identity.
fn leveled_row() -> Vec<Matrix3<f64>> {
    [(20.0, 6.0, -4.0), (42.0, 5.0, 1.0), (63.0, 8.0, 2.0)]
        .map(|(y, p, r)| ypr(y, p, r))
        .to_vec()
}

#[test]
fn pinned_images_and_solved_images_share_a_frame() {
    let truth = leveled_row();
    let still = vec![Vector3::zeros(); 3];
    let obs = scene(lens(), &truth, &still, &directions());
    for fixed in [&[0u32][..], &[0, 1], &[1], &[2]] {
        assert_fixed_frame("rotation only", obs.clone(), &truth, fixed);
    }

    // A distorted lens takes the world-position solver instead.
    let distorted = LensParams {
        k1: -0.05,
        ..lens()
    };
    let obs = scene(distorted, &truth, &still, &directions());
    for fixed in [&[0u32][..], &[0, 1], &[1], &[2]] {
        assert_fixed_frame("distorted", obs.clone(), &truth, fixed);
    }
}

#[test]
fn pinned_rig_instances_and_solved_ones_share_a_frame() {
    let slots = [Matrix3::identity(), ypr(35.0, 0.0, 0.0)];
    let instances = [
        ypr(15.0, 5.0, -3.0),
        ypr(40.0, 7.0, 2.0),
        ypr(66.0, 4.0, 1.0),
    ];
    let truth: Vec<_> = instances
        .iter()
        .flat_map(|i| slots.iter().map(move |s| i * s))
        .collect();
    let mut obs = scene(lens(), &truth, &[Vector3::zeros(); 6], &directions());
    obs.rig = Some(RigConstraintsV1 {
        version: 1,
        slots: slots
            .iter()
            .enumerate()
            .map(|(i, s)| RigSlotConstraintV1 {
                id: format!("s{i}"),
                rotation_rig_from_cam: array(s),
                translation_rig: None,
                lock_rotation: true,
                lock_translation: true,
            })
            .collect(),
        instances: vec!["i0".into(), "i1".into(), "i2".into()],
        image_instance: vec![Some(0), Some(0), Some(1), Some(1), Some(2), Some(2)],
        image_slot: vec![Some(0), Some(1), Some(0), Some(1), Some(0), Some(1)],
    });
    // The free solve converges to a fraction of a degree; anything beyond is
    // a frame error.
    for fixed in [&[0u32, 1][..], &[2, 3], &[0, 1, 2, 3]] {
        let mut free = obs.clone();
        free.optimize.fixed_images = Vec::new();
        let free = solve_observations_tracks_v2(&free, BaOptions::default()).unwrap();
        let relative =
            |c: &[CameraPose], i: usize, j: usize| matrix(&c[i]).transpose() * matrix(&c[j]);
        let solver_error = (1..6)
            .map(|j| {
                angle_deg(
                    &relative(&free.cameras, 0, j),
                    &(truth[0].transpose() * truth[j]),
                )
            })
            .fold(0.0, f64::max);
        let mut pinned = obs.clone();
        pinned.optimize.fixed_images = fixed.to_vec();
        let result = solve_observations_tracks_v2(&pinned, BaOptions::default()).unwrap();
        for (i, c) in result.cameras.iter().enumerate() {
            let error = angle_deg(&matrix(c), &truth[i]);
            assert!(
                error < 2.0 * solver_error + 0.05,
                "pinned {fixed:?}: image {i} is {error} degrees off (free solve {solver_error})"
            );
        }
    }
}

/// Two displaced cameras over the plane, at their exact poses.
fn displaced_scene() -> ObservationsV2 {
    let mut obs = scene(
        lens(),
        &[
            Matrix3::identity(),
            Matrix3::identity(),
            Matrix3::identity(),
        ],
        &[
            Vector3::zeros(),
            Vector3::new(0.12, -0.05, 0.04),
            Vector3::new(-0.1, 0.06, -0.03),
        ],
        &plane_points(),
    );
    obs.viewpoint_images = vec![1, 2];
    obs
}

#[test]
fn viewpoint_error_counts_both_camera_positions() {
    let mut obs = displaced_scene();
    obs.optimize.optimize_viewpoint = true;
    let result = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
    assert!(
        result.mean_reprojection_error < 0.5,
        "an exact viewpoint solution scored {} px",
        result.mean_reprojection_error
    );
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
}

#[test]
fn lens_calibration_accounts_for_displaced_cameras() {
    // The initial lens is the true one: nothing may move away from it.
    for self_calib in ["focal", "focal+dist"] {
        let mut obs = displaced_scene();
        obs.optimize.optimize_viewpoint = true;
        obs.optimize.self_calib = self_calib.into();
        obs.optimize.self_calib_iters = 6;
        let result = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();
        let (got, truth) = (result.lens_groups[0].params, lens());
        assert!(
            (got.fx / truth.fx - 1.0).abs() < 0.01 && got.k1.abs() < 0.01 && got.k2.abs() < 0.01,
            "{self_calib}: parallax was read as lens error: f {} (true {}), k1 {}, k2 {}",
            got.fx,
            truth.fx,
            got.k1,
            got.k2
        );
        assert!(
            result.mean_reprojection_error < 0.5,
            "{self_calib}: {} px",
            result.mean_reprojection_error
        );
    }
}

#[test]
fn a_single_vertical_match_tilts_the_right_way() {
    // One match cannot fix a rotation, so the pixel shift becomes a small yaw
    // and pitch. The shift must be explained, not doubled.
    let pose = CameraPose {
        rotation: array(&Matrix3::identity()),
        focal_length_px: 1000.0,
        lens: None,
        ca: None,
        translation: None,
    };
    for (dx, dy) in [(0.0, 40.0), (30.0, 0.0), (25.0, -35.0)] {
        let obs = aurastitch_core::types::ObservationsV1 {
            version: 1,
            observations: vec![aurastitch_core::types::Observation {
                image_i: 0,
                image_j: 1,
                point_i: [499.5, 399.5],
                point_j: [499.5 + dx, 399.5 + dy],
            }],
            image_sizes: vec![(W, H); 2],
            initial_cameras: vec![pose.clone(); 2],
        };
        let result = solve_observations_v1(&obs, BaOptions::default()).unwrap();
        assert!(
            result.mean_reprojection_error < 0.1,
            "shift ({dx}, {dy}) leaves {} px",
            result.mean_reprojection_error
        );
    }
}

fn fisheye(fov_deg: f64) -> LensParams {
    LensParams::from_fisheye_circle(
        W,
        H,
        FisheyeCircleParams {
            fov_deg,
            ..Default::default()
        },
    )
}

#[test]
fn a_pair_without_usable_points_does_not_outrank_a_measured_one() {
    // 0-1 and 1-2 are measured with 6 points each. 0-2 has 20 matches, all
    // in the black corners outside the image circle.
    let lens = fisheye(180.0);
    let truth = [
        Matrix3::identity(),
        ypr(30.0, 0.0, 0.0),
        ypr(60.0, 0.0, 0.0),
    ];
    let mut observations = Vec::new();
    let mut track = 0;
    for (a, b) in [(0usize, 1usize), (1, 2)] {
        for k in 0..6 {
            let mid = 15.0 + 30.0 * a as f64;
            let dir = ypr(
                mid + 3.0 * f64::from(k) - 8.0,
                4.0 * f64::from(k % 3) - 4.0,
                0.0,
            ) * Vector3::z();
            for i in [a, b] {
                let px = pixel(&lens, truth[i].transpose() * dir).unwrap();
                observations.push(observation(i, track, px));
            }
            track += 1;
        }
    }
    for k in 0..20 {
        let corner = [5.0 + f64::from(k), 5.0];
        observations.push(observation(0, track, corner));
        observations.push(observation(2, track, corner));
        track += 1;
    }
    let obs = ObservationsV1 {
        version: 1,
        observations,
        image_sizes: vec![(W, H); 3],
        initial_cameras: vec![camera(&Matrix3::identity(), lens, None); 3],
    };
    let result = solve_observations_tracks_v1(&obs, BaOptions::default()).unwrap();
    for (c, t) in result.cameras.iter().zip(&truth) {
        let error = angle_deg(&matrix(c), t);
        assert!(error < 0.01, "{error} degrees off");
    }
}

#[test]
fn diagnostics_score_unprojectable_points_as_errors() {
    // The second camera looks the other way: its point is a contradiction,
    // not a perfect fit.
    let lens = lens();
    let center = [499.5, 399.5];
    let cameras = vec![
        camera(&Matrix3::identity(), lens, None),
        camera(&ypr(170.0, 0.0, 0.0), lens, None),
    ];
    let obs = |cameras: &[CameraPose], observations| ObservationsV1 {
        version: 1,
        observations,
        image_sizes: vec![(W, H); 2],
        initial_cameras: cameras.to_vec(),
    };
    let contradicting = obs(
        &cameras,
        vec![observation(0, 0, center), observation(1, 0, center)],
    );
    let tracks = compute_track_diagnostics(&contradicting, &cameras, "z").unwrap();
    assert!(tracks[0].max_error_px > 1e5, "{:?}", tracks[0]);

    // A 210 degree fisheye does see behind the camera.
    let lens = fisheye(210.0);
    let turned = ypr(100.0, 0.0, 0.0);
    let cameras = vec![
        camera(&Matrix3::identity(), lens, None),
        camera(&turned, lens, None),
    ];
    let behind = turned.transpose() * Vector3::z();
    assert!(behind.z < 0.0);
    let (x, y) = aurastitch_core::lens::project_bearing_to_pixel(
        &lens,
        Vector3::new(behind.x, -behind.y, behind.z),
    )
    .unwrap();
    let shifted = obs(
        &cameras,
        vec![observation(0, 0, center), observation(1, 0, [x, y + 20.0])],
    );
    let tracks = compute_track_diagnostics(&shifted, &cameras, "z").unwrap();
    let max = tracks[0].max_error_px;
    assert!((5.0..40.0).contains(&max), "{:?}", tracks[0]);
}
