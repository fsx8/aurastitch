use aurastitch_core::bundle_adjuster::{BundleAdjuster, ExternalProcessBundleAdjuster};
use aurastitch_core::observations::schema::{ObservationV1, ObservationsV2, OptimizeV1};
use aurastitch_core::types::CameraPose;

#[test]
fn external_process_bundle_adjuster_roundtrips_json() {
    let exe = std::path::PathBuf::from(env!("CARGO_BIN_EXE_aurastitch-ba-proto"));
    assert!(exe.is_file(), "missing binary at {}", exe.display());

    let ba = ExternalProcessBundleAdjuster {
        cmd: vec![exe.display().to_string()],
        // Generous: the full workspace runs suites in parallel and a loaded
        // machine once blew a 2s budget (0.2-0.7s typical).
        timeout_ms: 10_000,
    };

    let observations = ObservationsV2 {
        version: 2,
        observations: vec![
            ObservationV1 {
                image_idx: 0,
                point_idx: 0,
                x_px: 10.0,
                y_px: 10.0,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
            ObservationV1 {
                image_idx: 1,
                point_idx: 0,
                x_px: 20.0,
                y_px: 20.0,
                weight: 1.0,
                enabled: true,
                source: "manual".to_string(),
                user_id: None,
            },
        ],
        image_sizes: vec![(100, 100), (100, 100)],
        initial_cameras: vec![
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 400.0,
                lens: None,
                ca: None,
                translation: None,
            },
            CameraPose {
                rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                focal_length_px: 401.0,
                lens: None,
                ca: None,
                translation: None,
            },
        ],
        lens_groups: vec![
            aurastitch_core::lens::LensGroup {
                id: "lg0".to_string(),
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams {
                    fx: 400.0,
                    fy: 400.0,
                    cx: 49.5,
                    cy: 49.5,
                    k1: 0.0,
                    k2: 0.0,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
                },
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            },
            aurastitch_core::lens::LensGroup {
                id: "lg1".to_string(),
                kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
                params: aurastitch_core::lens::LensParams {
                    fx: 401.0,
                    fy: 401.0,
                    cx: 49.5,
                    cy: 49.5,
                    k1: 0.0,
                    k2: 0.0,
                    k3: 0.0,
                    p1: 0.0,
                    p2: 0.0,
                    ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
                },
                locks: aurastitch_core::lens::LensLocks::default(),
                priors: aurastitch_core::lens::LensPriors::default(),
                rolling_shutter: None,
                vignetting: None,
                chromatic_aberration: None,
            },
        ],
        image_lens_group_ids: vec!["lg0".to_string(), "lg1".to_string()],
        optimize: OptimizeV1 {
            optimize_poses: true,
            fixed_images: vec![],
            optimize_lens: false,
            optimize_distortion: false,
            optimize_principal_point: false,
            optimize_shift: false,
            optimize_viewpoint: false,
            viewpoint_plane_axis: "z".to_string(),
            robust_loss: "huber".to_string(),
            lens_regularization: Default::default(),
            self_calib: "off".to_string(),
            self_calib_iters: 1,
            optimize_rolling_shutter: false,
            viewpoint_modes: Default::default(),
        },
        viewpoint_images: vec![],
        rig: None,
    };

    let res = ba.optimize(&observations).unwrap();
    assert_eq!(res.version, 2);
    assert!(res.converged);
    assert!(res.iterations >= 1);
    assert_eq!(res.cameras.len(), 2);
    assert_eq!(res.lens_groups.len(), 2);
    assert_eq!(res.cameras[0].focal_length_px, 400.0);
    assert_eq!(res.cameras[1].focal_length_px, 401.0);
}
