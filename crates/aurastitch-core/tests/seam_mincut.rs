//! The min-cut seam refinement on scenes where the best seam is known.

use aurastitch_core::{
    color::InputDecodePolicy,
    panorama::{CropRect, EditorState},
    seam::{optimum::OptimumSeamFinder, SeamContext, SeamFinder, SeamMap, SeamParams},
    types::{CameraPose, Projection},
};
use image::{DynamicImage, Rgb, RgbImage};
use std::collections::BTreeMap;

/// Canvas of a full spherical panorama at the scale of the frames.
const PANO_W: u32 = 3200;
const FOCAL: f64 = 500.0;
/// Visible part of the canvas: the overlap of the two frames.
const VIEW: CropRect = CropRect {
    x: 1480,
    y: 700,
    width: 240,
    height: 200,
};

/// A box in view coordinates that only one frame shows.
#[derive(Clone)]
struct Object {
    x: std::ops::Range<i32>,
    y: std::ops::Range<i32>,
    luma: u8,
}

fn camera(yaw_deg: f64) -> CameraPose {
    let (s, c) = yaw_deg.to_radians().sin_cos();
    CameraPose {
        rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
        focal_length_px: FOCAL,
        lens: None,
        ca: None,
        translation: None,
    }
}

/// Frame of a softly shaded wall, with an optional object in front of it.
fn frame(
    yaw_deg: f64,
    (w, h): (u32, u32),
    view: CropRect,
    object: Option<&Object>,
) -> DynamicImage {
    let px_per_rad = PANO_W as f64 / std::f64::consts::TAU;
    DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| {
        let u = x as f64 - (w as f64 - 1.0) / 2.0;
        let v = y as f64 - (h as f64 - 1.0) / 2.0;
        let yaw = yaw_deg.to_radians() + (u / FOCAL).atan();
        let pitch = (v / FOCAL.hypot(u)).atan();
        let vx = yaw * px_per_rad + PANO_W as f64 / 2.0 - view.x as f64;
        let vy = pitch * px_per_rad + PANO_W as f64 / 4.0 - view.y as f64;
        let wall = 110.0 + 12.0 * (vx / 17.0).sin() + 12.0 * (vy / 23.0).cos();
        let v = match object {
            Some(o) if o.x.contains(&(vx.round() as i32)) && o.y.contains(&(vy.round() as i32)) => {
                o.luma
            }
            _ => wall.round() as u8,
        };
        Rgb([v; 3])
    }))
}

fn compute(images: &[DynamicImage], cameras: &[CameraPose], view: CropRect, band: u32) -> SeamMap {
    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: PANO_W,
        output_height: PANO_W / 2,
        crop_rect: Some(view),
        ..Default::default()
    };
    OptimumSeamFinder
        .compute_seam(&SeamContext {
            images,
            cameras,
            editor: &editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &BTreeMap::new(),
            gains: &vec![Default::default(); images.len()],
            priorities: None,
            seam_params: Some(SeamParams {
                mincut_band: band,
                ..Default::default()
            }),
            localwarp: None,
            deghost: None,
            input_decode: InputDecodePolicy::AssumeSRGB,
            constraints: None,
        })
        .unwrap()
}

/// Solve the two-frame scene; the object is only in the left frame.
fn solve(object: Option<&Object>, band: u32) -> SeamMap {
    let images = [
        frame(-15.0, (600, 400), VIEW, object),
        frame(15.0, (600, 400), VIEW, None),
    ];
    compute(&images, &[camera(-15.0), camera(15.0)], VIEW, band)
}

/// Seam steps (between 4-neighbours) that lie inside the object.
fn cut_length(seam: &SeamMap, o: &Object) -> usize {
    let mut n = 0;
    for y in o.y.clone() {
        for x in o.x.clone() {
            let l = seam.label_at(x as u32, y as u32);
            if x + 1 < o.x.end {
                n += usize::from(seam.label_at(x as u32 + 1, y as u32) != l);
            }
            if y + 1 < o.y.end {
                n += usize::from(seam.label_at(x as u32, y as u32 + 1) != l);
            }
        }
    }
    n
}

/// Seam column of a row (first pixel owned by the right frame).
fn seam_x(seam: &SeamMap, y: u32) -> u32 {
    (0..VIEW.width)
        .find(|&x| seam.label_at(x, y) == 1)
        .unwrap_or(VIEW.width)
}

#[test]
fn agreeing_frames_keep_the_seam_in_the_middle() {
    let plain = solve(None, 0);
    let cut = solve(None, 8);
    for y in 0..VIEW.height {
        let (a, b) = (seam_x(&plain, y), seam_x(&cut, y));
        assert!(a.abs_diff(b) <= 2, "row {y}: seam moved from {a} to {b}");
    }
}

#[test]
fn seam_goes_around_an_object_seen_in_one_frame() {
    let object = Object {
        x: 113..125,
        y: 80..120,
        luma: 225,
    };
    assert!(cut_length(&solve(Some(&object), 0), &object) >= 40);
    let cut = cut_length(&solve(Some(&object), 8), &object);
    assert_eq!(cut, 0, "the seam cuts the object over {cut} steps");
}

#[test]
fn seam_goes_around_an_object_wider_than_the_band() {
    let object = Object {
        x: 90..150,
        y: 70..130,
        luma: 225,
    };
    assert!(cut_length(&solve(Some(&object), 0), &object) >= 40);
    let cut = cut_length(&solve(Some(&object), 8), &object);
    assert_eq!(cut, 0, "the seam cuts the object over {cut} steps");
}

#[test]
fn every_seam_of_a_large_set_is_refined() {
    // One full turn of 70 frames has 70 seams; the object sits on a late one.
    const FRAMES: u32 = 70;
    let view = CropRect {
        x: 0,
        y: 780,
        width: PANO_W,
        height: 40,
    };
    let yaw = |i: u32| (f64::from(i) + 0.5) * 360.0 / f64::from(FRAMES) - 180.0;
    let seam_x = (67 * PANO_W / FRAMES + PANO_W / FRAMES) as i32;
    let object = Object {
        x: seam_x - 5..seam_x + 5,
        y: 14..26,
        luma: 225,
    };
    let cameras: Vec<_> = (0..FRAMES).map(|i| camera(yaw(i))).collect();
    let images: Vec<_> = (0..FRAMES)
        .map(|i| frame(yaw(i), (90, 60), view, (i == 67).then_some(&object)))
        .collect();
    assert!(cut_length(&compute(&images, &cameras, view, 0), &object) >= 12);
    let cut = cut_length(&compute(&images, &cameras, view, 8), &object);
    assert_eq!(cut, 0, "the seam cuts the object over {cut} steps");
}
