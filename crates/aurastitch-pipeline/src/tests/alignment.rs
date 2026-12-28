//! Camera solving, leveling and reuse of stored solutions.

use super::*;

#[test]
fn sequence_alignment_lock_overrides_initial_cameras_without_io() {
    let stale_lens = aurastitch_core::lens::LensParams::from_image_size_default(32, 16);
    let stale_ca = aurastitch_core::color::ChromaticAberrationParams {
        enabled: true,
        mode: aurastitch_core::color::ChromaticAberrationMode::Scale,
        s_r: 0.1,
        s_b: -0.1,
    };
    let mut cams = vec![
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 100.0,
            lens: None,
            ca: None,
            translation: None,
        },
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 200.0,
            // Pre-seed stale values to ensure the lock clears them when the seed is `None`.
            lens: Some(stale_lens),
            ca: Some(stale_ca),
            translation: Some([9.0, 9.0, 9.0]),
        },
    ];

    let lock = aurastitch_project::SequenceAlignmentLockV1 {
        version: 1,
        created_at: None,
        cameras: vec![
            aurastitch_project::SequenceCameraSeedV1 {
                rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                translation: Some([1.0, 2.0, 3.0]),
                focal_length_px: Some(123.0),
                lens: None,
                ca: None,
            },
            aurastitch_project::SequenceCameraSeedV1 {
                rotation: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]],
                translation: None,
                focal_length_px: None,
                lens: None,
                ca: None,
            },
        ],
        connected_pairs: Vec::new(),
        reference_mean_reprojection_error_px: None,
    };

    let proj = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),

        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: Some(aurastitch_project::SequenceSettingsV1 {
            enabled: true,
            lock: Default::default(),
            alignment_lock: Some(lock),
        }),
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    Pipeline::apply_sequence_alignment_lock_to_initial_cameras(&proj, &mut cams).unwrap();
    assert_eq!(cams[0].translation, Some([1.0, 2.0, 3.0]));
    assert!((cams[0].focal_length_px - 123.0).abs() < 1e-12);
    assert_eq!(cams[0].rotation[0][1], -1.0);
    assert_eq!(cams[1].rotation[1][2], -1.0);
    // focal unchanged for camera 1 (no seed).
    assert!((cams[1].focal_length_px - 200.0).abs() < 1e-12);
    // Optional seed fields must clear stale values.
    assert_eq!(cams[1].translation, None);
    assert_eq!(cams[1].lens, None);
    assert_eq!(cams[1].ca, None);
}

#[test]
fn straightening_failure_is_surfaced_as_run_report_warning() {
    use aurastitch_core::types::StraightenConstraint;

    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    // A non-finite constraint point makes the straightening solve fail
    // deterministically ("invalid bearing vector").
    project.straighten_constraints = Some(vec![StraightenConstraint::VerticalLine {
        image_idx: 0,
        point_a: [f64::NAN, 8.0],
        point_b: [31.0, 8.0],
    }]);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    pipeline.set_gpu_enabled(false);
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_metrics, _cameras, _exposure, _seam, _stats, run_report) = pipeline
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .expect("render must still complete when straightening fails");
    assert!(
        run_report
            .warnings
            .iter()
            .any(|w| w.contains("straightening failed")),
        "expected a straightening warning in the run report, got {:?}",
        run_report.warnings
    );
    // The output is the panorama as solved, without the straightening.
    project.straighten_constraints = None;
    project.save_json(&project_path).unwrap();
    let plain = render_final_image(&dir.path().join("cache-plain"), &project_path, None);
    assert_shows_a_picture(&plain);
    assert!(out.into_image_rgba8().unwrap() == plain);
}

/// Exact tracks of three images 12 degrees apart, taken at `f_true`, on cameras
/// whose lens claims `hint`.
fn three_image_row(
    f_true: f64,
    hint: f64,
) -> aurastitch_core::observations::schema::ObservationsV2 {
    use aurastitch_core::lens::LensParams;
    use aurastitch_core::observations::schema::ObservationV1;

    let (w, h) = (200.0f64, 150.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
    let n_images = 3usize;

    // Ground-truth yaw-only cameras at 12-degree steps.
    let yaw = |deg: f64| deg.to_radians();
    let rot_y = |t: f64| {
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = (0..n_images).map(|i| rot_y(yaw(12.0 * i as f64))).collect();

    // Deterministic world directions covering the overlap; a track is
    // emitted for every image whose projection lands in bounds.
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..10 {
        for px in 1..10 {
            // Direction of pixel grid (px, py) on image 0, in world frame.
            let bx = ((px as f64 / 9.0) * (w - 1.0) - cx) / f_true;
            let by = ((py as f64 / 9.0) * (h - 1.0) - cy) / f_true;
            let d0 = [bx, by, 1.0];
            let norm = (d0[0] * d0[0] + d0[1] * d0[1] + d0[2] * d0[2]).sqrt();
            let d: Vec<f64> = d0.iter().map(|v| v / norm).collect();
            let mut any = false;
            for (i, r) in gt.iter().enumerate() {
                // b = R^T * d
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + f_true * (b[0] / b[2]);
                let y = cy + f_true * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                });
                any = true;
            }
            if any {
                point_idx += 1;
            }
        }
    }
    // Need enough multi-image tracks for pairwise Kabsch on every pair.
    assert!(point_idx >= 20, "synthetic tracks too sparse: {point_idx}");

    let lens = LensParams {
        fx: hint,
        fy: hint,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
    };
    let initial_cameras = (0..n_images)
        .map(|_| aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: hint,
            lens: Some(lens),
            ca: None,
            translation: None,
        })
        .collect();

    aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w as u32, h as u32); n_images],
        initial_cameras,
        lens_groups: Vec::new(),
        image_lens_group_ids: Vec::new(),
        optimize: Default::default(),
        viewpoint_images: Vec::new(),
        rig: None,
    }
}

/// Regression test: the rotation-only V1 focal sweep must sweep the
/// EFFECTIVE focal. Bearing solvers read `lens.fx/fy` when a lens model
/// is attached on the initial cameras (which
/// `compute_observations_schema` always sets), so a sweep that only
/// writes `focal_length_px` evaluates every grid point at the same fixed
/// lens focal and silently renders at the lens default. On the full-res
/// OpenCV boat set that pinned the re-solve at 13.7px while the true
/// landscape minimum (~1.8px) sat one grid step away.
#[test]
fn focal_sweep_recovers_true_focal_through_lens_params() {
    // Initial cameras carry a WRONG lens focal (half the truth), mirroring
    // the lens-group defaults that compute_observations_schema attaches.
    let f_true = 150.0f64;
    let obs = three_image_row(f_true, f_true * 0.5);

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let result = pipeline
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("rotation-only BA must converge on synthetic tracks");

    assert!(
        result.mean_reprojection_error < 2.0,
        "sweep pinned at the wrong lens focal: mean error {}px",
        result.mean_reprojection_error
    );
    let cam = &result.cameras[0];
    let eff = cam
        .lens
        .as_ref()
        .map(|l| l.fx)
        .unwrap_or(cam.focal_length_px);
    assert!(
        (eff - f_true).abs() < 5.0,
        "recovered effective focal {eff:.1}px, expected ~{f_true:.1}px"
    );
    assert_eq!(
        cam.focal_length_px, eff,
        "focal fields must stay consistent"
    );
    // Sanity: rotations actually solved (non-identity for yawed images).
    let r1 = &result.cameras[1].rotation;
    assert!((r1[0][0] - 12f64.to_radians().cos()).abs() < 0.05);
}

/// The sweep's grid steps over the hinted focal; when that one fits better than
/// anything on the grid it is kept.
#[test]
fn focal_sweep_keeps_a_hint_it_cannot_beat() {
    let obs = three_image_row(150.0, 150.0);
    let (res, _) = solve_rotation_panorama_v1_focal_sweep(&obs).unwrap();
    assert_eq!(res.cameras[0].focal_length_px, 150.0);
    assert_eq!(res.cameras[0].lens.unwrap().fx, 150.0);
    assert!(res.mean_reprojection_error < 1e-6);
}

#[test]
fn dropping_the_only_connection_strands_an_image() {
    let row = three_image_row(150.0, 150.0);
    let without = |image: u32| {
        let mut left = aurastitch_core::observations::schema::ObservationsV1 {
            version: 1,
            observations: row.observations.clone(),
            image_sizes: row.image_sizes.clone(),
            initial_cameras: row.initial_cameras.clone(),
        };
        left.observations.retain(|o| o.image_idx != image);
        left
    };
    let (all, first_two) = (without(9), without(2));
    assert!(strands_an_image(&all, &first_two));
    // An image that had no connection before cannot lose one.
    assert!(!strands_an_image(&first_two, &first_two));
}

/// A valid persisted camera solution is returned as-is: no solve runs
/// (iterations == 0, stored mean error and poses are echoed back).
#[test]
fn project_camera_solution_honored_when_inputs_unchanged() {
    let project = two_image_project_with_cps();
    let cameras = vec![
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        },
        aurastitch_core::types::CameraPose {
            rotation: [[0.98, 0.0, 0.2], [0.0, 1.0, 0.0], [-0.2, 0.0, 0.98]],
            focal_length_px: 812.0,
            lens: None,
            ca: None,
            translation: None,
        },
    ];
    let solution =
        aurastitch_project::build_camera_solution(&project, &cameras, "test:solver", 4.2)
            .expect("solution must build for matching counts");
    let mut project = project;
    project.camera_solution = Some(solution);

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (result, _placement) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("honored solution must pass through");

    assert_eq!(result.mean_reprojection_error, 4.2, "sentinel error echoed");
    assert_eq!(result.iterations, 0, "no solve must run");
    assert_eq!(
        result.cameras[1].rotation, cameras[1].rotation,
        "stored pose echoed"
    );
    assert_eq!(result.cameras[1].focal_length_px, 812.0);
}

// ---- Level in second pass ----

/// Pixel for a camera-frame bearing under the engine's y-up pinhole
/// convention (`ba::geometry::bearing_to_pixel_pinhole_yup`), mirrored here because
/// the helper is crate-private.
fn pinhole_pixel(w: u32, h: u32, f: f64, b: [f64; 3]) -> [f64; 2] {
    let n = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    let (bx, by, bz) = (b[0] / n, b[1] / n, b[2] / n);
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    [cx + f * (bx / bz), cy - f * (by / bz)]
}

fn pinhole_bearing(w: u32, h: u32, f: f64, px: f64, py: f64) -> [f64; 3] {
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let v = [(px - cx) / f, (cy - py) / f, 1.0];
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn rot_vec(r: &[[f64; 3]; 3], v: &[f64; 3]) -> [f64; 3] {
    [
        r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
        r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
        r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
    ]
}

fn rot_vec_transposed(r: &[[f64; 3]; 3], v: &[f64; 3]) -> [f64; 3] {
    [
        r[0][0] * v[0] + r[1][0] * v[1] + r[2][0] * v[2],
        r[0][1] * v[0] + r[1][1] * v[1] + r[2][1] * v[2],
        r[0][2] * v[0] + r[1][2] * v[1] + r[2][2] * v[2],
    ]
}

/// Default-off byte identity: a project without the field and a project
/// with `level_second_pass: false` produce identical solve output.
#[test]
fn level_second_pass_disabled_matches_unset_project() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (unset, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    let mut explicit = project.clone();
    explicit.optimize = Some(aurastitch_project::ProjectOptimizeV1::default());
    assert!(!explicit.optimize.as_ref().unwrap().level_second_pass);
    let dir2 = tempfile::tempdir().unwrap();
    let mut pipeline2 = Pipeline::new(dir2.path().join("cache"));
    let mut stats2 = PipelineRunStats::default();
    let (off, _) = pipeline2
        .compute_bundle_adjust_with_project_solution(
            &explicit,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats2,
        )
        .unwrap();

    assert_eq!(unset.cameras.len(), off.cameras.len());
    for (a, b) in unset.cameras.iter().zip(off.cameras.iter()) {
        assert_eq!(a.rotation, b.rotation);
        assert_eq!(a.translation, b.translation);
    }
    assert_eq!(unset.warnings, off.warnings);
    assert_eq!(
        unset.mean_reprojection_error.to_bits(),
        off.mean_reprojection_error.to_bits()
    );
}

/// Flag on without constraints: the pass is a no-op with a run-report
/// warning; the poses are untouched.
#[test]
fn level_second_pass_warns_without_constraints() {
    let mut project = two_image_project_with_cps();
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });
    assert!(project.straighten_constraints.is_none());

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (ba, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    assert!(
        ba.warnings
            .iter()
            .any(|w| w.contains("level_second_pass") && w.contains("no horizontal/vertical")),
        "expected the no-constraints warning, got {:?}",
        ba.warnings
    );
}

#[test]
fn single_fixed_image_preserves_seed_and_final_artifacts_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_renderable_project(dir.path());
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        fixed_images: vec![0],
        ..Default::default()
    });
    let mut obs = minimal_two_image_obs();
    obs.initial_cameras[0].rotation = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
    obs.initial_cameras[0].focal_length_px = 437.0;
    let expected = serde_json::to_value(&obs).unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let path = dir.path().join("project.json");
    let seeded = pipeline
        .seed_obs_initial_cameras_for_fixed_prefix(
            &path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            obs,
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&seeded).unwrap(), expected);

    let alignment = pipeline
        .compute_alignment_artifacts(
            &path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .unwrap();
    let artifacts = pipeline
        .compute_final_artifacts(
            &path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .unwrap();
    assert_eq!(alignment.cameras.len(), 2);
    assert_eq!(artifacts.cameras.len(), 2);
    assert_eq!(alignment.cameras[0].rotation, artifacts.cameras[0].rotation);
    assert_eq!(
        alignment.cameras[0].focal_length_px,
        artifacts.cameras[0].focal_length_px
    );
}

#[test]
fn render_keeps_editor_rotation_after_second_pass_leveling() {
    use aurastitch_core::types::StraightenConstraint;
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_renderable_project(dir.path());
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });
    project.straighten_constraints = Some(vec![StraightenConstraint::HorizontalLine {
        image_idx: 0,
        point_a: [2.0, 5.0],
        point_b: [28.0, 5.0],
    }]);
    project.editor.global_pitch_deg = 8.0;
    project.editor.global_roll_deg = -3.0;
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let final_artifacts = pipeline
        .compute_final_artifacts(
            &dir.path().join("project.json"),
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .unwrap();
    assert_eq!(final_artifacts.project.editor.global_pitch_deg, 8.0);
    assert_eq!(final_artifacts.project.editor.global_roll_deg, -3.0);
}

/// Flag on with constraints: the fresh solve's poses are leveled — the
/// constraint bearings land on the horizon plane — while the flag-off
/// solve leaves them as solved.
#[test]
fn level_second_pass_levels_fresh_solve() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();
    let (w, h) = obs.image_sizes[0];

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (base, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    let focal = base.cameras[0].focal_length_px;
    // A "horizontal line" through two world points ABOVE the horizon
    // (y = 0.25), observed through the base-solved pose of image 0: the
    // constraint demands those bearings end up level.
    let r0 = base.cameras[0].rotation;
    let world_pts: [[f64; 3]; 2] = [[0.30, 0.25, 1.0], [-0.20, 0.25, 1.1]];
    let pixels: Vec<[f64; 2]> = world_pts
        .iter()
        .map(|p| {
            let b_cam = rot_vec_transposed(&r0, p);
            pinhole_pixel(w, h, focal, b_cam)
        })
        .collect();

    // Flag off: the bearings keep their tilt.
    let y_off = rot_vec(
        &r0,
        &pinhole_bearing(w, h, focal, pixels[0][0], pixels[0][1]),
    )[1];
    assert!(
        y_off.abs() > 1e-3,
        "base solve must be tilted relative to the constraint, y={y_off}"
    );

    let mut leveled_project = project.clone();
    leveled_project.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: pixels[0],
            point_b: pixels[1],
        },
    ]);
    leveled_project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });

    let dir2 = tempfile::tempdir().unwrap();
    let mut pipeline2 = Pipeline::new(dir2.path().join("cache"));
    let mut stats2 = PipelineRunStats::default();
    let (ba, _) = pipeline2
        .compute_bundle_adjust_with_project_solution(
            &leveled_project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats2,
        )
        .unwrap();

    assert!(
        !ba.warnings
            .iter()
            .any(|warn| warn.contains("level_second_pass")),
        "leveled solve must not warn, got {:?}",
        ba.warnings
    );
    for px in &pixels {
        let b = pinhole_bearing(w, h, ba.cameras[0].focal_length_px, px[0], px[1]);
        let y = rot_vec(&ba.cameras[0].rotation, &b)[1];
        assert!(
            y.abs() < 1e-6,
            "constraint bearing must be level after the second pass, y={y}"
        );
    }
}

/// Flag on with degenerate constraints: the pass skips with a warning
/// instead of guessing a horizon.
#[test]
fn level_second_pass_warns_on_insufficient_constraints() {
    let mut project = two_image_project_with_cps();
    project.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: [10.0, 10.0],
            point_b: [10.0, 10.0],
        },
    ]);
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (ba, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    assert!(
        ba.warnings
            .iter()
            .any(|w| w.contains("level_second_pass") && w.contains("could not determine")),
        "expected the insufficient-constraints warning, got {:?}",
        ba.warnings
    );
}

/// CLI alignment-persist helper, flag off: the cameras come back
/// untouched with no warnings (the byte-identical default path).
#[test]
fn level_second_pass_alignment_helper_flag_off_is_identity() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();
    let cameras = obs.initial_cameras.clone();

    let (out, warnings) =
        apply_level_second_pass_to_alignment(&project, obs.image_sizes.clone(), cameras.clone())
            .unwrap();
    assert!(warnings.is_empty());
    assert_eq!(out.len(), cameras.len());
    for (a, b) in out.iter().zip(cameras.iter()) {
        assert_eq!(a.rotation, b.rotation);
        assert_eq!(a.focal_length_px.to_bits(), b.focal_length_px.to_bits());
        assert_eq!(a.translation, b.translation);
    }
}

/// CLI alignment-persist helper, flag on without constraints: the same
/// no-constraints warning as the pipeline stage, poses left as solved.
#[test]
fn level_second_pass_alignment_helper_warns_without_constraints() {
    let mut project = two_image_project_with_cps();
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });
    let obs = minimal_two_image_obs();
    let cameras = obs.initial_cameras.clone();

    let (out, warnings) =
        apply_level_second_pass_to_alignment(&project, obs.image_sizes.clone(), cameras).unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("level_second_pass") && w.contains("no horizontal/vertical")),
        "expected the no-constraints warning, got {warnings:?}"
    );
    assert!(out
        .iter()
        .all(|c| c.rotation == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
}

/// CLI alignment-persist helper parity with the pipeline stage's
/// pose-preservation inputs: template-carried per-image optimize
/// exclusions fold into `fixed_images`, so an excluded image 0
/// forms a keep-existing prefix and the pass skips with the same
/// translation-workflow warning instead of rotating a held pose.
#[test]
fn level_second_pass_alignment_helper_skips_on_excluded_image_prefix() {
    let mut project = two_image_project_with_cps();
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        excluded_images: Some(vec![0]),
        ..Default::default()
    });
    project.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: [10.0, 10.0],
            point_b: [40.0, 10.0],
        },
    ]);
    let obs = minimal_two_image_obs();
    let cameras = obs.initial_cameras.clone();

    let (out, warnings) =
        apply_level_second_pass_to_alignment(&project, obs.image_sizes.clone(), cameras).unwrap();
    assert!(
        warnings.iter().any(|w| {
            w.contains("level_second_pass") && w.contains("holds the poses intentionally")
        }),
        "expected the keep-existing skip warning, got {warnings:?}"
    );
    assert!(out
        .iter()
        .all(|c| c.rotation == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
}

/// CLI alignment-persist helper, flag on with constraints built against
/// the solved poses: the returned cameras are the leveled ones (the
/// persisted-solution contract of the `align` oneshot path).
#[test]
fn level_second_pass_alignment_helper_levels_solved_cameras() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();
    let (w, h) = obs.image_sizes[0];

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let base = pipeline
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    // A horizontal line through two world points ABOVE the horizon
    // (y = 0.25) and a vertical line spanning up, both observed through
    // the base-solved pose of image 0 (same fixture shape as
    // `level_second_pass_levels_fresh_solve`). Pixels are projected with
    // the SOLVED focal — the helper hands the solved cameras to the stage
    // as the bearing inputs, so reconstruction must round-trip through
    // the same focal.
    let focal = base.cameras[0].focal_length_px;
    let r0 = base.cameras[0].rotation;
    let world_h: [[f64; 3]; 2] = [[0.30, 0.25, 1.0], [-0.20, 0.25, 1.1]];
    let world_v: [[f64; 3]; 2] = [[0.20, -0.50, 1.0], [0.20, 0.50, 1.0]];
    let project_pixel = |p: &[f64; 3]| {
        let b_cam = rot_vec_transposed(&r0, p);
        pinhole_pixel(w, h, focal, b_cam)
    };
    let h_pixels = [project_pixel(&world_h[0]), project_pixel(&world_h[1])];
    let v_pixels = [project_pixel(&world_v[0]), project_pixel(&world_v[1])];

    let mut leveled = project.clone();
    leveled.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: h_pixels[0],
            point_b: h_pixels[1],
        },
        aurastitch_core::types::StraightenConstraint::VerticalLine {
            image_idx: 0,
            point_a: v_pixels[0],
            point_b: v_pixels[1],
        },
    ]);
    leveled.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });

    let (out, warnings) = apply_level_second_pass_to_alignment(
        &leveled,
        obs.image_sizes.clone(),
        base.cameras.clone(),
    )
    .unwrap();
    assert!(
        warnings.is_empty(),
        "a determined horizon must level silently, got {warnings:?}"
    );
    assert_ne!(out[0].rotation, base.cameras[0].rotation);
    for px in &h_pixels {
        let b = pinhole_bearing(w, h, focal, px[0], px[1]);
        let y = rot_vec(&out[0].rotation, &b)[1];
        assert!(
            y.abs() < 1e-6,
            "constraint bearing must be level after the pass, y={y}"
        );
    }
}

/// The persisted solution is ignored once the control points change: the
/// solver re-runs instead of echoing the stored sentinel.
#[test]
fn project_camera_solution_ignored_when_control_points_change() {
    let mut project = two_image_project_with_cps();
    let cameras = vec![
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        },
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        },
    ];
    let solution =
        aurastitch_project::build_camera_solution(&project, &cameras, "test:solver", 4.2).unwrap();
    project.camera_solution = Some(solution);

    // Tamper with a control point AFTER the solution was built: the
    // inputs hash no longer matches, so the solver must run.
    if let Some(aurastitch_core::control_points::ControlPoints::V1(v1)) =
        project.control_points.as_mut()
    {
        v1.points[0].point_i[0] += 25.0;
    }

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (result, _placement) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("re-solve on valid two-point track must succeed");

    assert_ne!(
        result.mean_reprojection_error, 4.2,
        "sentinel must not be echoed after CP tampering"
    );
    assert!(
        result.iterations > 0,
        "a real solve (not the passthrough) must have run"
    );
}

// ---
// One-shot rig-prior short-circuit of the in-pipeline auto-align.
//
// Dual-fisheye `align` persists ZERO control points (ring CPs are
// corroboration only, ADR-0032), so oneshot export/preview always enters
// the empty-tracks branch of `compute_observations_graph`. With a fresh
// persisted rig solution the auto-align there was pure waste: a
// degenerate match of the self-similar split-eye texture (hundreds of
// false CPs, wildly swept focal) whose CPs then poisoned the optimizer
// report ("invalid lens-bearing" WARN).

/// Deterministic overlapping textured pair the in-pipeline auto-align
/// demonstrably solves (same construction as the planar auto-match
/// fixture). The no-solution guard test below proves auto-align runs on
/// this pair, which makes the skip assertion in the short-circuit test
/// non-vacuous.
fn overlapping_textured_pair() -> Vec<image::DynamicImage> {
    let base = image::GrayImage::from_fn(220, 180, |x, y| {
        let v = x.wrapping_mul(31) ^ y.wrapping_mul(17) ^ (x * y % 251);
        image::Luma([(v % 256) as u8])
    });
    vec![
        image::DynamicImage::ImageLuma8(
            image::imageops::crop_imm(&base, 0, 0, 160, 130).to_image(),
        ),
        image::DynamicImage::ImageLuma8(
            image::imageops::crop_imm(&base, 40, 30, 160, 130).to_image(),
        ),
    ]
}

/// Front eye at yaw 0, back eye at yaw 180 — the canonical one-shot rig
/// geometry (ADR-0032) — both carrying the circular equidistant fisheye
/// lens every rig-solve pose carries.
fn oneshot_rig_poses(width: u32, height: u32) -> Vec<aurastitch_core::types::CameraPose> {
    use aurastitch_core::lens::{FisheyeCircleParams, LensModelKind, LensParams};
    use aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg;
    let eye_lens = LensParams::from_fisheye_circle(width, height, FisheyeCircleParams::default());
    assert_eq!(eye_lens.kind, LensModelKind::FisheyeEquidistant);
    let make_pose = |yaw_deg: f64| {
        let r = rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, 0.0, 0.0);
        aurastitch_core::types::CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: eye_lens.fx,
            lens: Some(eye_lens),
            ca: None,
            translation: None,
        }
    };
    vec![make_pose(0.0), make_pose(180.0)]
}

/// A fresh persisted oneshot_rig_prior solution skips the in-pipeline
/// auto-align entirely: zero tracks, and the observation graph's initial
/// cameras stay the persisted rig poses (fisheye lens, back eye at yaw
/// 180) instead of the auto-solve's pinhole output.
#[test]
fn oneshot_rig_prior_solution_skips_in_pipeline_auto_align() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project(dir.path());
    let images = overlapping_textured_pair();
    let solution = aurastitch_project::build_camera_solution(
        &project,
        &oneshot_rig_poses(images[0].width(), images[0].height()),
        "align:oneshot_rig_prior",
        0.0,
    )
    .expect("solution must build for matching counts");
    let mut project = project;
    project.camera_solution = Some(solution);

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let graph = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .unwrap();

    assert!(
        graph.tracks.is_empty(),
        "fresh oneshot_rig_prior solution must skip the in-pipeline auto-align"
    );
    // The seeded persisted poses survive untouched.
    assert_eq!(graph.initial_cameras.len(), 2);
    let back = &graph.initial_cameras[1];
    assert!(
        (back.rotation[0][0] + 1.0).abs() < 1e-9
            && (back.rotation[1][1] - 1.0).abs() < 1e-9
            && (back.rotation[2][2] + 1.0).abs() < 1e-9,
        "back eye must stay at the rig prior's yaw-180 pose, got {:?}",
        back.rotation
    );
    let lens = back.lens.as_ref().expect("rig pose keeps its lens");
    assert_eq!(
        lens.kind,
        aurastitch_core::lens::LensModelKind::FisheyeEquidistant
    );
}

#[test]
fn render_saved_camera_fast_path_requires_reusable_solution() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project(dir.path());
    let images = overlapping_textured_pair();
    let pose = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 128.0,
        lens: None,
        ca: None,
        translation: None,
    };
    project.camera_solution = Some(
        aurastitch_project::build_camera_solution(
            &project,
            &[pose.clone(), pose],
            "align:preview",
            0.5,
        )
        .unwrap(),
    );
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let diagnostic = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !diagnostic.observations.is_empty(),
        "default renders retain track diagnostics"
    );
    pipeline.set_omit_generated_render_tracks(true);
    let fast = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(fast.observations.is_empty());
    assert!(project_camera_solution_result(&project, &fast).is_some());
    pipeline.set_omit_generated_render_tracks(false);
    let result: anyhow::Result<()> = pipeline.with_omitted_generated_render_tracks(|pipe| {
        let scoped = pipe.compute_render_observations_schema(&project, &images, &mut stats)?;
        assert!(scoped.observations.is_empty());
        anyhow::bail!("simulated render failure")
    });
    assert!(result.is_err());
    let after_error = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !after_error.observations.is_empty(),
        "failed scoped render must restore diagnostics"
    );
    let full = pipeline
        .compute_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !full.observations.is_empty(),
        "alignment artifacts retain auto-generated tracks"
    );

    project.camera_solution.as_mut().unwrap().inputs_hash = "stale".into();
    let stale = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !stale.observations.is_empty(),
        "stale solutions must regenerate tracks"
    );
    assert!(project_camera_solution_result(&project, &stale).is_none());
}

/// Guard for the align-from-scratch path: with NO persisted solution the
/// in-pipeline auto-align still runs on the same fixture (non-empty
/// tracks), exactly as before the short-circuit existed. This test also
/// proves the fixture above is auto-alignable, so the skip assertion in
/// `oneshot_rig_prior_solution_skips_in_pipeline_auto_align` is real.
#[test]
fn in_pipeline_auto_align_still_runs_without_persisted_solution() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project(dir.path());
    let images = overlapping_textured_pair();

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let graph = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .unwrap();

    assert!(
        !graph.tracks.is_empty(),
        "auto-align must still fire when no persisted solution exists"
    );
}

/// The short-circuit is strictly narrower than the BA-stage reuse check:
/// every veto condition of `project_camera_solution_result` (plus the
/// optimize mutations that feed it) forces the auto-align fallback back
/// on, and only the fresh, fully-covered, fisheye-lensed rig solution
/// passes.
#[test]
fn oneshot_rig_prior_short_circuit_respects_every_reuse_veto() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project(dir.path());
    let images = overlapping_textured_pair();
    let solution = aurastitch_project::build_camera_solution(
        &project,
        &oneshot_rig_poses(images[0].width(), images[0].height()),
        "align:oneshot_rig_prior",
        0.0,
    )
    .unwrap();
    assert!(
        persisted_oneshot_rig_prior_reused(&with_solution(&project, solution.clone())),
        "fresh full-coverage fisheye rig solution must short-circuit"
    );

    // Non-oneshot provenance is out of scope by contract.
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution.clone();
            s.solver = "align:akaze".to_string();
            s
        }
    )));
    // v1 (y-down frame) solutions are stale by definition.
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution.clone();
            s.version = 1;
            s
        }
    )));
    // Stale inputs hash (image content changed since the solve).
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution.clone();
            s.inputs_hash = "stale".to_string();
            s
        }
    )));
    // Pose coverage lost (image added after the solve).
    let mut added = project.clone();
    added.images.push(project.images[0].clone());
    added.images[2].id = 2;
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &added,
        solution.clone()
    )));
    // Explicit re-solve workflows veto at BA.
    for self_calib in ["focal", "focal+dist", "full"] {
        let mut p = project.clone();
        let mut opt = p.optimize.clone().unwrap_or_default();
        opt.self_calib = self_calib.to_string();
        p.optimize = Some(opt);
        assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
            &p,
            solution.clone()
        )));
    }
    // Fixed images (keep-existing) veto at BA.
    let vetoed_via_fixed = |mut opt: aurastitch_project::ProjectOptimizeV1| {
        let mut p = project.clone();
        opt.self_calib = "off".to_string();
        p.optimize = Some(opt);
        assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
            &p,
            solution.clone()
        )));
    };
    let mut opt = project.optimize.clone().unwrap_or_default();
    opt.fixed_images = vec![0];
    vetoed_via_fixed(opt);
    // Excluded images fold into fixed_images at obs build.
    let mut opt = project.optimize.clone().unwrap_or_default();
    opt.excluded_images = Some(vec![1]);
    vetoed_via_fixed(opt);
    // Translation-requiring workflows veto at BA.
    let mut p = project.clone();
    p.images[0].viewpoint_correction = true;
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &p,
        solution.clone()
    )));
    let mut p = project.clone();
    p.rig = Some(aurastitch_project::ProjectRigV1 {
        version: 1,
        name: "test-rig".to_string(),
        slots: Vec::new(),
        instances: Vec::new(),
    });
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &p,
        solution.clone()
    )));
    let mut p = project.clone();
    p.stereo = Some(aurastitch_project::StereoSettingsV1 {
        enabled: true,
        ..Default::default()
    });
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &p,
        solution.clone()
    )));
    // Pinhole poses can never come from a rig solve: refuse.
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution;
            for pose in s.poses.values_mut() {
                pose.lens = None;
            }
            s
        }
    )));
}

fn with_solution(
    project: &aurastitch_project::AuraProjectV1,
    solution: aurastitch_core::observations::schema::ProjectCameraSolutionV1,
) -> aurastitch_project::AuraProjectV1 {
    let mut p = project.clone();
    p.camera_solution = Some(solution);
    p
}

/// `excluded_images` joins the BA fixed set; unset
/// keeps the fixed set untouched (no behavior change).
#[test]
fn excluded_images_merge_into_fixed_images_only_when_set() {
    let mut optimize = aurastitch_project::ProjectOptimizeV1::default();
    assert!(optimize.fixed_images.is_empty());
    assert_eq!(optimize.excluded_images, None);
    apply_excluded_images_to_optimize(&mut optimize);
    assert!(
        optimize.fixed_images.is_empty(),
        "unset exclusions must not touch the fixed set"
    );

    optimize.excluded_images = Some(vec![2, 5]);
    apply_excluded_images_to_optimize(&mut optimize);
    assert_eq!(optimize.fixed_images, vec![2, 5]);

    // An explicit anchor plus exclusions compose (both hold poses fixed).
    let mut with_anchor = aurastitch_project::ProjectOptimizeV1 {
        fixed_images: vec![0],
        excluded_images: Some(vec![3]),
        ..aurastitch_project::ProjectOptimizeV1::default()
    };
    apply_excluded_images_to_optimize(&mut with_anchor);
    assert_eq!(with_anchor.fixed_images, vec![0, 3]);
}

/// Metadata-seeded leveling: a fresh solve for a project whose images all
/// carry roll/pitch capture-pose priors is gravity-leveled, and the
/// placement provenance records the applied plan. Without priors the
/// solve (and placement) is exactly the historical one.
#[test]
fn metadata_auto_levels_fresh_solves_and_records_provenance() {
    let mut project = two_image_project_with_cps();
    let pose = |roll_deg: f64| aurastitch_core::exif::CapturePoseSummary {
        yaw_deg: Some(0.0),
        pitch_deg: Some(0.0),
        roll_deg: Some(roll_deg),
        confidence: 0.95,
        source_kind: aurastitch_core::exif::CapturePoseSourceKind::Drone,
        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
    };
    for img in project.images.iter_mut() {
        let summary = aurastitch_core::exif::ExifSummary {
            capture_pose: Some(pose(10.0)),
            ..Default::default()
        };
        img.exif = Some(summary.clone());
        img.source_metadata = Some(summary);
    }
    aurastitch_project::refresh_project_metadata_placement(&mut project, None, true);
    assert_eq!(project.metadata_placement.images.len(), 2);

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (leveled, placement) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("fresh solve with priors must succeed");
    let placement = placement.expect("placement provenance must be recorded");
    assert!(
        placement.auto_level_applied,
        "roll priors on every image must level the solve"
    );
    assert!(
        (placement.auto_level_mean_tilt_before_deg - 10.0).abs() < 0.5,
        "the solved world is tilted by the roll of its first image, got {}",
        placement.auto_level_mean_tilt_before_deg
    );

    // The same solve with auto-level disabled keeps the raw solve poses.
    let mut unleveled_project = project.clone();
    unleveled_project.metadata_placement.auto_level = false;
    let dir2 = tempfile::tempdir().unwrap();
    let mut pipeline2 = Pipeline::new(dir2.path().join("cache"));
    let mut stats2 = PipelineRunStats::default();
    let (raw, placement_off) = pipeline2
        .compute_bundle_adjust_with_project_solution(
            &unleveled_project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats2,
        )
        .expect("fresh solve without leveling must succeed");
    let placement_off = placement_off.expect("priors are still recorded when leveling is disabled");
    assert!(!placement_off.auto_level_applied);

    // Leveled poses are the raw solve pre-multiplied by one shared world
    // rotation (relative geometry invariant).
    fn mul3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
        let mut out = [[0.0f64; 3]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        out
    }
    fn transpose3(a: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
        [
            [a[0][0], a[1][0], a[2][0]],
            [a[0][1], a[1][1], a[2][1]],
            [a[0][2], a[1][2], a[2][2]],
        ]
    }
    fn mat_diff(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
        let mut sum = 0.0f64;
        for i in 0..3 {
            for j in 0..3 {
                sum += (a[i][j] - b[i][j]) * (a[i][j] - b[i][j]);
            }
        }
        sum.sqrt()
    }
    let relative = |cams: &[aurastitch_core::types::CameraPose]| {
        mul3(&transpose3(&cams[0].rotation), &cams[1].rotation)
    };
    assert!(
        mat_diff(&relative(&leveled.cameras), &relative(&raw.cameras)) < 1e-9,
        "leveling must not change relative camera geometry"
    );
    assert!(
        mat_diff(&leveled.cameras[0].rotation, &raw.cameras[0].rotation) > 1e-6,
        "leveling must actually move the poses for a tilted prior set"
    );
    // The solve holds the first image at the identity although it was rolled
    // by 10 degrees; level, it has that roll, not the opposite one. (The four
    // points turn the second image a little against the first although both
    // report the same roll, so the two only agree to a fraction of a degree.)
    let (s, c) = 10.0f64.to_radians().sin_cos();
    let rolled = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
    assert!(
        mat_diff(&leveled.cameras[0].rotation, &rolled) < 0.02,
        "{:?}",
        leveled.cameras[0].rotation
    );

    // A metadata-free project records no placement at all and solves
    // byte-identically to the historical path (same poses as the
    // auto-level-disabled run above).
    let mut bare = two_image_project_with_cps();
    bare.metadata_placement.auto_level = false;
    let dir3 = tempfile::tempdir().unwrap();
    let mut pipeline3 = Pipeline::new(dir3.path().join("cache"));
    let mut stats3 = PipelineRunStats::default();
    let (historical, placement_none) = pipeline3
        .compute_bundle_adjust_with_project_solution(
            &bare,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats3,
        )
        .expect("fresh solve without metadata must succeed");
    assert!(placement_none.is_none());
    assert_eq!(
        serde_json::to_string(&historical.cameras).unwrap(),
        serde_json::to_string(&raw.cameras).unwrap(),
        "metadata-free solves must stay byte-identical"
    );
}

/// On a mixed-focal capture (two lens groups at
/// 800px and 550px true focal, both initialized at a 650px compromise),
/// `optimize.self_calib = "focal"` must beat the single-global-focal V1
/// sweep by a meaningful margin and move each group's focal toward its
/// ground truth.
#[test]
fn self_calib_focal_beats_global_sweep_on_mixed_focal_groups() {
    use aurastitch_core::lens::{LensGroup, LensParams};
    use aurastitch_core::observations::schema::ObservationV1;

    // Six images in two interleaved lens groups; yaw-only ground truth.
    // The mismatch is deliberately moderate so the V1 sweep stays under
    // the 5px opportunistic auto-trigger: this isolates the EXPLICIT
    // `self_calib = "focal"` request (the project-facing semantic that
    // was dormant — see the gate fix in solve_observations_tracks_v2).
    let true_fx = [750.0f64, 560.0f64];
    let group_of = [0usize, 1, 0, 1, 0, 1];
    let yaw_deg = [0.0, 12.0, 24.0, 36.0, 48.0, 60.0];
    let (w, h) = (800.0f64, 600.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);

    let rot_y = |deg: f64| {
        let t = deg.to_radians();
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();

    // Shared world bearings on a grid of image-0 directions.
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..14 {
        for px in 1..18 {
            let bx = ((px as f64 / 17.0) * (w - 1.0) - cx) / true_fx[0];
            let by = ((py as f64 / 13.0) * (h - 1.0) - cy) / true_fx[0];
            let d0 = [bx, by, 1.0];
            let n = (d0[0] * d0[0] + d0[1] * d0[1] + d0[2] * d0[2]).sqrt();
            let d: Vec<f64> = d0.iter().map(|v| v / n).collect();
            let mut any = false;
            for (i, r) in gt.iter().enumerate() {
                let fx = true_fx[group_of[i]];
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + fx * (b[0] / b[2]);
                let y = cy + fx * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                });
                any = true;
            }
            if any {
                point_idx += 1;
            }
        }
    }
    assert!(point_idx >= 40, "tracks too sparse: {point_idx}");

    // Both lens groups initialized at the same 650px compromise; the
    // self-calibration must walk each group toward its true focal.
    let init_fx = 650.0;
    let mk_params = || LensParams {
        fx: init_fx,
        fy: init_fx,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
    };
    let mk_group = |id: &str| LensGroup {
        id: id.to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: mk_params(),
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    let lens_groups = vec![mk_group("lg0"), mk_group("lg1")];
    let image_lens_group_ids: Vec<String> = group_of.iter().map(|g| format!("lg{g}")).collect();
    let initial_cameras = group_of
        .iter()
        .map(|&g| aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: init_fx,
            lens: Some(lens_groups[g].params),
            ca: None,
            translation: None,
        })
        .collect();

    let mut obs = aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w as u32, h as u32); 6],
        initial_cameras,
        lens_groups,
        image_lens_group_ids,
        // Project defaults: ProjectOptimizeV1.optimize_lens=false maps
        // straight through, so a plain project does NOT optimize lens
        // groups unless self_calib is requested (or the flag is set).
        optimize: aurastitch_core::observations::schema::OptimizeV1 {
            optimize_lens: false,
            ..Default::default()
        },
        viewpoint_images: Vec::new(),
        rig: None,
    };

    let run = |obs: &aurastitch_core::observations::schema::ObservationsV2| {
        let dir = tempfile::tempdir().unwrap();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        let out = pipeline.compute_bundle_adjust(
            obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        );
        out.expect("mixed-focal BA must converge")
    };

    // Baseline: single-global-focal V1 sweep (self_calib off).
    let v1 = run(&obs);
    let v1_fx: Vec<f64> = v1
        .cameras
        .iter()
        .map(|c| c.lens.as_ref().map(|l| l.fx).unwrap_or(c.focal_length_px))
        .collect();
    println!(
        "self_calib=off:      mean error {:.4}px, iterations {}, fx={:?}",
        v1.mean_reprojection_error, v1.iterations, v1_fx
    );

    // Experiment: per-group focal self-calibration via the seeded V2.
    obs.optimize.self_calib = "focal".to_string();
    let v2 = run(&obs);
    let v2_fx: Vec<f64> = v2
        .cameras
        .iter()
        .map(|c| c.lens.as_ref().map(|l| l.fx).unwrap_or(c.focal_length_px))
        .collect();
    println!(
        "self_calib=focal:    mean error {:.4}px, iterations {}, fx={:?}",
        v2.mean_reprojection_error, v2.iterations, v2_fx
    );

    // Self-calibration must not hurt, and must land per-group focals
    // near their truths. Note: with a >5px sweep the pipeline's
    // opportunistic refine auto-triggers even without the explicit
    // request, so both runs converge here; the pure gate-level contract
    // (self_calib alone opens the descent when optimize_lens=false) is
    // pinned by ba/tests.rs's
    // solve_tracks_v2_self_calib_focal_optimizes_group_focal_alone.
    assert!(
        v2.mean_reprojection_error <= v1.mean_reprojection_error,
        "self-calibration must not degrade the mixed-focal solve: {:.4} vs {:.4}",
        v2.mean_reprojection_error,
        v1.mean_reprojection_error
    );
    for (g, cam) in v2.cameras.iter().enumerate() {
        let fx = cam
            .lens
            .as_ref()
            .map(|l| l.fx)
            .unwrap_or(cam.focal_length_px);
        let truth = true_fx[group_of[g]];
        assert!(
            (fx - truth).abs() < 65.0,
            "group {} focal {:.1}px too far from truth {:.1}px (coarse +-25% descent grid)",
            group_of[g],
            fx,
            truth
        );
    }
    assert!(
        v2.mean_reprojection_error < 3.0,
        "mixed-focal self-calibrated error too high: {:.3}px",
        v2.mean_reprojection_error
    );
}

/// Pinned images hold their poses and the others follow in their frame, on
/// both routes that solve from scratch: locked focals, and the seeds of the
/// V2 solver.
#[test]
fn solves_from_scratch_follow_the_pinned_images() {
    use aurastitch_core::euler::rotation_matrix_from_yaw_pitch_roll_deg as ypr;

    let lens = aurastitch_core::lens::LensParams::from_image_size_default(1000, 800);
    let truth = [
        ypr(20.0, -8.0, 5.0),
        ypr(40.0, -6.0, 3.0),
        ypr(58.0, -9.0, 4.0),
    ];
    let mut obs = minimal_two_image_obs();
    let template = obs.observations[0].clone();
    obs.observations.clear();
    for (track, (yaw, pitch)) in (0..70)
        .step_by(4)
        .flat_map(|yaw| [-14.0, -6.0, 2.0].map(|pitch| (f64::from(yaw), pitch)))
        .enumerate()
    {
        let world = ypr(yaw, pitch, 0.0).map(|row| row[2]);
        for (image, r) in truth.iter().enumerate() {
            let b: [f64; 3] = std::array::from_fn(|i| (0..3).map(|k| r[k][i] * world[k]).sum());
            let (x, y) = (
                lens.cx + lens.fx * b[0] / b[2],
                lens.cy - lens.fy * b[1] / b[2],
            );
            if b[2] > 0.0 && (0.0..1000.0).contains(&x) && (0.0..800.0).contains(&y) {
                let mut o = template.clone();
                (o.image_idx, o.point_idx, o.x_px, o.y_px) = (image as u32, track as u32, x, y);
                obs.observations.push(o);
            }
        }
    }
    let mut camera = obs.initial_cameras[0].clone();
    (camera.focal_length_px, camera.lens) = (lens.fx, Some(lens));
    obs.initial_cameras = vec![camera; 3];
    for (camera, r) in obs.initial_cameras.iter_mut().zip(&truth).take(2) {
        camera.rotation = *r;
    }
    obs.image_sizes = vec![(1000, 800); 3];
    obs.image_lens_group_ids = vec!["a".to_string(); 3];
    obs.lens_groups = vec![aurastitch_core::lens::LensGroup {
        id: "a".to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: lens,
        locks: aurastitch_core::lens::LensLocks {
            fx: true,
            fy: true,
            ..Default::default()
        },
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    }];
    obs.optimize.fixed_images = vec![0, 1];

    let dir = tempfile::tempdir().unwrap();
    let locked = Pipeline::new(dir.path().join("cache"))
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut PipelineRunStats::default(),
        )
        .unwrap();
    let seeded = seed_rotations_from_kabsch(&obs).unwrap();
    for (route, cameras) in [
        ("locked focals", &locked.cameras),
        ("V2 seeds", &seeded.initial_cameras),
    ] {
        for (image, r) in truth.iter().enumerate() {
            let got = &cameras[image].rotation;
            let off = (0..9).map(|k| (got[k / 3][k % 3] - r[k / 3][k % 3]).abs());
            assert!(
                off.fold(0.0, f64::max) < 1e-4,
                "{route}: image {image} left the pinned images' frame: {got:?}"
            );
        }
    }
}

/// "Keep existing": images appended to a refined prefix take over its
/// distortion when they share lens group and size, and only then.
#[test]
fn appended_images_inherit_the_fixed_prefix_distortion() {
    use aurastitch_core::lens::LensParams;

    let mut obs = minimal_two_image_obs();
    let mut camera = obs.initial_cameras[0].clone();
    camera.lens = Some(LensParams::from_image_size_default(64, 48));
    let refined = {
        let mut c = camera.clone();
        let lens = c.lens.as_mut().unwrap();
        (lens.k1, lens.k2) = (-0.08, 0.02);
        c
    };
    let mut authored = camera.clone();
    authored.lens.as_mut().unwrap().k1 = 0.5;
    obs.initial_cameras = vec![
        refined.clone(),
        refined,
        camera.clone(), // same lens
        camera.clone(), // another lens group
        camera,         // same group, another size
        authored,       // authored distortion
    ];
    obs.image_sizes = vec![(64, 48); 6];
    obs.image_sizes[4] = (48, 64);
    obs.image_lens_group_ids = ["a", "a", "a", "b", "a", "a"].map(String::from).to_vec();
    crate::alignment_stage::inherit_prefix_distortion(&mut obs, 2);
    let k = |i: usize| {
        let lens = obs.initial_cameras[i].lens.unwrap();
        (lens.k1, lens.k2)
    };
    assert_eq!(k(2), (-0.08, 0.02));
    assert_eq!(k(3), (0.0, 0.0));
    assert_eq!(k(4), (0.0, 0.0));
    assert_eq!(k(5), (0.5, 0.0));
}

#[test]
fn rotation_only_ba_keeps_calibrated_focal_axes() {
    use aurastitch_core::lens::{LensGroup, LensLocks, LensModelKind, LensParams};

    let mut obs = minimal_two_image_obs();
    let mut project = two_image_project_with_cps();
    for (idx, camera) in obs.initial_cameras.iter_mut().enumerate() {
        let mut lens = LensParams::from_image_size_default(64, 48);
        lens.fx = 62.0 + 7.0 * idx as f64;
        lens.fy = lens.fx + 4.0;
        lens.k1 = -0.08;
        camera.focal_length_px = lens.fx;
        camera.lens = Some(lens);
        let id = format!("calibrated-{idx}");
        obs.image_lens_group_ids.push(id.clone());
        project.images[idx].lens_group_id = Some(id.clone());
        obs.lens_groups.push(LensGroup {
            id,
            kind: LensModelKind::PinholeRadtan,
            params: lens,
            locks: LensLocks {
                fx: true,
                fy: true,
                ..Default::default()
            },
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        });
    }
    project.lens_groups = obs.lens_groups.clone();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let result = pipeline
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut PipelineRunStats::default(),
        )
        .unwrap();
    for (solved, seeded) in result.cameras.iter().zip(&obs.initial_cameras) {
        assert_eq!(solved.lens, seeded.lens);
        assert_eq!(solved.focal_length_px, seeded.focal_length_px);
    }
    project.camera_solution =
        aurastitch_project::build_camera_solution(&project, &result.cameras, "fixture", 1.0);
    assert!(project_camera_solution_result(&project, &obs).is_some());
    let mut bad_lens = result.cameras[0].lens.unwrap();
    bad_lens.fy = bad_lens.fx;
    project
        .camera_solution
        .as_mut()
        .unwrap()
        .poses
        .get_mut(&0)
        .unwrap()
        .lens = Some(bad_lens);
    assert!(project_camera_solution_result(&project, &obs).is_none());
}

/// The persisted-solution reuse gate must reject a solution whose poses
/// were solved under a DIFFERENT input lens model than the project's lens
/// groups specify (the standalone `align` solve is pinhole+radtan-only;
/// its poses carry `lens: None`). Pinhole projects keep the legacy reuse
/// (poses without lens are fine when every group is PinholeRadtan), and a
/// fisheye-project solution with fisheye poses still reuses.
#[test]
fn camera_solution_reuse_rejects_lens_model_mismatch() {
    use aurastitch_core::lens::{FisheyeCircleParams, LensGroup, LensModelKind, LensParams};
    use aurastitch_core::observations::schema::ProjectCameraSolutionV1;

    let mk_image = |id: u32| aurastitch_project::ProjectImageV1 {
        id,
        image: aurastitch_project::ImageRef {
            path: PathBuf::from(format!("{id}.png")),
            content_hash: None,
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: None,
        source_metadata: None,
        camera_metadata_override: None,
        lens_group_id: Some("lg0".to_string()),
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
    };
    let fisheye_group = || LensGroup {
        id: "lg0".to_string(),
        kind: LensModelKind::FisheyeEquidistant,
        params: LensParams::from_fisheye_circle(
            640,
            480,
            FisheyeCircleParams {
                format: aurastitch_core::lens::FisheyeFormat::Circular,
                fov_deg: 180.0,
                fisheye_factor: 0.0,
            },
        ),
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    let pose_no_lens = || aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 800.0,
        lens: None,
        ca: None,
        translation: None,
    };
    let obs = |group: LensGroup| {
        let camera = pose_no_lens();
        aurastitch_core::observations::schema::ObservationsV2 {
            version: 2,
            observations: Vec::new(),
            image_sizes: vec![(640, 480), (640, 480)],
            initial_cameras: vec![camera.clone(), camera],
            lens_groups: vec![group],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: Default::default(),
            viewpoint_images: Vec::new(),
            rig: None,
        }
    };

    let mut project = aurastitch_project::fixture_project(vec![mk_image(0), mk_image(1)]);
    project.lens_groups = vec![fisheye_group()];
    let mut solution = ProjectCameraSolutionV1 {
        version: 2,
        poses: std::collections::BTreeMap::from([(0, pose_no_lens()), (1, pose_no_lens())]),
        inputs_hash: String::new(),
        mean_reprojection_error_px: 0.5,
        solver: "align:orb_rust".to_string(),
        placement: None,
    };
    solution.inputs_hash = aurastitch_project::camera_solution_inputs_hash(&project);
    project.camera_solution = Some(solution);

    // Fisheye groups + pinhole-solved poses (lens: None): stale.
    let o = obs(fisheye_group());
    assert!(
        project_camera_solution_result(&project, &o).is_none(),
        "a pinhole-solved solution must not be reused for a fisheye project"
    );

    // Pinhole groups + pinhole-solved poses: the legacy reuse holds
    // (byte-identical behavior for existing projects).
    project.lens_groups[0].kind = LensModelKind::PinholeRadtan;
    project.lens_groups[0].params.kind = LensModelKind::PinholeRadtan;
    project.lens_groups[0].params.fisheye = FisheyeCircleParams::default();
    project.camera_solution.as_mut().unwrap().inputs_hash =
        aurastitch_project::camera_solution_inputs_hash(&project);
    let o = obs(project.lens_groups[0].clone());
    assert!(
        project_camera_solution_result(&project, &o).is_some(),
        "pinhole projects must keep the legacy solution reuse"
    );

    // Fisheye groups + fisheye-solved poses (a pipeline BA result): reuse.
    project.lens_groups = vec![fisheye_group()];
    let mut fisheye_pose = pose_no_lens();
    let mut fisheye_params = project.lens_groups[0].params;
    fisheye_params.kind = LensModelKind::FisheyeEquidistant;
    fisheye_pose.lens = Some(fisheye_params);
    project.camera_solution.as_mut().unwrap().poses =
        std::collections::BTreeMap::from([(0, fisheye_pose.clone()), (1, fisheye_pose)]);
    project.camera_solution.as_mut().unwrap().inputs_hash =
        aurastitch_project::camera_solution_inputs_hash(&project);
    let o = obs(fisheye_group());
    assert!(
        project_camera_solution_result(&project, &o).is_some(),
        "a model-consistent fisheye solution must still be reused"
    );
}
