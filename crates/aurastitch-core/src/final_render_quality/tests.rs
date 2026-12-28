//! Tests of the quality render.

use std::collections::BTreeMap;

use image::{DynamicImage, GenericImageView as _};

use crate::blend::gradient::NONE;
use crate::photometric::exposure::{ExposureResult, ImageGain};
use crate::render::InMemoryTiledOutput;
use crate::seam::{SeamMap, DEFAULT_TRANSITION_RADIUS_PX};
use crate::types::{CameraPose, Projection};

use super::detail_pass::{detail_pass_b_units, DETAIL_FORCE_SINGLE_PASS};
use super::gpu_setup::has_nonopaque_pixels;
use super::gradient_pass::gradient_ownership_fallback;
use super::sample_weight::{window_min_max_real, SeamOwnerMemo, WindowMinMaxScratch};
use super::tile::{capture_highlight_boost, capture_highlight_offsets};
use super::tiling::{
    auto_multiband_levels, camera_angular_width_rad, extend_low_texture_halo,
    mean_footprint_px_from_angular, multiband_levels_from_mean_footprint, raw_detail_radius,
    raw_detail_support, wide_halo_tile_size,
};
use super::*;

#[test]
fn wide_halo_renders_take_wider_default_tiles() {
    // VV-015: 448 px handoff halo around default 1024 px tiles.
    assert_eq!(wide_halo_tile_size(1024, 1, 448, 8438, 6442), Some(1536));
    // Usual halos keep the default tile.
    assert_eq!(wide_halo_tile_size(1024, 1, 256, 7350, 3274), None);
    // No low-texture/handoff halo, or a caller-chosen tile: unchanged.
    assert_eq!(wide_halo_tile_size(1024, 0, 448, 8438, 6442), None);
    assert_eq!(wide_halo_tile_size(768, 1, 448, 8438, 6442), None);
    // Small outputs default to 512 px tiles.
    assert_eq!(wide_halo_tile_size(512, 1, 160, 2000, 1500), Some(1536));
}

/// The pool is capped at eight workers and bounded by work-tile area:
/// the usual 1536 px work tiles get all eight, 1920 px work tiles six, and
/// huge halos still keep one worker.
#[test]
fn render_workers_follow_the_cap_and_the_work_area() {
    assert_eq!(render_workers_for(8, 1024, 256, 7350, 3274), 8);
    assert_eq!(render_workers_for(8, 1024, 448, 8438, 6442), 6);
    assert_eq!(render_workers_for(64, 1024, 176, 6902, 6463), 8);
    assert_eq!(render_workers_for(0, 1024, 176, 6902, 6463), 1);
    assert_eq!(render_workers_for(3, 1024, 448, 8438, 6442), 3);
    assert_eq!(render_workers_for(8, 4096, 4096, 100_000, 100_000), 1);
    // Work tiles clamp to the output: a small canvas fits every worker.
    assert_eq!(render_workers_for(8, 1024, 448, 900, 700), 8);
    assert_eq!(final_render_tile_size_for(4096, 3072), 1024);
    assert_eq!(final_render_tile_size_for(4096, 2048), 512);
}

/// The van Herk/Gil-Werman window extrema equal the direct clipped scan.
#[test]
fn window_min_max_matches_the_direct_scan() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut scratch = WindowMinMaxScratch::default();
    for n in [1usize, 2, 7, 16, 17, 18, 33, 100] {
        for r in [0usize, 1, 3, 8] {
            let row: Vec<u16> = (0..n)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    match state % 7 {
                        0 => u16::MAX,
                        v => (v % 4) as u16,
                    }
                })
                .collect();
            let (mut mins, mut maxs) = (vec![0u16; n], vec![0u16; n]);
            window_min_max_real(&row, r, &mut mins, &mut maxs, &mut scratch);
            for i in 0..n {
                let win = &row[i.saturating_sub(r)..=(i + r).min(n - 1)];
                let real = win.iter().copied().filter(|&l| l != u16::MAX);
                let want_min = real.clone().min().unwrap_or(u16::MAX);
                let want_max = real.max().unwrap_or(0);
                assert_eq!(
                    (mins[i], maxs[i]),
                    (want_min, want_max),
                    "n {n} r {r} i {i}"
                );
            }
        }
    }
}

/// The prefiltered memo equals the direct ray search at every pixel:
/// large uniform regions, empty (`u16::MAX`) holes, one-pixel slivers,
/// seams at the canvas edges and across the 64-row band boundaries.
#[test]
fn seam_owner_memo_matches_the_direct_search() {
    let (w, h) = (157u32, 203u32);
    let mut labels = vec![0u16; (w * h) as usize];
    let mut state = 0x2545_f491_4f6c_dd1du64;
    for y in 0..h {
        for x in 0..w {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let base = if x < 60 {
                0
            } else if y < 64 {
                1
            } else if x + y < 230 {
                2
            } else {
                3
            };
            // Noise only right of x = 60, so the left region (with its
            // empty hole) exercises the seam-free fast path.
            let noise = if x < 60 { 50 } else { state % 97 };
            let label = match noise {
                0 => u16::MAX,
                1 => 4,
                _ if (x == 100 || y == 130) && base != 0 => 5,
                _ if x == w - 1 && y % 9 == 0 => 6,
                _ => base,
            };
            labels[(y * w + x) as usize] = label;
        }
    }
    for y in 30..50 {
        for x in 10..40 {
            labels[(y * w + x) as usize] = u16::MAX;
        }
    }
    let seam = SeamMap::LabelMap {
        width: w,
        height: h,
        labels,
    };
    let mut memo = SeamOwnerMemo::new(w, h);
    memo.precompute(&seam);
    let mut settled = 0usize;
    for y in 0..h {
        for x in 0..w {
            let owner = seam.label_at(x, y);
            let want = if owner == u16::MAX {
                0
            } else {
                match seam.nearest_other_distance(x, y, owner, DEFAULT_TRANSITION_RADIUS_PX) {
                    None => 1,
                    Some(d) => d as u16 + 2,
                }
            };
            assert_eq!(memo.dist[(y * w + x) as usize], want, "({x},{y})");
            settled += usize::from(want == 1);
        }
    }
    assert!(settled > 5000, "too few seam-free pixels: {settled}");
}

#[test]
fn gpu_warp_requires_opaque_source_pixels() {
    let opaque = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        2,
        1,
        image::Rgba([10, 20, 30, 255]),
    ));
    assert!(!has_nonopaque_pixels(&opaque));
    let transparent = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(2, 1, |x, _| {
        image::Rgba([10, 20, 30, if x == 0 { 255 } else { 254 }])
    }));
    assert!(has_nonopaque_pixels(&transparent));
    assert!(!has_nonopaque_pixels(&image::DynamicImage::new_rgb8(1, 1)));
}

#[test]
fn ownership_fallback_promotes_lowest_index_donor() {
    // 4 pixels, 3 images. Pixel 0: owner (0) covered. Pixel 1: nobody
    // weighted, only image 2 holds a valid sample. Pixel 2: nobody
    // weighted, images 1 AND 2 valid — the lower index (1) wins.
    // Pixel 3: nothing valid — stays NONE.
    let mut weights = vec![
        vec![1.0, 0.0, 0.0, 0.0],
        vec![0.0, 0.0, 0.0, 0.0],
        vec![0.0, 0.0, 0.0, 0.0],
    ];
    let donors = vec![vec![1, 0, 0, 0], vec![0, 0, 1, 0], vec![0, 1, 1, 0]];
    let owner = gradient_ownership_fallback(&mut weights, &donors, 4);
    assert_eq!(owner, vec![0, 2, 1, NONE]);
    // Weighted pixels untouched.
    assert_eq!(weights[0][0], 1.0);
    // Promoted donors carry full weight; the losing donor stays at zero.
    assert_eq!(weights[2][1], 1.0);
    assert_eq!(weights[1][2], 1.0);
    assert_eq!(weights[2][2], 0.0);
    // Nothing valid: no promotion anywhere.
    assert_eq!(weights[0][3], 0.0);
    assert_eq!(weights[1][3], 0.0);
    assert_eq!(weights[2][3], 0.0);
}

#[test]
fn ownership_fallback_exact_weight_tie_keeps_lower_index() {
    // Two covered images with equal weights (green-mask case): the
    // actual-source record must be deterministic (lower index).
    let mut weights = vec![vec![0.5, 0.5], vec![0.5, 0.5]];
    let donors = vec![vec![0, 0], vec![0, 0]];
    let owner = gradient_ownership_fallback(&mut weights, &donors, 2);
    assert_eq!(owner, vec![0, 0]);
}

#[test]
fn ownership_fallback_valid_owner_sample_marks_donor() {
    // An owner with a valid sample at zero weight (partial mask) is its
    // own valid donor: promotion returns the owner's sample at full
    // weight rather than leaving the pixel empty.
    let mut weights = vec![vec![0.0], vec![0.0]];
    let donors = vec![vec![1, 0], vec![0, 0]];
    let owner = gradient_ownership_fallback(&mut weights, &donors, 1);
    assert_eq!(owner, vec![0]);
    assert_eq!(weights[0][0], 1.0);
}

#[derive(Default)]
struct RecordingRgb16Output {
    dims: Option<(u32, u32)>,
    writes: Vec<(u32, u32, u32, u32)>,
}

impl crate::render::TiledOutputRgb16 for RecordingRgb16Output {
    fn init(&mut self, width: u32, height: u32) -> Result<(), crate::render::TiledOutputError> {
        self.dims = Some((width, height));
        Ok(())
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.dims
    }

    fn write_tile_rgb16(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb16: &[u16],
    ) -> Result<(), crate::render::TiledOutputError> {
        let expected = (w as usize) * (h as usize) * 3;
        if rgb16.len() != expected {
            return Err(crate::render::TiledOutputError::TileSizeMismatch {
                expected: expected * 2,
                got: rgb16.len() * 2,
            });
        }
        self.writes.push((x, y, w, h));
        Ok(())
    }
}

fn cam_yaw(yaw: f64, focal: f64) -> CameraPose {
    let (s, c) = yaw.sin_cos();
    let r = nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c);
    CameraPose {
        rotation: [
            [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
            [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
            [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
        ],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    }
}

#[test]
fn camera_angular_width_pinhole_matches_closed_form() {
    // w=101, focal=50 -> 2*atan(50/50) = 90deg.
    let cam = cam_yaw(0.0, 50.0);
    let width = camera_angular_width_rad(&cam, 101, 51).unwrap();
    let expected = 2.0 * (50.0f64 / 50.0).atan();
    assert!((width - expected).abs() < 1e-12);
}

#[test]
fn camera_angular_width_rejects_invalid_geometry() {
    assert!(camera_angular_width_rad(&cam_yaw(0.0, 0.0), 101, 51).is_none());
    assert!(camera_angular_width_rad(&cam_yaw(0.0, f64::NAN), 101, 51).is_none());
    let cam = cam_yaw(0.0, 50.0);
    assert!(camera_angular_width_rad(&cam, 0, 51).is_none());
    assert!(camera_angular_width_rad(&cam, 101, 0).is_none());
}

#[test]
fn camera_angular_width_fisheye_matches_published_fov() {
    // 180deg circular fisheye on a square frame: the center-row extent
    // measured through the lens bearing model must land close to 180deg
    // (the sampled extremes stop just inside the image circle).
    let fisheye = crate::lens::FisheyeCircleParams {
        format: crate::lens::FisheyeFormat::Circular,
        fov_deg: 180.0,
        fisheye_factor: 0.0,
    };
    let lens = crate::lens::LensParams::from_fisheye_circle(101, 101, fisheye);
    let cam = CameraPose {
        lens: Some(lens),
        ..cam_yaw(0.0, 50.0)
    };
    let width = camera_angular_width_rad(&cam, 101, 101).unwrap();
    assert!(
        width > 170.0f64.to_radians() && width < 180.5f64.to_radians(),
        "width_deg={}",
        width.to_degrees()
    );
}

#[test]
fn mean_footprint_equal_shares_and_none_cases() {
    let canvas = 4096.0f64;
    let mean = mean_footprint_px_from_angular(&[90f64.to_radians(); 4], canvas).unwrap();
    assert!((mean - canvas / 4.0).abs() < 1e-9);
    // Shares normalize over the set's total angular width (overlap-aware),
    // not over 360deg.
    let mean = mean_footprint_px_from_angular(&[90f64.to_radians(); 5], canvas).unwrap();
    assert!((mean - canvas / 5.0).abs() < 1e-9);
    assert!(mean_footprint_px_from_angular(&[], canvas).is_none());
    assert!(mean_footprint_px_from_angular(&[0.0, 0.0], canvas).is_none());
    assert!(mean_footprint_px_from_angular(&[1.0], 0.0).is_none());
    assert!(mean_footprint_px_from_angular(&[1.0], f64::NAN).is_none());
    // A single image claims the whole canvas width (min clamp saturated).
    let mean = mean_footprint_px_from_angular(&[1.0], canvas).unwrap();
    assert!((mean - canvas).abs() < 1e-9);
}

#[test]
fn levels_from_mean_footprint_of_three_wide_images() {
    // Example: 3 x 120deg images on a 16384px canvas
    // -> mean footprint 16384/3 px -> log2(mean/16) = 8.4 -> 8 levels
    // (the legacy canvas heuristic gives 7 here).
    let canvas = 16384.0f64;
    let mean = mean_footprint_px_from_angular(&[120f64.to_radians(); 3], canvas).unwrap();
    assert!((mean - canvas / 3.0).abs() < 1e-6);
    assert_eq!(multiband_levels_from_mean_footprint(mean, 16384, 8192), 8);
}

#[test]
fn levels_from_mean_footprint_clamps_and_rounds() {
    // Lower clamp: tiny footprints collapse to 1 level, never 0.
    assert_eq!(multiband_levels_from_mean_footprint(1e-6, 4096, 2048), 1);
    // Thumbnail canvas (canvas_max < 8 makes the cap dip below the 1.0
    // floor): must not panic and must floor at 1 level.
    assert_eq!(multiband_levels_from_mean_footprint(64.0, 4, 2), 1);
    // Upper clamp: absurd footprints cap at the 1..=8 level cap
    // (previously log2(canvas_max/8) = 10 here).
    assert_eq!(multiband_levels_from_mean_footprint(1e12, 8192, 4096), 8);
    // 1..=8 cap boundary: mean/16 = 256 -> exactly 8 levels, and
    // anything larger stays at 8.
    assert_eq!(multiband_levels_from_mean_footprint(4096.0, 32768, 4096), 8);
    assert_eq!(multiband_levels_from_mean_footprint(8192.0, 32768, 4096), 8);
    // Just below the cap: mean/16 = 128 -> 7 levels (cap inactive).
    assert_eq!(multiband_levels_from_mean_footprint(2048.0, 32768, 4096), 7);
    // Code-review 2026-10-31 example: 2-image 60 000 px pano (mean
    // footprint ~30 000 px) used to compute 11 levels / a 4096 px halo.
    assert_eq!(
        multiband_levels_from_mean_footprint(30000.0, 60000, 6000),
        8
    );
    // The fullres boat render (6 images, ~1816 px mean footprint on a
    // 10895 px canvas) sits at 7 levels, inside the cap: unchanged.
    assert_eq!(
        multiband_levels_from_mean_footprint(1815.8333, 10895, 2659),
        7
    );
    // Power-of-two boundaries: mean/16 = 1 -> log2 = 0 -> floor of 1.
    assert_eq!(multiband_levels_from_mean_footprint(16.0, 4096, 2048), 1);
    assert_eq!(multiband_levels_from_mean_footprint(32.0, 4096, 2048), 1);
    assert_eq!(multiband_levels_from_mean_footprint(64.0, 4096, 2048), 2);
    // Round-half-away pins: log2(sqrt(2)) = 0.5 rounds up.
    assert_eq!(
        multiband_levels_from_mean_footprint(16.0 * 2.0f64.sqrt(), 4096, 2048),
        1
    );
    assert_eq!(
        multiband_levels_from_mean_footprint(32.0 * 2.0f64.sqrt(), 4096, 2048),
        2
    );
}

#[test]
fn auto_multiband_levels_uses_footprints_and_falls_back() {
    // 4 x 90deg pinhole images (w=101, f=50): mean footprint = canvas/4.
    // 4096px canvas: log2(1024/16) = 6 (same as the legacy heuristic);
    // 512px canvas: log2(128/16) = 3, where the legacy heuristic still
    // gave 4 — the footprint path keys on image coverage, not canvas.
    let cams = vec![cam_yaw(0.0, 50.0); 4];
    let sizes = vec![(101u32, 51u32); 4];
    assert_eq!(auto_multiband_levels(&cams, &sizes, 4096, 2048), 6);
    assert_eq!(auto_multiband_levels(&cams, &sizes, 512, 256), 3);
    // No cameras / no usable geometry -> legacy canvas fallback.
    assert_eq!(auto_multiband_levels(&[], &[], 16384, 8192), 7);
    let bad = vec![cam_yaw(0.0, 0.0); 2];
    let szs = vec![(101u32, 51u32); 2];
    assert_eq!(auto_multiband_levels(&bad, &szs, 16384, 8192), 7);
    // Mixed set: the usable images still drive the footprint path
    // (one usable image -> share 1 -> footprint = canvas -> log2(4096/16)).
    let mixed = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 0.0)];
    let msz = vec![(101u32, 51u32); 2];
    assert_eq!(auto_multiband_levels(&mixed, &msz, 4096, 2048), 8);
}

#[test]
fn multiband_has_no_tile_boundary_seams_on_constant_regions() {
    let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([255, 0, 0, 255]),
    ));
    let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([0, 255, 0, 255]),
    ));
    let images = vec![red, green];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(std::f64::consts::PI, 50.0)];
    let gains = vec![ImageGain::default(); 2];
    let seam = None;

    let base_params = QualityRenderParams {
        render_threads: default_render_threads(),
        ba_backend: crate::ba_backend::BaBackend::Noop,
        editor: crate::panorama::EditorState {
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            projection: Projection::Spherical,
            projection_settings: Default::default(),
            crop_rect: None,
            view_offset_u: 0.0,
            view_offset_v: 0.0,
            output_width: 513,
            output_height: 257,
            rectilinear_hfov_deg: Some(90.0),
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 128,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: crate::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(4),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
        view_transform: crate::color::ViewTransform::None,
        localwarp: None,
        hole_fill: crate::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
        dither: crate::dither::DitherMode::Off,
    };

    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &base_params.editor,
        &base_params.masks,
        &base_params,
        &mut out,
        Some(&ExposureResult {
            gains: gains.clone(),
            warnings: Vec::new(),
            edges_used: Vec::new(),
        }),
        seam.as_ref(),
        None,
    )
    .unwrap();

    let img = out.into_image_rgba8().unwrap();

    // The center of the panorama (lon=0) should see only the red camera (index 0).
    let sample_y = img.height() / 2;
    let center_x = img.width() / 2;
    let center = img.get_pixel(center_x, sample_y).0;
    assert_eq!(center[0], 255);
    assert_eq!(center[1], 0);

    // Scan tile boundaries near the center; values should remain consistent across boundaries.
    let tile = base_params.tile_size.max(1);
    let window = 120u32.min(center_x);
    let x_lo = center_x - window;
    let x_hi = (center_x + window).min(img.width() - 1);
    let mut max_step = 0u8;
    for x in x_lo..=x_hi {
        if x == 0 {
            continue;
        }
        if x % tile == 0 {
            let a = img.get_pixel(x - 1, sample_y).0;
            let b = img.get_pixel(x, sample_y).0;
            for c in 0..3 {
                max_step = max_step.max(a[c].abs_diff(b[c]));
            }
        }
    }
    assert!(max_step <= 2, "max_step={max_step}");
}

/// Renderer-level regression: two identical constant sources with a
/// seam crossfade render to a CONSTANT panorama (the multiband pyramid
/// sees full-coverage plates), genuinely uncovered canvas regions stay
/// holes (alpha 0), and nothing blends to black. Complements the exact
/// blender-level flat-field tests with the real warp/blend/encode path.
#[test]
fn multiband_flat_field_render_is_constant_and_preserves_holes() {
    let gray = || {
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([128, 128, 128, 255]),
        ))
    };
    let images = vec![gray(), gray()];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];

    let out_w = 513u32;
    let out_h = 257u32;
    let split_x = 276u32;
    let labels = (0..out_h)
        .flat_map(|_| (0..out_w).map(move |x| if x < split_x { 0u16 } else { 1u16 }))
        .collect::<Vec<u16>>();
    let seam = crate::seam::SeamMap::LabelMap {
        width: out_w,
        height: out_h,
        labels,
    };

    let params = QualityRenderParams {
        render_threads: default_render_threads(),
        ba_backend: crate::ba_backend::BaBackend::Noop,
        editor: crate::panorama::EditorState {
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            projection: Projection::Spherical,
            projection_settings: Default::default(),
            crop_rect: None,
            view_offset_u: 0.0,
            view_offset_v: 0.0,
            output_width: out_w,
            output_height: out_h,
            rectilinear_hfov_deg: Some(90.0),
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 128,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: crate::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(6),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
        view_transform: crate::color::ViewTransform::None,
        localwarp: None,
        hole_fill: crate::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
        dither: crate::dither::DitherMode::Off,
    };

    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let pano = out.into_image_rgba8().unwrap();

    let y = pano.height() / 2;
    // Coverage probe: the covered span of the mid row (alpha 1 columns).
    let mut covered: Vec<usize> = Vec::new();
    let mut holes: Vec<usize> = Vec::new();
    for x in 0..pano.width() as usize {
        if pano.get_pixel(x as u32, y).0[3] == 255 {
            covered.push(x);
        } else {
            holes.push(x);
        }
    }
    assert!(
        !covered.is_empty() && !holes.is_empty(),
        "fixture must produce both covered pixels and genuine holes:              covered={} holes={}",
        covered.len(),
        holes.len()
    );
    // Genuine holes stay holes (the blend inputs' alpha convention is
    // unchanged by the coverage fix).
    for &x in &holes {
        assert_eq!(pano.get_pixel(x as u32, y).0[3], 0, "hole at x={x}");
    }
    // The covered span is constant: identical constant sources with any
    // weight distribution blend to that constant (the pyramid
    // reconstruction of a full-coverage constant plate is exact; near
    // each image's true coverage edge the documented coarse-Gaussian
    // residual of partially-covered plates applies — see blend::mod).
    let vals: Vec<u8> = covered
        .iter()
        .map(|&x| pano.get_pixel(x as u32, y).0[0])
        .collect();
    let min = *vals.iter().min().unwrap();
    let max = *vals.iter().max().unwrap();
    let median = {
        let mut v = vals.clone();
        v.sort_unstable();
        v[v.len() / 2]
    };
    eprintln!(
        "flat-field render: median={median} min={min} max={max} covered={}",
        covered.len()
    );
    assert!(
        u16::from(max) - u16::from(min) <= 4,
        "flat field must render constant: median={median} min={min} max={max}"
    );
    assert!(min > 32, "no black bleed allowed: min={min}");
}

// ---- source-alpha-coverage regressions (blend::mod docs) ----

fn f10_params(blend: BlendMode, seam: SeamEnable) -> QualityRenderParams {
    QualityRenderParams {
        render_threads: default_render_threads(),
        ba_backend: crate::ba_backend::BaBackend::Noop,
        editor: crate::panorama::EditorState {
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            projection: Projection::Spherical,
            projection_settings: Default::default(),
            crop_rect: None,
            view_offset_u: 0.0,
            view_offset_v: 0.0,
            output_width: 513,
            output_height: 257,
            rectilinear_hfov_deg: Some(90.0),
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 128,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: crate::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend,
        multiband_levels: Some(4),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
        view_transform: crate::color::ViewTransform::None,
        localwarp: None,
        hole_fill: crate::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
        dither: crate::dither::DitherMode::Off,
    }
}

#[test]
fn capture_highlight_analysis_samples_the_render_sources() {
    let images = [0.27, 0.60].map(|luma| {
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_pixel(
            128,
            96,
            image::Rgb([luma; 3]),
        ))
    });
    let yaw = 15.0_f64.to_radians();
    let cameras = [cam_yaw(-yaw, 112.0), cam_yaw(yaw, 112.0)];
    let params = f10_params(BlendMode::MultibandShadowLimit, SeamEnable::On);
    let offsets = capture_highlight_offsets(
        &images,
        &cameras,
        &[(128, 96); 2],
        &BTreeMap::new(),
        &[ImageGain::default(), ImageGain::default()],
        &params,
    )
    .unwrap();
    assert!(offsets[0] > 0.9);
    assert_eq!(offsets[1], 0.0);
}

#[test]
fn detail_pass_b_shares_windows_only_across_complete_blocks() {
    let t = |tx, ty| RenderTileId { tx, ty };
    // A 3x3 grid: one 2x2 block, two edge pairs and a corner tile.
    let all: Vec<_> = (0..3)
        .flat_map(|ty| (0..3).map(move |tx| t(tx, ty)))
        .collect();
    let units = detail_pass_b_units(&all, 3, 3);
    let mut sizes: Vec<_> = units.iter().map(Vec::len).collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [1, 2, 2, 4]);
    // Without (1, 1) its block's tiles run alone: pass A only rendered
    // composite around the tiles actually written.
    let subset: Vec<_> = all.iter().copied().filter(|&x| x != t(1, 1)).collect();
    let units = detail_pass_b_units(&subset, 3, 3);
    assert_eq!(units.iter().map(Vec::len).sum::<usize>(), 8);
    assert!(units
        .iter()
        .filter(|u| u.iter().any(|x| x.tx < 2 && x.ty < 2))
        .all(|u| u.len() == 1));
}

#[test]
fn capture_highlight_boost_raises_only_bright_valid_samples_of_offset_sources() {
    // Two sources, one sample each of sky (0.5), shadow (0.05) and an
    // uncovered pixel. Only source 0 carries an offset.
    let sky = [0.5f32; 3];
    let shadow = [0.05f32; 3];
    let mut tiles = vec![[sky, shadow, sky].concat(), [sky, shadow, sky].concat()];
    let validity = vec![vec![1, 1, 0], vec![1, 1, 1]];
    capture_highlight_boost(&mut tiles, &validity, &[1.0, 0.0]);
    assert!(tiles[0][..3].iter().all(|&v| (v - 1.0).abs() < 1e-6));
    assert_eq!(&tiles[0][3..6], &shadow);
    assert_eq!(&tiles[0][6..9], &sky);
    assert_eq!(tiles[1], [sky, shadow, sky].concat());
}

#[test]
fn low_texture_halo_adds_the_softening_reach_on_the_pyramid_lattice() {
    assert_eq!(extend_low_texture_halo(128, 0), 128);
    assert_eq!(extend_low_texture_halo(128, 96), 256);
    assert_eq!(extend_low_texture_halo(256, 6), 320);
}

/// Image B: opaque green with a central square whose ALPHA IS 0 but whose
/// RGB is garbage magenta. A correct pipeline never lets those RGB values
/// reach the composite.
fn f10_transparent_square_source() -> DynamicImage {
    let mut img = image::RgbaImage::from_pixel(64, 32, image::Rgba([0, 255, 0, 255]));
    for y in 8..24 {
        for x in 16..48 {
            img.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
        }
    }
    DynamicImage::ImageRgba8(img)
}

fn f10_count_magenta(img: &image::RgbaImage) -> usize {
    img.pixels()
        .filter(|p| {
            let [r, g, b, _] = p.0;
            // Gray=128 and green=0/255 never satisfy this; only a
            // magenta blend does.
            i32::from(r) > i32::from(g) + 20 && i32::from(b) > i32::from(g) + 20
        })
        .count()
}

/// Repro (durable in-tree version of
/// a partially
/// transparent RGBA source's alpha-0 garbage RGB must not blend into the
/// panorama. Pre-fix: 1250/131841 magenta-contaminated pixels.
#[test]
fn transparent_source_garbage_rgb_is_excluded_feather() {
    let images = vec![
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([128, 128, 128, 255]),
        )),
        f10_transparent_square_source(),
    ];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
    let params = f10_params(BlendMode::Feather, SeamEnable::Off);
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let img = out.into_image_rgba8().unwrap();
    assert_eq!(
        f10_count_magenta(&img),
        0,
        "alpha-0 garbage RGB must never reach the composite"
    );
}

/// Same geometry through the multiband pyramid, with BOTH sources gray:
/// gray-only content cannot produce a magenta-leaning pixel by Laplacian
/// ringing, so any flagged pixel is alpha-0 garbage leaking through the
/// plates. The alpha-0 square must not be stored as plate content
/// (validity 0), so no coarse-level garbage bleed either.
#[test]
fn transparent_source_garbage_rgb_is_excluded_multiband() {
    let images = vec![
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([128, 128, 128, 255]),
        )),
        // Gray with the alpha-0 garbage-magenta square (garbage stands
        // out against gray-only content).
        {
            let mut img = image::RgbaImage::from_pixel(64, 32, image::Rgba([128, 128, 128, 255]));
            for y in 8..24 {
                for x in 16..48 {
                    img.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
                }
            }
            DynamicImage::ImageRgba8(img)
        },
    ];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
    let params = f10_params(BlendMode::Multiband, SeamEnable::Off);
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let img = out.into_image_rgba8().unwrap();
    assert_eq!(
        f10_count_magenta(&img),
        0,
        "alpha-0 garbage RGB must never reach the pyramid composite"
    );
}

/// Seam mode ON: the seam data cost must keep the seam out of image B's
/// transparent square (a transparent sample is treated like a fully
/// red-masked one), so ownership there stays with the opaque image and no
/// garbage/black band appears.
#[test]
fn transparent_source_garbage_rgb_is_excluded_with_seam() {
    let images = vec![
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([128, 128, 128, 255]),
        )),
        f10_transparent_square_source(),
    ];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
    let params = f10_params(BlendMode::Feather, SeamEnable::On);
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let img = out.into_image_rgba8().unwrap();
    assert_eq!(
        f10_count_magenta(&img),
        0,
        "alpha-0 garbage RGB must never reach the seam-mode composite"
    );
}

/// Regression pin: a fully-opaque RGBA render is byte-identical to the same
/// content supplied WITHOUT an alpha channel (the alpha multiply is an
/// exact ×1.0).
#[test]
fn fully_opaque_render_is_byte_identical_to_alpha_free_input() {
    let mut rgb_a = image::RgbImage::new(64, 32);
    let mut rgb_b = image::RgbImage::new(64, 32);
    for (x, y, p) in rgb_a.enumerate_pixels_mut() {
        let v = ((x * 7 + y * 13) % 251) as u8;
        *p = image::Rgb([v, 255 - v, (v / 2) + 40]);
    }
    for (x, y, p) in rgb_b.enumerate_pixels_mut() {
        let v = ((x * 3 + y * 29) % 244) as u8;
        *p = image::Rgb([255 - v, (v / 3) + 30, v]);
    }
    let rgba = |img: &image::RgbImage| {
        DynamicImage::ImageRgba8(image::RgbaImage::from_fn(
            img.width(),
            img.height(),
            |x, y| {
                let c = img.get_pixel(x, y).0;
                image::Rgba([c[0], c[1], c[2], 255])
            },
        ))
    };
    let images_rgb = vec![
        DynamicImage::ImageRgb8(rgb_a.clone()),
        DynamicImage::ImageRgb8(rgb_b.clone()),
    ];
    let images_rgba = vec![rgba(&rgb_a), rgba(&rgb_b)];
    let cameras = vec![cam_yaw(0.0, 60.0), cam_yaw(0.6, 60.0)];

    for blend in [BlendMode::Feather, BlendMode::Multiband] {
        let params = f10_params(blend, SeamEnable::Off);
        let mut out_rgb = InMemoryTiledOutput::default();
        let mut out_rgba = InMemoryTiledOutput::default();
        for (images, out) in [(&images_rgb, &mut out_rgb), (&images_rgba, &mut out_rgba)] {
            render_quality_to_output(
                images,
                &cameras,
                &params.editor,
                &params.masks,
                &params,
                out,
                None,
                None,
                None,
            )
            .unwrap();
        }
        let a = out_rgb.into_image_rgba8().unwrap();
        let b = out_rgba.into_image_rgba8().unwrap();
        assert_eq!(
            a.as_raw(),
            b.as_raw(),
            "opaque alpha channel must be byte-identical to no alpha (blend={blend:?})"
        );
    }
}

/// Complementary alpha: where one image's alpha is 0 (garbage RGB
/// underneath), the other image's real sample fills the pixel — no hole
/// where at least one valid sample exists, no garbage either. The two
/// images share one camera and split the frame's alpha coverage down the
/// middle; a fully-opaque control render with the same geometry pins the
/// set of pixels that have valid geometric coverage, and the
/// complementary-alpha render must be opaque on (almost exactly) that
/// set.
#[test]
fn complementary_alpha_overlap_fills_from_valid_samples() {
    let a_ctrl = image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 60, 60, 255]));
    let b_ctrl = image::RgbaImage::from_pixel(64, 32, image::Rgba([60, 200, 60, 255]));
    let mut a = a_ctrl.clone();
    let mut b = b_ctrl.clone();
    for y in 0..32 {
        for x in 32..64 {
            // A transparent on its right half, B transparent on its left
            // half — garbage magenta under every transparent texel.
            a.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
            b.put_pixel(x - 32, y, image::Rgba([255, 0, 255, 0]));
        }
    }
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];
    let params = f10_params(BlendMode::Feather, SeamEnable::Off);
    let render = |images: &[DynamicImage]| {
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        out.into_image_rgba8().unwrap()
    };
    let control = render(&[
        DynamicImage::ImageRgba8(a_ctrl),
        DynamicImage::ImageRgba8(b_ctrl),
    ]);
    let img = render(&[DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)]);
    assert_eq!(f10_count_magenta(&img), 0, "garbage RGB must not bleed");
    // Opaque-pixel sets: the complementary render covers a subset of the
    // control (weights are scaled by alpha <= 1) and misses at most the
    // one-texel boundary band where BOTH alphas are partial and the
    // feather weight is at the 1e-6 coverage floor (a few rim pixels).
    let mut test_only = 0usize;
    let mut control_only = 0usize;
    let mut control_opaque = 0usize;
    for (pt, pc) in img.pixels().zip(control.pixels()) {
        let t = pt.0[3] == 255;
        let c = pc.0[3] == 255;
        if c {
            control_opaque += 1;
        }
        if t && !c {
            test_only += 1;
        }
        if c && !t {
            control_only += 1;
        }
    }
    assert!(control_opaque > 0, "control must cover something");
    assert_eq!(test_only, 0, "alpha must not create coverage");
    assert!(
        control_only <= 8,
        "complementary alpha must fill every pixel with a valid sample \
         (control-only holes: {control_only})"
    );
}

/// Sole-contributor partial alpha renders at FULL color (weights-only
/// model: alpha is ownership in overlaps, not brightness — the same
/// semantics the RGB masks have), and alpha-0 regions of a lone source
/// become transparent holes.
#[test]
fn partial_alpha_sole_contributor_renders_full_color_and_zero_alpha_is_hole() {
    // One image: uniform semi-transparent (alpha 128) red on the left
    // half, alpha-0 garbage on the right half.
    let mut img_src = image::RgbaImage::new(64, 32);
    for y in 0..32 {
        for x in 0..64 {
            if x < 32 {
                img_src.put_pixel(x, y, image::Rgba([220, 40, 40, 128]));
            } else {
                img_src.put_pixel(x, y, image::Rgba([255, 0, 255, 0]));
            }
        }
    }
    let images = vec![DynamicImage::ImageRgba8(img_src)];
    let cameras = vec![cam_yaw(0.0, 50.0)];
    let mut params = f10_params(BlendMode::Feather, SeamEnable::Off);
    // Narrow canvas so the single camera covers (most of) it.
    params.editor.output_width = 97;
    params.editor.output_height = 49;
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let img = out.into_image_rgba8().unwrap();
    assert_eq!(
        f10_count_magenta(&img),
        0,
        "alpha-0 garbage RGB must never render"
    );
    // Every covered pixel renders the source's full color (normalized
    // weights), whether its alpha was 128 or 255; only genuinely
    // uncovered pixels stay transparent.
    let mut covered = 0usize;
    let mut full_color = 0usize;
    for p in img.pixels() {
        if p.0[3] == 255 {
            covered += 1;
            // Red-dominant within encode tolerance of (220,40,40).
            if p.0[0] >= 200 && p.0[1] <= 70 && p.0[2] <= 70 {
                full_color += 1;
            }
        }
    }
    assert!(covered > 0, "expected covered pixels");
    assert_eq!(
        full_color, covered,
        "sole contributors render at full color regardless of alpha"
    );
}

/// Mask + alpha compose: a red mask excludes where alpha would not (and
/// vice versa); the pixel is excluded when EITHER excludes it.
#[test]
fn mask_and_alpha_compose() {
    let images = vec![
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([128, 128, 128, 255]),
        )),
        f10_transparent_square_source(),
    ];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
    let mut params = f10_params(BlendMode::Feather, SeamEnable::Off);
    // Fully red-mask image B: transparent mode skips its samples
    // entirely — the render must equal image A alone.
    let mask = crate::render::MaskImage {
        width: 64,
        height: 32,
        values: vec![255; 64 * 32 * 3],
    };
    let mut masks = BTreeMap::new();
    masks.insert(1u32, mask);
    params.masks = masks;
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let img = out.into_image_rgba8().unwrap();
    assert_eq!(
        f10_count_magenta(&img),
        0,
        "fully masked image contributes nothing"
    );
    // Masked-out B means the transparent square now shows image A's gray
    // (the only remaining contributor) — every non-hole pixel in the
    // square region is gray.
    let mut gray = 0usize;
    let mut checked = 0usize;
    for p in img.pixels() {
        if p.0[3] == 255 {
            checked += 1;
            if p.0[0] == 128 && p.0[1] == 128 && p.0[2] == 128 {
                gray += 1;
            }
        }
    }
    assert!(checked > 0);
    assert_eq!(gray, checked, "image A alone must cover the panorama");
}

/// Wide sources (RGB16) take the same alpha-coverage path: garbage RGB
/// under u16 alpha 0 never renders.
#[test]
fn transparent_source_garbage_rgb_is_excluded_rgb16() {
    let mut b =
        crate::sample::Rgba16Buf::from_pixel(64, 32, image::Rgba([0, u16::MAX, 0, u16::MAX]));
    for y in 8..24 {
        for x in 16..48 {
            b.put_pixel(x, y, image::Rgba([u16::MAX, 0, u16::MAX, 0]));
        }
    }
    let images = vec![
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([128, 128, 128, 255]),
        )),
        DynamicImage::ImageRgba16(b),
    ];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
    let params = f10_params(BlendMode::Feather, SeamEnable::Off);
    let mut out = crate::render::InMemoryTiledOutputRgb16::default();
    crate::final_render_quality::render_quality_to_output_rgb16(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let (_w, _h, buf) = out.into_rgb16().unwrap();
    // RGB16 output has no alpha channel here; count magenta-ish pixels
    // (r and b clearly above g) — only a garbage blend produces them.
    let contaminated = buf
        .chunks(3)
        .filter(|c| {
            i32::from(c[0]) > i32::from(c[1]) + 20 && i32::from(c[2]) > i32::from(c[1]) + 20
        })
        .count();
    assert_eq!(
        contaminated, 0,
        "alpha-0 garbage RGB must never render (rgb16)"
    );
}

#[test]
fn feather_radius_widens_seam_transition() {
    fn params_with_radius(radius: u16) -> QualityRenderParams {
        QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 513,
                output_height: 257,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 128,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            // Seam ON (owner weights + the 8px crossfade): the feather
            // radius genuinely widens the crossfade inside the overlap,
            // where both images hold samples. (The historical seam-off
            // variant of this test measured its widening through the
            // zero-fill black-bleed artifact the fix removes: with
            // smooth ramp weights the softened spread is clipped to each
            // image's sampled coverage and the seam-off band is
            // unchanged — see `feather_softening_never_bleeds_black`.)
            seam: SeamEnable::On,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_level: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Feather,
            multiband_levels: None,
            feather_radius: radius,
            exposure_fusion: false,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        }
    }

    let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([255, 0, 0, 255]),
    ));
    let green = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([0, 255, 0, 255]),
    ));
    let images = vec![red, green];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];

    let out_w = 513u32;
    let out_h = 257u32;
    let split_x = 276u32;
    let labels = (0..out_h)
        .flat_map(|_| (0..out_w).map(move |x| if x < split_x { 0u16 } else { 1u16 }))
        .collect::<Vec<u16>>();
    let seam = crate::seam::SeamMap::LabelMap {
        width: out_w,
        height: out_h,
        labels,
    };

    fn mixed_columns(img: &DynamicImage, y: u32) -> (usize, bool) {
        let mut n = 0;
        let mut saw_blend = false;
        for x in 0..img.width() {
            let p = img.get_pixel(x, y).0;
            let pure_red = p[0] == 255 && p[1] == 0;
            let pure_green = p[0] == 0 && p[1] == 255;
            let black = p[0] == 0 && p[1] == 0;
            if !pure_red && !pure_green && !black {
                n += 1;
                if p[0] > 0 && p[1] > 0 {
                    saw_blend = true;
                }
            }
        }
        (n, saw_blend)
    }

    let render = |params: &QualityRenderParams| -> DynamicImage {
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            params,
            &mut out,
            None,
            Some(&seam),
            None,
        )
        .unwrap();
        DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap())
    };

    let sharp = render(&params_with_radius(0));
    let soft = render(&params_with_radius(8));
    let sample_y = sharp.height() / 2;
    let (band_sharp, _) = mixed_columns(&sharp, sample_y);
    let (band_soft, saw_blend) = mixed_columns(&soft, sample_y);
    assert!(
        band_soft > band_sharp + 8,
        "band_sharp={band_sharp} band_soft={band_soft}, expected radius to widen transition"
    );
    assert!(
        saw_blend,
        "expected intermediate colors with feather radius"
    );
}

#[test]
fn exposure_fusion_score_shifts_overlap_toward_well_exposed_image() {
    fn params_with_fusion(exposure_fusion: bool) -> QualityRenderParams {
        QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 513,
                output_height: 257,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 128,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_level: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Feather,
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        }
    }

    fn solid_gray(gray: u8) -> DynamicImage {
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            128,
            64,
            image::Rgba([gray, gray, gray, 255]),
        ))
    }

    fn render_two_exposures(images: &[DynamicImage], params: &QualityRenderParams) -> DynamicImage {
        let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.5, 50.0)];
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            images,
            &cameras,
            &params.editor,
            &params.masks,
            params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap())
    }

    // Equal exposures: the recipe's weights are equal, so the fused
    // value is the input pushed through the operator's coarse
    // amplification — the level-2 mean gain γ=1.313 with vanishing
    // excursion — and the 0.925 code-space gain: gray 128 encodes to
    // ~0.502 and the fused output is srgb_u8(decode(0.925·1.313·0.502))
    // ≈ 155 (vs 128 fusion-off). Pins the multi-res operator as
    // render-visible even on perfectly matched inputs (×1.215
    // effective coarse gain).
    let equal = [solid_gray(128), solid_gray(128)];
    let off_equal = render_two_exposures(&equal, &params_with_fusion(false));
    let on_equal = render_two_exposures(&equal, &params_with_fusion(true));
    let ye = off_equal.height() / 2;
    let covered_equal: Vec<u32> = (0..off_equal.width())
        .filter(|&x| off_equal.get_pixel(x, ye).0[3] == 255)
        .collect();
    let eq_x = covered_equal[covered_equal.len() / 2];
    assert_eq!(off_equal.get_pixel(eq_x, ye).0[0], 128);
    let on_equal_code = on_equal.get_pixel(eq_x, ye).0[0];
    assert!(
        (i32::from(on_equal_code) - 155).abs() <= 2,
        "equal-input fusion must apply the 0.925 code-space gain on the γ-amplified \
         coarse mean: got {on_equal_code}, expected ≈155"
    );

    // Blown white stays white: the output gain must not cap it at 0.925.
    let white = [solid_gray(255), solid_gray(255)];
    let on_white = render_two_exposures(&white, &params_with_fusion(true));
    assert_eq!(on_white.get_pixel(eq_x, ye).0, [255; 4]);

    // Unequal exposures (gray 64 vs 200): the recipe's Gaussian runs on
    // sRGB-ENCODED luma centered at 0.5 ≈ mid-gray, so the fused
    // overlap must move TOWARD mid-gray (128) relative to the brighter
    // source's raw pass-through.
    let unequal = [solid_gray(64), solid_gray(200)];
    let off = render_two_exposures(&unequal, &params_with_fusion(false));
    let on = render_two_exposures(&unequal, &params_with_fusion(true));
    let y = off.height() / 2;
    let mut differing = 0usize;
    for x in 0..off.width() {
        if off.get_pixel(x, y).0 != on.get_pixel(x, y).0 {
            differing += 1;
        }
    }
    assert!(differing > 0, "expected fusion to move overlap pixels");
    // Sample deep inside the overlap (the operator's pyramid needs
    // ~30 px of context; the 128-px fixture keeps the midpoint ≥40 px
    // from the content boundary).
    let overlap_x = covered_equal[covered_equal.len() / 2] as usize;
    let baseline = off.get_pixel(overlap_x as u32, y).0;
    let fused = on.get_pixel(overlap_x as u32, y).0;
    assert_ne!(baseline, fused, "overlap pixel unchanged");
    // The per-pixel contract pulls the mix toward mid gray; the
    // operator's coarse gain (×1.215 net) then amplifies it — the net
    // result sits ABOVE the linear blend baseline here but still
    // clearly below the brighter source's 200 pass-through and far
    // from it (the encoded-space well-exposedness pull).
    let d_mid_fused = (fused[0] as i32 - 128).abs();
    let d_mid_bright = (200i32 - 128).abs();
    assert!(
        d_mid_fused < d_mid_bright,
        "fused overlap must stay well inside the blown pass-through: \
         baseline={baseline:?} fused={fused:?}"
    );
    assert!(
        (fused[0] as i32 - 162).abs() <= 5,
        "flat 64/200 pair must land at the analytic γ-amplified contract mix \
         (≈162): got {}",
        fused[0]
    );
}

/// Fusion-single (`exposurefusesinglebrackets`) render-level
/// behavior: on a lone image with a blown-highlight half and a
/// crushed-shadow half, the ±1 EV variant fusing pulls both halves
/// toward their better-exposed copies (then the pinned operator's
/// coarse gain amplifies the composite); the mode must be inert when
/// exposure fusion is off; and the default recipe stays GPU
/// parity-eligible with fusion-single on (the pinned-port fusion
/// kernels take the fused variant tiles like any other blend input).
#[test]
fn fusion_single_recovers_shadows_and_highlights_and_is_inert_without_fusion() {
    fn params_with(exposure_fusion: bool, single: bool) -> QualityRenderParams {
        QualityRenderParams {
            render_threads: default_render_threads(),
            ba_backend: crate::ba_backend::BaBackend::Noop,
            editor: crate::panorama::EditorState {
                global_yaw_deg: 0.0,
                global_pitch_deg: 0.0,
                global_roll_deg: 0.0,
                projection: Projection::Spherical,
                projection_settings: Default::default(),
                crop_rect: None,
                view_offset_u: 0.0,
                view_offset_v: 0.0,
                output_width: 513,
                output_height: 257,
                rectilinear_hfov_deg: Some(90.0),
            },
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: 128,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::Off,
            seam_mode: SeamMode::Simple,
            seam_align: false,
            seam_level: false,
            seam_params: crate::seam::SeamParams::default(),
            priorities: None,
            blend_priorities: None,
            blend: BlendMode::Feather,
            multiband_levels: None,
            feather_radius: 0,
            exposure_fusion,
            exposure_fusion_single: single,
            exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
            zero_overlap: false,
            color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: crate::color::ViewTransform::None,
            localwarp: None,
            hole_fill: crate::fill::HoleFillParams::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
            dither: crate::dither::DitherMode::Off,
        }
    }

    // One image: left half blown-ish (gray 210 ≈ 0.64 linear, the -1EV
    // copy lands near mid gray), right half crushed (gray 100 ≈ 0.127
    // linear, the +1EV copy lands near mid gray). 192 px wide so the
    // probe points (1/4 and 3/4 of the covered span) sit ≥40 px from
    // the content boundary and the half split — the multi-res pyramid
    // needs ~30 px of context.
    let mut img = image::RgbaImage::new(192, 96);
    for (x, _y, px) in img.enumerate_pixels_mut() {
        let v = if x < 96 { 210u8 } else { 100u8 };
        *px = image::Rgba([v, v, v, 255]);
    }
    let images = vec![DynamicImage::ImageRgba8(img)];
    let cameras = vec![cam_yaw(0.0, 50.0)];
    let render = |params: &QualityRenderParams| {
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            params,
            &mut out,
            None,
            None,
            None,
        )
        .unwrap();
        DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap())
    };

    // GPU gate: the default recipe is parity-eligible (both with and
    // without fusion-single — the pinned-port fusion kernels take the
    // fused variant tiles like any other blend input); fusion-off
    // remains eligible.
    assert!(params_with(true, false).fusion_gpu_parity());
    assert!(params_with(true, true).fusion_gpu_parity());
    assert!(params_with(false, true).fusion_gpu_parity());

    // Inert without fusion: identical bytes with the modifier on or off.
    let plain = render(&params_with(false, false));
    let plain_single = render(&params_with(false, true));
    assert_eq!(plain.as_bytes(), plain_single.as_bytes());

    let base = render(&params_with(true, false));
    let fused = render(&params_with(true, true));
    let y = base.height() / 2;
    // The lone camera's footprint is centered in the output; find the
    // covered span on the sample row and probe its interior left (blown
    // image half) and right (crushed image half).
    let covered: Vec<usize> = (0..base.width() as usize)
        .filter(|&x| base.get_pixel(x as u32, y).0[3] == 255)
        .collect();
    assert!(!covered.is_empty(), "expected covered output pixels");
    let blown_x = covered[covered.len() / 4];
    let crushed_x = covered[3 * covered.len() / 4];
    let blown_base = base.get_pixel(blown_x as u32, y).0[0];
    let blown_fused = fused.get_pixel(blown_x as u32, y).0[0];
    let crushed_base = base.get_pixel(crushed_x as u32, y).0[0];
    let crushed_fused = fused.get_pixel(crushed_x as u32, y).0[0];
    // The variant collapse pulls the blown half's composite to
    // enc ≈ 0.696 (toward its -1EV copy) and the crushed half to
    // enc ≈ 0.451 (toward its +1EV copy); the operator's coarse gain
    // then multiplies both by 0.925·1.313 ≈ 1.215. The crushed half
    // lands at ≈ 140 (lifted, still short of its +1EV target); the
    // blown half's amplified composite lands at ≈ 215 — slightly ABOVE
    // the 210 parent (the coarse amplification overshoots the
    // well-exposed mix). Both moves are
    // the analytic single-candidate values (k=1: fused = 0.925·γ·code).
    assert!(
        (i32::from(blown_fused) - 215).abs() <= 3,
        "blown half must land at the analytic γ-amplified composite (≈215): \
         base={blown_base} fused={blown_fused}"
    );
    assert!(
        blown_fused > 128,
        "blown half must not fuse past the mid-gray target: fused={blown_fused}"
    );
    assert!(
        (i32::from(crushed_fused) - 140).abs() <= 3,
        "crushed half must land at the analytic γ-amplified composite (≈140): \
         base={crushed_base} fused={crushed_fused}"
    );
    assert!(
        crushed_fused < 160,
        "crushed half must not overshoot: fused={crushed_fused}"
    );
    // Both moves must be material (fusion actually changed pixels).
    assert!((blown_base as i32 - blown_fused as i32).abs() > 4);
    assert!((crushed_base as i32 - crushed_fused as i32).abs() > 4);
}

/// QualityRenderParams for the fusion render-level tests (default
/// recipe / `ExposureWeighted`): feather blend, seam off, fusion on with the
/// requested algorithm (mirrors the fusion-single test's params
/// builder).
fn fusion_arm_test_params(algorithm: crate::blend::score::FusionAlgorithm) -> QualityRenderParams {
    QualityRenderParams {
        render_threads: default_render_threads(),
        ba_backend: crate::ba_backend::BaBackend::Noop,
        editor: crate::panorama::EditorState {
            global_yaw_deg: 0.0,
            global_pitch_deg: 0.0,
            global_roll_deg: 0.0,
            projection: Projection::Spherical,
            projection_settings: Default::default(),
            crop_rect: None,
            view_offset_u: 0.0,
            view_offset_v: 0.0,
            output_width: 513,
            output_height: 257,
            rectilinear_hfov_deg: Some(90.0),
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 128,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: crate::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Feather,
        multiband_levels: None,
        feather_radius: 0,
        exposure_fusion: true,
        exposure_fusion_single: false,
        exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: algorithm,
        zero_overlap: false,
        color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
        view_transform: crate::color::ViewTransform::None,
        localwarp: None,
        hole_fill: crate::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
        dither: crate::dither::DitherMode::Off,
    }
}

/// `ExposureWeighted` render-level behavior: on a
/// flat two-shot bracket pair the fused output must equal
/// `srgb_encode(0.730 · Σw·I/Σw)` with `w = exp(0.890 · L)` — i.e. the
/// pure exposure-weight mix scaled by the arm's linear-light output
/// gain — and the Default arm on the same brackets must land elsewhere
/// (the slot actually switches). The GPU blend gate must still refuse
/// the arm (CPU-only; the default recipe is the parity-eligible one).
#[test]
fn exposure_weighted_arm_fuses_brackets_with_output_gain_and_refuses_gpu() {
    use crate::color::transfer::{linear_f32_to_srgb_u8, srgb_u8_to_linear_f32};

    // GPU gate: the compat arm has no GPU kernel and stays CPU-blend
    // (fusion-off parity checked on a throwaway params so the render
    // below keeps fusion on).
    let parity_probe =
        fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted);
    assert!(!parity_probe.fusion_gpu_parity());
    let mut fusion_off = parity_probe.clone();
    fusion_off.exposure_fusion = false;
    assert!(fusion_off.fusion_gpu_parity());
    let exposure_weighted_params =
        fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted);

    // Flat bracket pair, 4 EV apart in linear light: bright 160 —
    // deliberately AWAY from the arms' crossover near 190 (they agree
    // within a few codes there), so the slot-switch check below has margin
    // — dark = the same scene at /16 linear. Flat tiles make the
    // warp/resample a no-op, so the render must reproduce the analytic
    // fusion exactly.
    let bright_code = 160u8;
    let l_b = f64::from(srgb_u8_to_linear_f32(bright_code));
    let l_d = l_b / 16.0;
    let dark_code = linear_f32_to_srgb_u8(l_d as f32);
    let w_b = (crate::blend::score::EXPOSURE_WEIGHT_BETA * l_b).exp();
    let w_d = (crate::blend::score::EXPOSURE_WEIGHT_BETA * l_d).exp();
    let fused_lin =
        crate::blend::score::EXPOSURE_WEIGHT_GAIN * (w_b * l_b + w_d * l_d) / (w_b + w_d);
    let expected = linear_f32_to_srgb_u8(fused_lin as f32);

    let mk = |code: u8| {
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            64,
            32,
            image::Rgba([code, code, code, 255]),
        ))
    };
    let images = vec![mk(bright_code), mk(dark_code)];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &exposure_weighted_params.editor,
        &exposure_weighted_params.masks,
        &exposure_weighted_params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let rendered = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
    let y = rendered.height() / 2;
    let covered: Vec<usize> = (0..rendered.width() as usize)
        .filter(|&x| rendered.get_pixel(x as u32, y).0[3] == 255)
        .collect();
    assert!(!covered.is_empty(), "expected covered output pixels");
    for &x in &covered {
        let got = rendered.get_pixel(x as u32, y).0[0];
        assert!(
            (i32::from(got) - i32::from(expected)).abs() <= 1,
            "exposure-weighted output must match the analytic Σw·I/Σw × gain model: \
             x={x} got={got} expected={expected}"
        );
    }

    // The default fusion recipe on the same brackets must land clearly
    // elsewhere (the arms cross: the recipe's encoded-space Gaussian +
    // multi-res coarse gain vs the arm's linear mix × 0.730 — contract
    // §4.3). The default recipe is GPU parity-eligible (the pinned-port
    // fusion kernels); the arm is not.
    let default_params = fusion_arm_test_params(crate::blend::score::FusionAlgorithm::Default);
    assert!(default_params.fusion_gpu_parity());
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &default_params.editor,
        &default_params.masks,
        &default_params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let rendered_default = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
    let mid_x = covered[covered.len() / 2] as u32;
    let default_code = rendered_default.get_pixel(mid_x, y).0[0];
    let exposure_weighted_code = rendered.get_pixel(mid_x, y).0[0];
    assert!(
        (i32::from(default_code) - i32::from(exposure_weighted_code)).abs() > 10,
        "arms must disagree on the same brackets: default={default_code} exposure-weighted={exposure_weighted_code}"
    );
}

/// Default fusion recipe (per-pixel weights + the
/// multi-res operator) render-level behavior: the fusion
/// runs in gamma (code) space, and on a FLAT two-shot bracket pair the
/// output must equal the analytic operator value
/// `srgb_encode_u8(srgb_decode(0.925 · (γ·0.5·(v_b+v_d) +
/// s·(α−0.5)·(v_b−v_d))))` — the coarse band replaces the whole
/// pyramid on flat plates (all laplacian bands vanish), with
/// `α = w_b/(w_b+w_d)`, `w = Gaussian(code/255, σ) · (code/255 +
/// floor)^0.35` — and the `ExposureWeighted` arm on the same brackets must
/// land elsewhere (the slot actually switches). The default recipe is
/// GPU parity-eligible (`fusion_gpu_parity` true — the pinned-port
/// fusion kernels); the `ExposureWeighted` arm stays CPU-blend.
#[test]
fn default_fusion_fuses_in_code_space_multires_and_exposure_weighted_stays_on_cpu() {
    use crate::blend::fusion_multires::{FUSION_MULTIGRES_GAMMA2, FUSION_MULTIGRES_S2};
    use crate::blend::score::{DEFAULT_FUSION_CONTRAST_FLOOR, DEFAULT_FUSION_WC};
    use crate::color::transfer::{
        linear_f32_to_srgb_f32, linear_f32_to_srgb_u8, srgb_f32_to_linear_f32,
        srgb_u8_to_linear_f32,
    };

    // GPU gate: the default recipe is parity-eligible, the
    // `ExposureWeighted` arm and fusion-off (trivially) keep their own
    // eligibility as before.
    let parity_probe = fusion_arm_test_params(crate::blend::score::FusionAlgorithm::Default);
    assert!(parity_probe.fusion_gpu_parity());
    let mut fusion_off = parity_probe.clone();
    fusion_off.exposure_fusion = false;
    assert!(fusion_off.fusion_gpu_parity());
    assert!(
        !fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted)
            .fusion_gpu_parity()
    );
    let default_params = fusion_arm_test_params(crate::blend::score::FusionAlgorithm::Default);

    // Flat bracket pair, 4 EV apart in linear light (bright 160, away from
    // the arms' crossover near 190, so the slot-switch check has margin).
    // Flat tiles make the warp/resample a no-op, the box blur a
    // pass-through, and every laplacian band zero — the render must
    // reproduce the analytic coarse-band fusion exactly.
    let bright_code = 160u8;
    let l_b = f64::from(srgb_u8_to_linear_f32(bright_code));
    let l_d = l_b / 16.0;
    let dark_code = linear_f32_to_srgb_u8(l_d as f32);
    let v_b = f64::from(linear_f32_to_srgb_f32(l_b as f32));
    let v_d = f64::from(linear_f32_to_srgb_f32(l_d as f32));
    let sigma = crate::blend::score::WELL_EXPOSED_SIGMA;
    let gauss = |v: f64| (-(v - 0.5) * (v - 0.5) / (2.0 * sigma * sigma)).exp();
    let contrast = |v: f64| (v + DEFAULT_FUSION_CONTRAST_FLOOR).powf(DEFAULT_FUSION_WC);
    let w_b = gauss(v_b) * contrast(v_b);
    let w_d = gauss(v_d) * contrast(v_d);
    let alpha = w_b / (w_b + w_d);
    let fused_code = crate::blend::score::DEFAULT_FUSION_GAIN
        * (FUSION_MULTIGRES_GAMMA2 * 0.5 * (v_b + v_d)
            + FUSION_MULTIGRES_S2 * (alpha - 0.5) * (v_b - v_d));
    let expected = linear_f32_to_srgb_u8(srgb_f32_to_linear_f32(fused_code as f32));

    // 160 px wide so the interior sample window (center ±25%) stays
    // ≥40 px from the content boundary — the pyramid's ~30 px support.
    let mk = |code: u8| {
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            160,
            80,
            image::Rgba([code, code, code, 255]),
        ))
    };
    let images = vec![mk(bright_code), mk(dark_code)];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &default_params.editor,
        &default_params.masks,
        &default_params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let rendered = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
    let y = rendered.height() / 2;
    let covered: Vec<usize> = (0..rendered.width() as usize)
        .filter(|&x| rendered.get_pixel(x as u32, y).0[3] == 255)
        .collect();
    assert!(!covered.is_empty(), "expected covered output pixels");
    let center = covered.len() / 2;
    for &xi in &[(center / 2), center, (center + covered.len()) / 2] {
        let &x = &covered[xi.min(covered.len() - 1)];
        let got = rendered.get_pixel(x as u32, y).0[0];
        assert!(
            (i32::from(got) - i32::from(expected)).abs() <= 1,
            "default fused output must match the analytic coarse-band value: \
             x={x} got={got} expected={expected}"
        );
    }

    // Slot-switch pin: the `ExposureWeighted` arm on the same brackets must
    // reproduce ITS OWN analytic output exactly (linear-domain Σw·I/Σw
    // of the pure exposure weight, × the 0.730 linear-light gain) and
    // land clearly away from the default recipe.
    let exposure_weighted_params =
        fusion_arm_test_params(crate::blend::score::FusionAlgorithm::ExposureWeighted);
    assert!(!exposure_weighted_params.fusion_gpu_parity());
    let beta = crate::blend::score::EXPOSURE_WEIGHT_BETA;
    let g12 = crate::blend::score::EXPOSURE_WEIGHT_GAIN;
    let e_b = (beta * l_b).exp();
    let e_d = (beta * l_d).exp();
    let exposure_weighted_fused_lin = g12 * (e_b * l_b + e_d * l_d) / (e_b + e_d);
    let exposure_weighted_expected = linear_f32_to_srgb_u8(exposure_weighted_fused_lin as f32);
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &exposure_weighted_params.editor,
        &exposure_weighted_params.masks,
        &exposure_weighted_params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let rendered_exposure_weighted = DynamicImage::ImageRgba8(out.into_image_rgba8().unwrap());
    let mid_x = covered[covered.len() / 2] as u32;
    let exposure_weighted_code = rendered_exposure_weighted.get_pixel(mid_x, y).0[0];
    assert!(
        (i32::from(exposure_weighted_code) - i32::from(exposure_weighted_expected)).abs() <= 1,
        "exposure-weighted render must match its own analytic linear-gain fusion: \
         got={exposure_weighted_code} expected={exposure_weighted_expected}"
    );
    let default_code = rendered.get_pixel(mid_x, y).0[0];
    assert!(
        (i32::from(default_code) - i32::from(exposure_weighted_code)).abs() > 10,
        "algorithms must disagree on the same brackets: default={default_code} \
         exposure-weighted={exposure_weighted_code}"
    );
}

#[test]
fn raw_detail_two_pass_matches_single_pass_with_filters_and_threads() {
    // Two textured, overlapping views under the RAW-detail view (local
    // contrast). The filter's support (11 px) spans two 8 px tiles, so
    // pass B reads composite from tiles two cells away.
    let noise = |x: u32, y: u32, seed: u32| -> u8 {
        let mut v = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ seed;
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        (v & 0xFF) as u8
    };
    let image = |seed: u32| {
        DynamicImage::ImageRgb8(image::RgbImage::from_fn(256, 192, |x, y| {
            let n = noise(x / 3, y / 3, seed);
            let g = (x + y) as u8;
            image::Rgb([n / 2 + g / 2, n / 3 + 60, g / 2 + n / 4])
        }))
    };
    let images = vec![image(1), image(2)];
    let cameras = vec![cam_yaw(-0.35, 220.0), cam_yaw(0.35, 220.0)];
    let mut params = QualityRenderParams {
        render_threads: 4,
        ba_backend: crate::ba_backend::BaBackend::Noop,
        editor: crate::panorama::EditorState {
            projection: Projection::Spherical,
            output_width: 512,
            output_height: 256,
            ..Default::default()
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 8,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: crate::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(3),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
        view_transform: crate::color::ViewTransform::RawSdrDetail {
            gain_q8: 300,
            global_mix_q8: 128,
            shadow_display_q8: 20,
            compress_shadows: false,
            preserve_highlights: true,
        },
        localwarp: None,
        hole_fill: crate::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
        dither: crate::dither::DitherMode::Off,
    };
    assert_eq!(
        raw_detail_support(&params, raw_detail_radius(&params, &params.editor)),
        11
    );
    let render = |params: &QualityRenderParams,
                  filter: Option<&dyn Fn(u32, u32, u32, u32) -> bool>|
     -> Vec<u8> {
        let mut out = crate::render::InMemoryTiledOutput::default();
        match filter {
            Some(f) => render_quality_to_output_filtered(
                &images,
                &cameras,
                &params.editor,
                &params.masks,
                params,
                &mut out,
                None,
                None,
                None,
                f,
            ),
            None => render_quality_to_output(
                &images,
                &cameras,
                &params.editor,
                &params.masks,
                params,
                &mut out,
                None,
                None,
                None,
            ),
        }
        .unwrap();
        out.read_to_vec_rgba8().unwrap()
    };
    let two_pass = render(&params, None);
    DETAIL_FORCE_SINGLE_PASS.with(|c| c.set(true));
    let single_pass = render(&params, None);
    DETAIL_FORCE_SINGLE_PASS.with(|c| c.set(false));
    assert!(two_pass.chunks(4).filter(|p| p[3] != 0).count() > 5_000);
    assert!(
        two_pass == single_pass,
        "two-pass RAW detail must match the single pass"
    );

    params.render_threads = 1;
    assert!(
        render(&params, None) == two_pass,
        "sequential driver differs"
    );

    // A tile subset (resume/preview): written tiles match the full render.
    let filter = |x0: u32, y0: u32, _w: u32, _h: u32| (x0 / 8 + y0 / 8).is_multiple_of(7);
    params.render_threads = 4;
    let subset = render(&params, Some(&filter));
    let mut checked = 0;
    for y in 0..256u32 {
        for x in 0..512u32 {
            if filter(x / 8 * 8, y / 8 * 8, 8, 8) {
                let i = ((y * 512 + x) * 4) as usize;
                assert_eq!(&subset[i..i + 4], &two_pass[i..i + 4], "pixel ({x},{y})");
                checked += 1;
            }
        }
    }
    assert!(checked > 10_000);
}

#[test]
fn tile_filter_skips_unrequested_tiles_in_rgb16_renderer() {
    let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([255, 0, 0, 255]),
    ));
    let images = vec![img];
    let cameras = vec![cam_yaw(0.0, 50.0)];
    let params = QualityRenderParams {
        render_threads: default_render_threads(),
        ba_backend: crate::ba_backend::BaBackend::Noop,
        editor: crate::panorama::EditorState {
            projection: Projection::Spherical,
            output_width: 64,
            output_height: 32,
            rectilinear_hfov_deg: Some(90.0),
            ..Default::default()
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 32,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: crate::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Feather,
        multiband_levels: None,
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
        view_transform: crate::color::ViewTransform::None,
        localwarp: None,
        hole_fill: crate::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
        dither: crate::dither::DitherMode::Off,
    };

    let mut out = RecordingRgb16Output::default();
    let filter = |x0: u32, y0: u32, _w: u32, _h: u32| x0 == 0 && y0 == 0;
    render_quality_to_output_rgb16_filtered(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
        &filter,
    )
    .unwrap();
    assert_eq!(out.writes.len(), 1);
    assert_eq!(out.writes[0], (0, 0, 32, 32));
}

#[test]
fn wide_input_precision_is_preserved_in_rgb16_and_f32_renders() {
    // A 16-bit horizontal gradient rendered with an identity camera mapping
    // onto an equally sized spherical canvas: output pixels land on exact
    // input pixels, so the rgb16/f32 outputs must reproduce the 16-bit
    // input values instead of quantizing through an 8-bit copy.
    let w = 64u32;
    let h = 32u32;
    let input_at = |x: u32| -> u16 { (((x as u64) * 65535) / (w as u64 - 1)) as u16 };
    let mut grad = crate::sample::Rgb16Buf::new(w, h);
    for x in 0..w {
        for y in 0..h {
            let v = input_at(x);
            grad.put_pixel(x, y, image::Rgb([v, v, v]));
        }
    }
    let images = vec![DynamicImage::ImageRgb16(grad)];
    // Rectilinear output at hfov=90 with focal=(w-1)/2 maps output pixels
    // 1:1 onto input pixels (projection and pinhole cancel exactly).
    let cameras = vec![cam_yaw(0.0, (w as f64 - 1.0) / 2.0)];
    let params = QualityRenderParams {
        render_threads: default_render_threads(),
        ba_backend: crate::ba_backend::BaBackend::Noop,
        editor: crate::panorama::EditorState {
            projection: Projection::Rectilinear,
            output_width: w,
            output_height: h,
            rectilinear_hfov_deg: Some(90.0),
            ..Default::default()
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 32,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: crate::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Feather,
        multiband_levels: None,
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: crate::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: crate::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        // Linear decode + linear encode: the values round-trip exactly.
        color_policy: crate::color::ColorPolicy::with_strings("linear-srgb", "linear", "linear"),
        view_transform: crate::color::ViewTransform::None,
        localwarp: None,
        hole_fill: crate::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: crate::hdr::ToneMapApplicationMode::Full,
        dither: crate::dither::DitherMode::Off,
    };

    // Skip the border ring: feather weight is zero at the outermost pixels.
    let interior = |x: u32, y: u32| x > 0 && x < w - 1 && y > 0 && y < h - 1;

    let mut out16 = crate::render::InMemoryTiledOutputRgb16::default();
    render_quality_to_output_rgb16(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out16,
        None,
        None,
        None,
    )
    .unwrap();
    let (ow, oh, buf16) = out16.into_rgb16().unwrap();
    assert_eq!((ow, oh), (w, h));
    let mut max_diff = 0u32;
    for y in 0..h {
        for x in 0..w {
            if !interior(x, y) {
                continue;
            }
            let got = buf16[((y as usize) * (w as usize) + (x as usize)) * 3];
            max_diff = max_diff.max(got.abs_diff(input_at(x)) as u32);
        }
    }
    assert!(
        max_diff <= 1,
        "rgb16 output drifted from the 16-bit input by {max_diff} lsb \
         (the u8-copy path drifts by up to ~128 lsb)"
    );

    let mut outf = crate::render::InMemoryTiledOutputRgbF32::default();
    render_quality_to_output_rgb_f32(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut outf,
        None,
        None,
        None,
    )
    .unwrap();
    let (_, _, buff) = outf.into_rgb_f32().unwrap();
    let mut max_fdiff = 0.0f32;
    for y in 0..h {
        for x in 0..w {
            if !interior(x, y) {
                continue;
            }
            let want = input_at(x) as f32 / 65535.0;
            let got = buff[((y as usize) * (w as usize) + (x as usize)) * 3];
            max_fdiff = max_fdiff.max((got - want).abs());
        }
    }
    assert!(
        max_fdiff < 1e-4,
        "f32 output drifted from the 16-bit input by {max_fdiff}"
    );
}
