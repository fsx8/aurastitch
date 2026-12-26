//! Per-image viewpoint modes (Reset / Keep / Optimize).
//!
//! V2-viewpoint fixtures (2 images, floor-plane tracks): default / explicit
//! Optimize solves as today, Keep freezes the seeded translation, Reset zeroes
//! it. V1 (rotation-only) ignores viewpoint entirely.

use aurastitch_core::ba::{solve_observations_tracks_v2, BaOptions};
use aurastitch_core::lens::LensParams;
use aurastitch_core::observations::schema::{
    ImageViewpointMode, ObservationV1, ObservationsV2, OptimizeV1,
};
use aurastitch_core::types::CameraPose;

struct ViewpointFixture {
    obs: ObservationsV2,
    true_t1: [f64; 3],
}

/// Two images observing a floor plane at z = 1 (plane axis z): image 0 at the
/// origin, image 1 displaced by `true_t1` with `seed_translation` as its
/// stored initial viewpoint translation.
fn viewpoint_fixture(seed_translation: Option<[f64; 3]>) -> ViewpointFixture {
    let p = LensParams::from_image_size_default(1000, 1000);
    let focal = p.fx;
    let cx = p.cx;
    let cy = p.cy;

    // True translation of image 1 (same ground truth as
    // viewpoint_correction::test_viewpoint_correction_recovery).
    let true_t1 = nalgebra::Vector3::new(0.1, -0.05, 0.02);

    let mut observations = Vec::new();
    let mut point_idx = 0;
    for x in [-0.4f64, -0.2, 0.0, 0.2, 0.4] {
        for y in [-0.4f64, -0.2, 0.0, 0.2, 0.4] {
            let world_pos = nalgebra::Vector3::new(x, y, 1.0);

            let b0 = world_pos.normalize();
            observations.push(ObservationV1 {
                image_idx: 0,
                point_idx,
                x_px: cx + focal * (b0.x / b0.z),
                y_px: cy - focal * (b0.y / b0.z),
                weight: 1.0,
                enabled: true,
                source: "test".to_string(),
                user_id: None,
            });

            let b1 = (world_pos - true_t1).normalize();
            observations.push(ObservationV1 {
                image_idx: 1,
                point_idx,
                x_px: cx + focal * (b1.x / b1.z),
                y_px: cy - focal * (b1.y / b1.z),
                weight: 1.0,
                enabled: true,
                source: "test".to_string(),
                user_id: None,
            });

            point_idx += 1;
        }
    }

    let camera = |translation: Option<[f64; 3]>| CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: focal,
        lens: Some(p),
        ca: None,
        translation,
    };

    let obs = ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(1000, 1000), (1000, 1000)],
        initial_cameras: vec![camera(None), camera(seed_translation)],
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

    ViewpointFixture {
        obs,
        true_t1: true_t1.into(),
    }
}

fn translation_of(cam: &CameraPose) -> [f64; 3] {
    cam.translation
        .expect("viewpoint image keeps a translation")
}

#[test]
fn default_modes_solve_as_today() {
    let fixture = viewpoint_fixture(None);
    let res = solve_observations_tracks_v2(&fixture.obs, BaOptions::default()).unwrap();
    let t1 = translation_of(&res.cameras[1]);
    assert!((t1[0] - fixture.true_t1[0]).abs() < 1e-2);
    assert!((t1[1] - fixture.true_t1[1]).abs() < 1e-2);
    assert!((t1[2] - fixture.true_t1[2]).abs() < 1e-2);
}

#[test]
fn explicit_optimize_mode_matches_unset_map() {
    let unset = viewpoint_fixture(None);
    let mut explicit = viewpoint_fixture(None);
    explicit
        .obs
        .optimize
        .viewpoint_modes
        .insert(1, ImageViewpointMode::Optimize);

    let a = solve_observations_tracks_v2(&unset.obs, BaOptions::default()).unwrap();
    let b = solve_observations_tracks_v2(&explicit.obs, BaOptions::default()).unwrap();
    assert_eq!(translation_of(&a.cameras[1]), translation_of(&b.cameras[1]));
    assert_eq!(a.cameras[1].rotation, b.cameras[1].rotation);
}

#[test]
fn keep_mode_freezes_the_current_viewpoint_translation() {
    let seed = [0.05, 0.02, 0.0];
    let mut fixture = viewpoint_fixture(Some(seed));
    fixture
        .obs
        .optimize
        .viewpoint_modes
        .insert(1, ImageViewpointMode::Keep);

    let res = solve_observations_tracks_v2(&fixture.obs, BaOptions::default()).unwrap();
    let t1 = translation_of(&res.cameras[1]);
    assert_eq!(
        t1, seed,
        "Keep must keep the image's viewpoint translation untouched"
    );
    // The frozen translation still anchors the pose solve: image 0 is
    // unaffected by the mode either way.
    assert!(res.cameras[0].translation.is_none());
}

#[test]
fn keep_mode_without_an_initial_translation_stays_at_zero() {
    let mut fixture = viewpoint_fixture(None);
    fixture
        .obs
        .optimize
        .viewpoint_modes
        .insert(1, ImageViewpointMode::Keep);

    let res = solve_observations_tracks_v2(&fixture.obs, BaOptions::default()).unwrap();
    assert_eq!(translation_of(&res.cameras[1]), [0.0; 3]);
}

#[test]
fn reset_mode_zeroes_the_viewpoint_translation() {
    let seed = [0.07, -0.03, 0.01];
    let mut fixture = viewpoint_fixture(Some(seed));
    fixture
        .obs
        .optimize
        .viewpoint_modes
        .insert(1, ImageViewpointMode::Reset);

    let res = solve_observations_tracks_v2(&fixture.obs, BaOptions::default()).unwrap();
    assert_eq!(
        translation_of(&res.cameras[1]),
        [0.0; 3],
        "Reset must zero the image's viewpoint translation on the next solve"
    );
}

#[test]
fn reset_mode_applies_even_without_global_viewpoint_optimize() {
    // Reset zeroes the image's viewpoint params on the next
    // optimize — the wipe is not gated on the global viewpoint toggle.
    let seed = [0.07, -0.03, 0.01];
    let mut fixture = viewpoint_fixture(Some(seed));
    fixture.obs.optimize.optimize_viewpoint = false;
    fixture
        .obs
        .optimize
        .viewpoint_modes
        .insert(1, ImageViewpointMode::Reset);

    let res = solve_observations_tracks_v2(&fixture.obs, BaOptions::default()).unwrap();
    assert_eq!(translation_of(&res.cameras[1]), [0.0; 3]);
}

#[test]
fn v1_solve_ignores_viewpoint_modes() {
    // The rotation-only V1 path must accept and ignore the modes (no
    // viewpoint semantics there).
    let mut fixture = viewpoint_fixture(Some([0.05, 0.02, 0.0]));
    fixture
        .obs
        .optimize
        .viewpoint_modes
        .insert(1, ImageViewpointMode::Reset);
    fixture.obs.optimize.optimize_viewpoint = false;
    fixture.obs.viewpoint_images.clear();

    let res = solve_observations_tracks_v2(&fixture.obs, BaOptions::default()).unwrap();
    // With viewpoint correction off and no viewpoint images, the pure-focal
    // path emits no translation for the image.
    assert_eq!(res.cameras[1].translation, None);
}
