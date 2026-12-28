//! Alignment and leveling of the frames along the seams
//! (`QualityRenderParams::seam_align`, `seam_level`) through the whole quality
//! render: a near post that two frames show in
//! different places comes out in one piece, and nothing else depends on how
//! the render was split up.

use aurastitch_core::final_render_quality::{
    render_quality_to_output, render_quality_to_output_ordered_tiles_with_cancel, BlendMode,
    MaskBehavior, QualityRenderParams, RenderTileId, SeamEnable, SeamMode,
};
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_core::{
    panorama::EditorState,
    seam::SeamMap,
    types::{CameraPose, Projection},
};
use image::{DynamicImage, Rgba, RgbaImage};
use std::collections::BTreeMap;

const W: u32 = 1000;
const H: u32 = 700;
const FOCAL: f64 = 1000.0;
/// First row that shows frame 1.
const SEAM: u32 = 350;

/// Repeatable noise, about `size` pixels coarse, 0..1.
fn texture(x: i64, y: i64, size: i64, seed: u32) -> f64 {
    let value = |i: i64, j: i64| {
        let mut h = (i as u32).wrapping_mul(0x9E37_79B1)
            ^ (j as u32).wrapping_mul(0x85EB_CA77)
            ^ seed.wrapping_mul(0xC2B2_AE3D);
        h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
        h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
        f64::from((h ^ (h >> 15)) & 0xFFFF) / 65535.0
    };
    let (i, j) = (x.div_euclid(size), y.div_euclid(size));
    let s = x.rem_euclid(size) as f64 / size as f64;
    let t = y.rem_euclid(size) as f64 / size as f64;
    let top = value(i, j) * (1.0 - s) + value(i + 1, j) * s;
    let low = value(i, j + 1) * (1.0 - s) + value(i + 1, j + 1) * s;
    top * (1.0 - t) + low * t
}

/// A wall that both frames show alike and a dark post in front of it, which
/// the second frame shows `shift` pixels further right.
fn frame(shift: i64) -> DynamicImage {
    DynamicImage::ImageRgba8(RgbaImage::from_fn(W, H, |x, y| {
        let (x, y) = (i64::from(x), i64::from(y));
        let v = if (480..500).contains(&(x - shift)) {
            20.0 + 30.0 * texture(x - shift, y, 4, 1)
        } else {
            170.0 + 20.0 * texture(x, y, 12, 2)
        };
        let v = v.round() as u8;
        Rgba([v, v, v, 255])
    }))
}

fn params(tile_size: u32, threads: usize, seam_align: bool) -> QualityRenderParams {
    QualityRenderParams {
        render_threads: threads,
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
        seam_mode: SeamMode::GraphCut,
        seam_align,
        seam_level: false,
        seam_params: Default::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(3),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: aurastitch_core::color::ColorPolicy::with_strings("srgb", "srgb", "srgb"),
        view_transform: aurastitch_core::color::ViewTransform::None,
        localwarp: None,
        hole_fill: aurastitch_core::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    }
}

fn editor() -> EditorState {
    EditorState {
        projection: Projection::Rectilinear,
        rectilinear_hfov_deg: Some(2.0 * (f64::from(W) * 0.5 / FOCAL).atan().to_degrees()),
        output_width: W,
        output_height: H,
        ..Default::default()
    }
}

fn cameras() -> Vec<CameraPose> {
    let camera = CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: FOCAL,
        lens: None,
        ca: None,
        translation: None,
    };
    vec![camera.clone(), camera]
}

fn seam() -> SeamMap {
    SeamMap::LabelMap {
        width: W,
        height: H,
        labels: (0..W * H).map(|p| u16::from(p / W >= SEAM)).collect(),
    }
}

fn render(shift: i64, params: &QualityRenderParams) -> RgbaImage {
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &[frame(0), frame(shift)],
        &cameras(),
        &editor(),
        &BTreeMap::new(),
        params,
        &mut out,
        None,
        Some(&seam()),
        None,
    )
    .unwrap();
    out.into_image_rgba8().unwrap()
}

/// Middle of the dark post in row `y`.
fn post(image: &RgbaImage, y: u32) -> f64 {
    let dark: Vec<f64> = (400..600)
        .filter(|&x| image.get_pixel(x, y)[0] < 100)
        .map(f64::from)
        .collect();
    assert!(dark.len() > 10, "row {y} shows the post");
    dark.iter().sum::<f64>() / dark.len() as f64
}

#[test]
fn a_near_post_crosses_the_seam_in_one_piece() {
    let step = |image: &RgbaImage| post(image, SEAM + 4) - post(image, SEAM - 5);
    let before = render(8, &params(256, 1, false));
    let after = render(8, &params(256, 1, true));
    assert!(step(&before) > 7.0, "{}", step(&before));
    assert!(step(&after).abs() < 1.5, "{}", step(&after));
    // Both frames give way by half, and each keeps its own view further off.
    assert!((post(&after, SEAM) - post(&before, 250) - 4.0).abs() < 1.0);
    for y in (0..SEAM - 80).chain(SEAM + 80..H) {
        for x in 0..W {
            assert_eq!(after.get_pixel(x, y), before.get_pixel(x, y), "({x}, {y})");
        }
    }
    // The wall away from the post already agreed.
    for y in 0..H {
        for x in (0..300).chain(700..W) {
            assert_eq!(after.get_pixel(x, y), before.get_pixel(x, y), "({x}, {y})");
        }
    }
}

#[test]
fn frames_that_agree_render_as_without_it() {
    assert!(render(0, &params(256, 1, true)) == render(0, &params(256, 1, false)));
}

#[test]
fn tiles_threads_and_a_resume_do_not_change_the_picture() {
    let whole = render(8, &params(256, 1, true));
    for (tile_size, threads) in [(64, 1), (200, 4), (1024, 4)] {
        let other = render(8, &params(tile_size, threads, true));
        assert!(other == whole, "tile size {tile_size}, {threads} threads");
    }
    // Every other tile first, the rest in a second run, backwards.
    let p = params(256, 2, true);
    let tiles: Vec<RenderTileId> = (0..H.div_ceil(256))
        .flat_map(|ty| (0..W.div_ceil(256)).map(move |tx| RenderTileId { tx, ty }))
        .collect();
    let (first, mut rest): (Vec<_>, Vec<_>) = tiles.iter().partition(|t| (t.tx + t.ty) % 2 == 0);
    rest.reverse();
    let mut out = InMemoryTiledOutput::default();
    for (tiles, init) in [(first, true), (rest, false)] {
        render_quality_to_output_ordered_tiles_with_cancel(
            &[frame(0), frame(8)],
            &cameras(),
            &editor(),
            &BTreeMap::new(),
            &p,
            &mut out,
            None,
            Some(&seam()),
            None,
            &tiles,
            None,
            init,
        )
        .unwrap();
    }
    assert!(out.into_image_rgba8().unwrap() == whole);
}

#[test]
fn it_stands_down_where_frames_are_mixed_or_there_is_no_seam() {
    let without = |change: fn(&mut QualityRenderParams)| {
        let [on, off] = [true, false].map(|seam_align| {
            let mut p = params(256, 1, seam_align);
            change(&mut p);
            render(8, &p)
        });
        assert!(on == off);
    };
    without(|p| p.exposure_fusion = true);
    without(|p| p.seam = SeamEnable::Off);
}

/// Two plain skies with a gradient, the second one brighter by `step` levels.
fn render_skies(step: u8, params: &QualityRenderParams) -> RgbaImage {
    let sky = |step: u8| {
        DynamicImage::ImageRgba8(RgbaImage::from_fn(W, H, |_, y| {
            let v = 120 + (y / 20) as u8 + step;
            Rgba([v - 60, v, v + 40, 255])
        }))
    };
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &[sky(0), sky(step)],
        &cameras(),
        &editor(),
        &BTreeMap::new(),
        params,
        &mut out,
        None,
        Some(&seam()),
        None,
    )
    .unwrap();
    out.into_image_rgba8().unwrap()
}

#[test]
fn a_step_in_the_sky_is_spread_out_whatever_the_tiles() {
    let with = |tile_size, threads, seam_level| {
        let params = QualityRenderParams {
            seam_level,
            ..params(tile_size, threads, false)
        };
        render_skies(8, &params)
    };
    let (before, after) = (with(256, 1, false), with(256, 1, true));
    // The gradient alone takes three levels over the 60 rows.
    let change = |image: &RgbaImage| {
        i32::from(image.get_pixel(500, SEAM + 30)[1])
            - i32::from(image.get_pixel(500, SEAM - 30)[1])
    };
    assert!(change(&before) >= 10, "{}", change(&before));
    assert!(change(&after) <= 5, "{}", change(&after));
    for (tile_size, threads) in [(64, 1), (200, 4), (1024, 4)] {
        assert!(with(tile_size, threads, true) == after, "{tile_size}");
    }
}
