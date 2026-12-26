//! `AlignmentPipeline` with the real detector on views of a known scene.

use aurastitch_core::alignment::{AlignmentPipeline, AlignmentPipelineConfig, FeatureDetector};
use aurastitch_core::types::CameraPose;
use image::{DynamicImage, Rgb, RgbImage};
use nalgebra::{Matrix3, Vector3};

const SIZE: u32 = 384;
const FOCAL: f64 = 420.0;

/// Random blocks of gray on the sphere, about 7 pixels wide in a view.
fn scene(dir: &Vector3<f64>) -> u8 {
    let cell = |v: f64| ((v + 10.0) * 60.0).floor() as u64;
    let mut h = cell(dir.x.atan2(dir.z)) * 7919 + cell(dir.y / dir.x.hypot(dir.z));
    h = (h ^ (h >> 7)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h = (h ^ (h >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (h >> 40) as u8
}

fn yaw(deg: f64) -> Matrix3<f64> {
    let (s, c) = deg.to_radians().sin_cos();
    Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c)
}

fn view(yaw_deg: f64) -> DynamicImage {
    let center = f64::from(SIZE - 1) * 0.5;
    let rotation = yaw(yaw_deg);
    DynamicImage::ImageRgb8(RgbImage::from_fn(SIZE, SIZE, |x, y| {
        // Four samples a pixel, or the block edges flicker between the views.
        let sum: u32 = [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)]
            .iter()
            .map(|(dx, dy)| {
                let ray = Vector3::new(
                    (f64::from(x) + dx - center) / FOCAL,
                    (center - f64::from(y) - dy) / FOCAL,
                    1.0,
                );
                u32::from(scene(&(rotation * ray)))
            })
            .sum();
        Rgb([(sum / 4) as u8; 3])
    }))
}

fn align(views: &[DynamicImage]) -> Vec<CameraPose> {
    let mut config = AlignmentPipelineConfig::fast();
    config.feature_config.detector = FeatureDetector::OrbRust;
    let result = AlignmentPipeline::new(config)
        .align_images(views, None)
        .expect("alignment runs");
    println!("{:?}", result.report.summary);
    assert!(result.success);
    assert_eq!(
        result.report.summary.num_pairs_matched as usize,
        views.len() - 1
    );
    assert!(result.report.summary.mean_reprojection_error_px < 1.0);
    assert_eq!(result.cameras.len(), views.len());
    result.cameras
}

/// Where the solved cameras put pixel (`x`, `y`) of view `a` in view `b`.
fn transfer(a: &CameraPose, b: &CameraPose, x: f64, y: f64) -> [f64; 2] {
    let dir = aurastitch_core::render::bearing_from_pixel(a, SIZE, SIZE, x, y).unwrap();
    let matrix = |c: &CameraPose| Matrix3::from_fn(|r, k| c.rotation[r][k]);
    let local = matrix(b).transpose() * matrix(a) * Vector3::from(dir);
    let center = f64::from(SIZE - 1) * 0.5;
    let scale = b.focal_length_px / local.z;
    [center + local.x * scale, center - local.y * scale]
}

#[test]
fn identical_images_get_the_same_camera() {
    let cameras = align(&[view(0.0), view(0.0)]);
    for (x, y) in [(20.0, 20.0), (190.0, 190.0), (360.0, 40.0)] {
        let [u, v] = transfer(&cameras[0], &cameras[1], x, y);
        assert!(
            (u - x).abs() < 0.5 && (v - y).abs() < 0.5,
            "({x}, {y}) moved to ({u:.2}, {v:.2})"
        );
    }
}

/// The solved cameras must map the overlap of the two views onto each other
/// as the cameras that took them do.
#[test]
fn overlapping_views_get_the_true_rotation() {
    let turn = 15.0;
    let cameras = align(&[view(0.0), view(turn)]);
    let center = f64::from(SIZE - 1) * 0.5;
    for x in [160.0, 260.0, 370.0] {
        for y in [15.0, center, 370.0] {
            let ray = Vector3::new((x - center) / FOCAL, (center - y) / FOCAL, 1.0);
            let local = yaw(turn).transpose() * ray;
            let want = [
                center + FOCAL * local.x / local.z,
                center - FOCAL * local.y / local.z,
            ];
            let got = transfer(&cameras[0], &cameras[1], x, y);
            assert!(
                (got[0] - want[0]).hypot(got[1] - want[1]) < 1.5,
                "({x}, {y}) goes to {got:.2?}, not {want:.2?}"
            );
        }
    }
}
