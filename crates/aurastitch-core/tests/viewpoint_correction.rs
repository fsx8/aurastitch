use aurastitch_core::ba::{solve_observations_tracks_v2, BaOptions};
use aurastitch_core::observations::schema::{ObservationV1, ObservationsV2, OptimizeV1};
use aurastitch_core::types::CameraPose;
use nalgebra::Vector3;

#[test]
fn test_viewpoint_correction_recovery() {
    let p = aurastitch_core::lens::LensParams::from_image_size_default(1000, 1000);
    let focal = p.fx;
    let cx = p.cx;
    let cy = p.cy;

    // True translation of image 1
    let true_t1 = Vector3::new(0.1, -0.05, 0.02);

    let mut observations = Vec::new();
    let mut point_idx = 0;

    // Generate points on floor Z = 1.0
    for x in [-0.4f64, -0.2, 0.0, 0.2, 0.4] {
        for y in [-0.4f64, -0.2, 0.0, 0.2, 0.4] {
            let world_pos = Vector3::new(x, y, 1.0);

            // Image 0 at origin
            let b0 = world_pos.normalize();
            // y-up camera convention (see lens::bearing_from_pixel_yup).
            let u0 = cx + focal * (b0.x / b0.z);
            let v0 = cy - focal * (b0.y / b0.z);
            observations.push(ObservationV1 {
                image_idx: 0,
                point_idx,
                x_px: u0,
                y_px: v0,
                weight: 1.0,
                enabled: true,
                source: "test".to_string(),
                user_id: None,
            });

            // Image 1 at true_t1
            let b1 = (world_pos - true_t1).normalize();
            let u1 = cx + focal * (b1.x / b1.z);
            let v1 = cy - focal * (b1.y / b1.z);
            observations.push(ObservationV1 {
                image_idx: 1,
                point_idx,
                x_px: u1,
                y_px: v1,
                weight: 1.0,
                enabled: true,
                source: "test".to_string(),
                user_id: None,
            });

            point_idx += 1;
        }
    }

    let obs = ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(1000, 1000), (1000, 1000)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: focal,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: focal,
                lens: Some(p),
                ca: None,
                translation: None,
            },
        ],
        lens_groups: vec![aurastitch_core::lens::LensGroup {
            id: "lg0".to_string(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
        optimize: OptimizeV1 {
            optimize_poses: true,
            optimize_lens: false,
            optimize_viewpoint: true,
            viewpoint_plane_axis: "z".to_string(),
            ..OptimizeV1::default()
        },
        viewpoint_images: vec![1],
        rig: None,
    };

    let res = solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap();

    assert_eq!(res.cameras.len(), 2);
    let t1 = res.cameras[1].translation.unwrap();

    println!("Recovered t1: {:?}", t1);
    println!("True t1: {:?}", true_t1);

    // Check if recovered translation is close to true translation.
    // Tolerance is a bit loose because of the heuristic and small number of points.
    assert!((t1[0] - true_t1.x).abs() < 1e-2);
    assert!((t1[1] - true_t1.y).abs() < 1e-2);
    assert!((t1[2] - true_t1.z).abs() < 1e-2);
}

/// Two cameras at the origin and a displaced one, looking at points whose
/// distance grows by `depth_step` from one to the next (0 = a flat plane).
fn displaced_camera_scene(depth_step: f64) -> ObservationsV2 {
    let p = aurastitch_core::lens::LensParams::from_image_size_default(1000, 1000);
    let focal = p.fx;
    let cx = p.cx;
    let cy = p.cy;

    let mut observations = Vec::new();
    let mut point_idx = 0;

    for x in [-0.4f64, -0.2, 0.0, 0.2, 0.4] {
        for y in [-0.4f64, -0.2, 0.0, 0.2, 0.4] {
            let z_val = 1.0 + (point_idx as f64 * depth_step);
            let world_pos = Vector3::new(x, y, z_val);

            // Image 0 at origin
            let b0 = world_pos.normalize();
            let u0 = cx + focal * (b0.x / b0.z);
            let v0 = cy + focal * (b0.y / b0.z);
            observations.push(ObservationV1 {
                image_idx: 0,
                point_idx,
                x_px: u0,
                y_px: v0,
                weight: 1.0,
                enabled: true,
                source: "test".to_string(),
                user_id: None,
            });

            // Image 1 also at origin, so it sees the same pixels.
            observations.push(ObservationV1 {
                image_idx: 1,
                point_idx,
                x_px: u0,
                y_px: v0,
                weight: 1.0,
                enabled: true,
                source: "test".to_string(),
                user_id: None,
            });

            // Image 2 at translation, participating in viewpoint correction
            let t2_true = Vector3::new(0.3, 0.0, 0.0);
            let b2 = (world_pos - t2_true).normalize();
            let u2 = cx + focal * (b2.x / b2.z);
            let v2 = cy + focal * (b2.y / b2.z);
            observations.push(ObservationV1 {
                image_idx: 2,
                point_idx,
                x_px: u2,
                y_px: v2,
                weight: 1.0,
                enabled: true,
                source: "test".to_string(),
                user_id: None,
            });

            point_idx += 1;
        }
    }

    ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(1000, 1000), (1000, 1000), (1000, 1000)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: focal,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: focal,
                lens: Some(p),
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: focal,
                lens: Some(p),
                ca: None,
                translation: None,
            },
        ],
        lens_groups: vec![aurastitch_core::lens::LensGroup {
            id: "lg0".to_string(),
            kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
            params: p,
            locks: aurastitch_core::lens::LensLocks::default(),
            priors: aurastitch_core::lens::LensPriors::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        }],
        image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string(), "lg0".to_string()],
        optimize: OptimizeV1 {
            optimize_poses: true,
            optimize_lens: false,
            optimize_viewpoint: true,
            viewpoint_plane_axis: "z".to_string(),
            ..OptimizeV1::default()
        },
        viewpoint_images: vec![2],
        rig: None,
    }
}

#[test]
fn test_viewpoint_correction_violation_warning() {
    let solve = |depth_step: f64| {
        let obs = displaced_camera_scene(depth_step);
        solve_observations_tracks_v2(&obs, BaOptions::default()).unwrap()
    };

    let flat = solve(0.0);
    assert!(flat.mean_reprojection_error < 1e-3);
    assert!(flat.warnings.is_empty(), "{:?}", flat.warnings);

    // We expect a warning because image 2's assumption is violated.
    let uneven = solve(0.05);
    assert!(!uneven.warnings.is_empty());
    assert!(uneven.warnings[0].contains("viewpoint correction assumption violated"));
}
