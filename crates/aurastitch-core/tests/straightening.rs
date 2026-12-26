use aurastitch_core::ba::compute_straightening_rotation_angles_v2;
use aurastitch_core::observations::schema::ObservationsV2;
use aurastitch_core::types::{CameraPose, StraightenConstraint};

#[test]
fn test_straightening_vertical_line() {
    let p = aurastitch_core::lens::LensParams::from_image_size_default(1000, 1000);
    let focal = p.fx;

    // Camera tilted by 5 degrees roll
    let roll = 5.0f64.to_radians();
    let (sr, cr) = roll.sin_cos();
    let r = nalgebra::Matrix3::new(cr, -sr, 0.0, sr, cr, 0.0, 0.0, 0.0, 1.0);

    let cameras = vec![CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: focal,
        lens: Some(p),
        ca: None,
        translation: None,
    }];

    // Two points that form a vertical line in world space (e.g. x=0, y=[-0.5, 0.5], z=1)
    // But they are observed in the tilted camera.
    // world_dir = R * bearing
    // bearing = R^T * world_dir

    let w1 = nalgebra::Vector3::new(0.0, -0.5, 1.0).normalize();
    let w2 = nalgebra::Vector3::new(0.0, 0.5, 1.0).normalize();

    let b1 = r.transpose() * w1;
    let b2 = r.transpose() * w2;

    // Pixels use the y-up camera convention (camera y negated at the pixel
    // boundary — see lens::bearing_from_pixel_yup), matching the engine.
    let u1 = p.cx + focal * (b1.x / b1.z);
    let v1 = p.cy - focal * (b1.y / b1.z);

    let u2 = p.cx + focal * (b2.x / b2.z);
    let v2 = p.cy - focal * (b2.y / b2.z);

    let obs = ObservationsV2 {
        version: 2,
        observations: vec![],
        image_sizes: vec![(1000, 1000)],
        initial_cameras: cameras.clone(),
        lens_groups: vec![],
        image_lens_group_ids: vec!["lg0".to_string()],
        optimize: Default::default(),
        viewpoint_images: vec![],
        rig: None,
    };

    let constraints = vec![StraightenConstraint::VerticalLine {
        image_idx: 0,
        point_a: [u1, v1],
        point_b: [u2, v2],
    }];

    let (pitch_deg, roll_deg) =
        compute_straightening_rotation_angles_v2(&obs, &cameras, &constraints).unwrap();

    println!("Recovered pitch: {}, roll: {}", pitch_deg, roll_deg);

    // We expect recovered roll to be approx 5 degrees to fix the 5 degree tilt.
    assert!(pitch_deg.abs() < 1e-1);
    assert!((roll_deg - 5.0).abs() < 1e-1);
}

#[test]
fn any_number_of_lines_straightens_fully() {
    let p = aurastitch_core::lens::LensParams::from_image_size_default(1000, 1000);
    let (pitch, roll) = (4.0f64.to_radians(), 3.0f64.to_radians());
    // The world content sits tilted in front of an identity camera, so the
    // straightening has to undo exactly this rotation.
    let straighten = nalgebra::Rotation3::from_axis_angle(&nalgebra::Vector3::x_axis(), pitch)
        * nalgebra::Rotation3::from_axis_angle(&nalgebra::Vector3::z_axis(), roll);
    let pixel = |x: f64| {
        let b = straighten.inverse() * nalgebra::Vector3::new(x, 0.0, 1.0);
        [p.cx + p.fx * b.x / b.z, p.cy - p.fx * b.y / b.z]
    };
    let cameras = vec![CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: p.fx,
        lens: Some(p),
        ca: None,
        translation: None,
    }];
    let obs = ObservationsV2 {
        version: 2,
        observations: vec![],
        image_sizes: vec![(1000, 1000)],
        initial_cameras: cameras.clone(),
        lens_groups: vec![],
        image_lens_group_ids: vec!["lg0".to_string()],
        optimize: Default::default(),
        viewpoint_images: vec![],
        rig: None,
    };
    for lines in [2usize, 4, 40, 60, 150, 1000] {
        let constraints: Vec<_> = (0..lines)
            .map(|i| {
                let x = -0.5 + (i % 4) as f64 * 0.1;
                StraightenConstraint::HorizontalLine {
                    image_idx: 0,
                    point_a: pixel(x),
                    point_b: pixel(x + 0.6),
                }
            })
            .collect();
        let (pitch_deg, roll_deg) =
            compute_straightening_rotation_angles_v2(&obs, &cameras, &constraints).unwrap();
        assert!(
            (pitch_deg - 4.0).abs() < 1e-6 && (roll_deg - 3.0).abs() < 1e-6,
            "{lines} lines: pitch {pitch_deg}, roll {roll_deg}"
        );
    }
}
