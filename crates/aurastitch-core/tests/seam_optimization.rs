use aurastitch_core::final_render_quality::{
    render_quality_to_output, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::{
    panorama::EditorState,
    seam::{optimum::OptimumSeamFinder, SeamContext, SeamFinder, SeamMap, SeamParams},
    types::{CameraPose, Projection},
};
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use std::collections::BTreeMap;

fn cam_yaw(yaw_deg: f64, focal: f64) -> CameraPose {
    let yaw = yaw_deg.to_radians();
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
fn optimum_seam_finder_honors_priority() {
    let w = 64;
    let h = 32;
    // Two identical images, but we'll give one higher priority.
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 0, 0, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([0, 255, 0, 255])));
    let images = vec![img0, img1];

    // Both cameras pointing at the same spot.
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];

    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: w,
        output_height: h,
        ..Default::default()
    };

    let masks = BTreeMap::new();
    let gains = vec![Default::default(); 2];

    // Case 1: Equal priority, should pick image 0 (tie-break).
    let ctx1 = SeamContext {
        images: &images,
        cameras: &cameras,
        editor: &editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &masks,
        gains: &gains,
        priorities: Some(&[0, 0]),
        seam_params: Some(SeamParams {
            priority_weight: 10.0,
            smoothness_weight: 0.1,
            levels: 1,
            mincut_band: 0,
            precision_log2: 0,
            init: aurastitch_core::seam::SeamInit::Greedy,
            mask_seam_only: false,
        }),
        localwarp: None,
        deghost: None,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };
    let seam1 = OptimumSeamFinder.compute_seam(&ctx1).unwrap();
    assert_eq!(seam1.label_at(w / 2, h / 2), 0);

    // Case 2: Image 1 has higher priority.
    let ctx2 = SeamContext {
        images: &images,
        cameras: &cameras,
        editor: &editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &masks,
        gains: &gains,
        priorities: Some(&[0, 1]),
        seam_params: Some(SeamParams {
            priority_weight: 10.0,
            smoothness_weight: 0.1,
            levels: 1,
            mincut_band: 0,
            precision_log2: 0,
            init: aurastitch_core::seam::SeamInit::Greedy,
            mask_seam_only: false,
        }),
        localwarp: None,
        deghost: None,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };
    let seam2 = OptimumSeamFinder.compute_seam(&ctx2).unwrap();
    assert_eq!(seam2.label_at(w / 2, h / 2), 1);
}

#[test]
fn optimum_seam_finder_multi_res_produces_consistent_results() {
    let w = 128;
    let h = 64;
    // Create a pattern that forces a seam.
    let mut img0_raw = RgbaImage::new(w, h);
    for x in 0..w {
        for y in 0..h {
            img0_raw.put_pixel(x, y, Rgba([if x < w / 2 { 255 } else { 0 }, 0, 0, 255]));
        }
    }
    let mut img1_raw = RgbaImage::new(w, h);
    for x in 0..w {
        for y in 0..h {
            img1_raw.put_pixel(x, y, Rgba([if x >= w / 2 { 255 } else { 0 }, 0, 0, 255]));
        }
    }
    let images = vec![
        DynamicImage::ImageRgba8(img0_raw),
        DynamicImage::ImageRgba8(img1_raw),
    ];
    let cameras = vec![cam_yaw(-10.0, 100.0), cam_yaw(10.0, 100.0)];

    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: w,
        output_height: h,
        ..Default::default()
    };

    let masks = BTreeMap::new();
    let gains = vec![Default::default(); 2];

    // Run with 1 level.
    let ctx1 = SeamContext {
        images: &images,
        cameras: &cameras,
        editor: &editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &masks,
        gains: &gains,
        priorities: None,
        seam_params: Some(SeamParams {
            priority_weight: 1.0,
            smoothness_weight: 1.0,
            levels: 1,
            mincut_band: 0,
            precision_log2: 0,
            init: aurastitch_core::seam::SeamInit::Greedy,
            mask_seam_only: false,
        }),
        localwarp: None,
        deghost: None,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };
    let seam1 = OptimumSeamFinder.compute_seam(&ctx1).unwrap();

    // Run with 3 levels.
    let ctx2 = SeamContext {
        images: &images,
        cameras: &cameras,
        editor: &editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &masks,
        gains: &gains,
        priorities: None,
        seam_params: Some(SeamParams {
            priority_weight: 1.0,
            smoothness_weight: 1.0,
            levels: 3,
            mincut_band: 0,
            precision_log2: 0,
            init: aurastitch_core::seam::SeamInit::Greedy,
            mask_seam_only: false,
        }),
        localwarp: None,
        deghost: None,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };
    let seam2 = OptimumSeamFinder.compute_seam(&ctx2).unwrap();

    // Both should be valid.
    let (sw1, _sh1) = seam1.dimensions();
    let (sw2, _sh2) = seam2.dimensions();
    assert_eq!(sw1, w);
    assert_eq!(sw2, w);

    // We don't expect them to be identical, but both should have assigned pixels.
    let mut assigned1 = 0;
    let mut assigned2 = 0;
    for y in 0..h {
        for x in 0..w {
            if seam1.label_at(x, y) != u16::MAX {
                assigned1 += 1;
            }
            if seam2.label_at(x, y) != u16::MAX {
                assigned2 += 1;
            }
        }
    }
    assert!(assigned1 > 0);
    assert!(assigned2 > 0);
}

#[test]
fn quality_render_honors_zero_overlap_mode() {
    use aurastitch_core::render::InMemoryTiledOutput;

    let w = 64;
    let h = 32;
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 0, 0, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([0, 255, 0, 255])));
    let images = vec![img0, img1];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];

    let params = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: EditorState {
            projection: Projection::Spherical,
            output_width: w,
            output_height: h,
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
        seam_params: SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(1),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: true, // Should force seam and feathering (but hard cut).
        color_policy: aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            "srgb",
            "srgb",
        ),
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
        None,
        None,
    )
    .unwrap();

    let _result = out.into_image_rgba8().unwrap();
}

#[test]
fn test_draw_seam_overlay() {
    use aurastitch_core::seam::utils::{draw_seam_overlay, SeamOverlayMode};
    use aurastitch_core::seam::SeamMap;

    let w = 64;
    let h = 32;
    let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255])));

    // Create a simple seam map: left half is image 0, right half is image 1.
    let mut labels = vec![0u16; (w * h) as usize];
    for x in (w / 2)..w {
        for y in 0..h {
            labels[(y * w + x) as usize] = 1;
        }
    }
    let seam = SeamMap::LabelMap {
        width: w,
        height: h,
        labels,
    };

    // Test Regions mode.
    let mut img_regions = img.clone();
    draw_seam_overlay(&mut img_regions, &seam, SeamOverlayMode::Regions);

    // Check pixel in left half (should have red tint from colors[0])
    let p_left = img_regions.get_pixel(w / 4, h / 2).0;
    assert!(p_left[0] > 0);
    assert_eq!(p_left[1], 0);
    assert_eq!(p_left[2], 0);

    // Check pixel in right half (should have green tint from colors[1])
    let p_right = img_regions.get_pixel(3 * w / 4, h / 2).0;
    assert_eq!(p_right[0], 0);
    assert!(p_right[1] > 0);
    assert_eq!(p_right[2], 0);

    // Test Lines mode.
    let mut img_lines = img.clone();
    draw_seam_overlay(&mut img_lines, &seam, SeamOverlayMode::Lines);

    // Check boundary pixel (should be white)
    let p_boundary = img_lines.get_pixel(w / 2 - 1, h / 2).0;
    assert_eq!(p_boundary[0], 255);
    assert_eq!(p_boundary[1], 255);
    assert_eq!(p_boundary[2], 255);
}

fn mincut_test_luma_at(img: &RgbaImage, x: i64, y: i64) -> f64 {
    let w = img.width() as i64;
    let h = img.height() as i64;
    let p = img
        .get_pixel(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32)
        .0;
    0.2126 * p[0] as f64 / 255.0 + 0.7152 * p[1] as f64 / 255.0 + 0.0722 * p[2] as f64 / 255.0
}

fn mincut_test_boundary_cost(seam: &SeamMap, imgs: &[&RgbaImage]) -> f64 {
    let (sw, sh) = seam.dimensions();
    let mut total = 0.0;
    for y in 0..sh {
        for x in 0..sw {
            let l = seam.label_at(x, y);
            if l == u16::MAX {
                continue;
            }
            for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                if nx >= sw || ny >= sh {
                    continue;
                }
                let r = seam.label_at(nx, ny);
                if r == u16::MAX || r == l {
                    continue;
                }
                let la = l.min(r) as usize;
                let lb = l.max(r) as usize;
                if la >= imgs.len() || lb >= imgs.len() {
                    continue;
                }
                let a = mincut_test_luma_at(imgs[la], x as i64, y as i64);
                let b = mincut_test_luma_at(imgs[lb], nx as i64, ny as i64);
                total += (a - b).abs();
            }
        }
    }
    total
}

fn mincut_test_labels(seam: &SeamMap) -> Vec<u16> {
    match seam {
        SeamMap::LabelMap { labels, .. } => labels.clone(),
    }
}

fn mincut_test_deghost_cost(seam: &SeamMap, bias: &aurastitch_core::deghost::DeghostBias) -> f64 {
    let (sw, sh) = seam.dimensions();
    let mut total = 0.0;
    for y in 0..sh {
        for x in 0..sw {
            let l = seam.label_at(x, y);
            if l == u16::MAX {
                continue;
            }
            total += bias.bias_cost(l as usize, x, y) as f64;
        }
    }
    total
}

#[test]
fn mincut_band_moves_seam_off_high_gradient_wall() {
    let w = 256u32;
    let h = 128u32;
    let mut img0_raw = RgbaImage::new(w, h);
    let mut img1_raw = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let wall0 = (160..230).contains(&x);
            let wall1 = (70..120).contains(&x);
            let v0 = if wall0 {
                (((x * 7 + y * 13) % 64) * 4) as u8
            } else {
                128
            };
            let v1 = if wall1 {
                (((x * 11 + y * 5) % 64) * 4) as u8
            } else {
                128
            };
            img0_raw.put_pixel(x, y, Rgba([v0, v0, v0, 255]));
            img1_raw.put_pixel(x, y, Rgba([v1, v1, v1, 255]));
        }
    }
    let images = vec![
        DynamicImage::ImageRgba8(img0_raw.clone()),
        DynamicImage::ImageRgba8(img1_raw.clone()),
    ];
    let cameras = vec![cam_yaw(0.0, 100.0), cam_yaw(0.0, 100.0)];
    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: 128,
        output_height: 64,
        ..Default::default()
    };
    let masks = BTreeMap::new();
    let gains = vec![Default::default(); 2];

    let compute = |band: u32| -> SeamMap {
        let ctx = SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &masks,
            gains: &gains,
            priorities: None,
            seam_params: Some(SeamParams {
                priority_weight: 1.0,
                smoothness_weight: 0.01,
                levels: 1,
                mincut_band: band,
                precision_log2: 0,
                init: aurastitch_core::seam::SeamInit::Greedy,
                mask_seam_only: false,
            }),
            localwarp: None,
            deghost: None,
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        };
        OptimumSeamFinder.compute_seam(&ctx).unwrap()
    };

    let default_seam = compute(0);
    let mincut_seam = compute(8);

    assert_ne!(
        mincut_test_labels(&default_seam),
        mincut_test_labels(&mincut_seam),
        "mincut_band=8 must change the seam label map"
    );
    let cost_default = mincut_test_boundary_cost(&default_seam, &[&img0_raw, &img1_raw]);
    let cost_mincut = mincut_test_boundary_cost(&mincut_seam, &[&img0_raw, &img1_raw]);
    assert!(
        cost_mincut < cost_default,
        "mincut boundary cost {cost_mincut} must be lower than default {cost_default}"
    );
}

#[test]
fn mincut_band_respects_deghost_preferred_labels() {
    use aurastitch_core::deghost::{DeghostBias, DeghostMode, DeghostParams};

    let w = 256u32;
    let h = 128u32;
    let mut img0_raw = RgbaImage::new(w, h);
    let mut img1_raw = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let wall0 = (160..230).contains(&x);
            let wall1 = (70..120).contains(&x);
            let v0 = if wall0 {
                (((x * 7 + y * 13) % 64) * 4) as u8
            } else {
                128
            };
            let v1 = if wall1 {
                (((x * 11 + y * 5) % 64) * 4) as u8
            } else {
                128
            };
            img0_raw.put_pixel(x, y, Rgba([v0, v0, v0, 255]));
            img1_raw.put_pixel(x, y, Rgba([v1, v1, v1, 255]));
        }
    }
    let images = vec![
        DynamicImage::ImageRgba8(img0_raw.clone()),
        DynamicImage::ImageRgba8(img1_raw.clone()),
    ];
    let cameras = vec![cam_yaw(0.0, 100.0), cam_yaw(0.0, 100.0)];
    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: 128,
        output_height: 64,
        ..Default::default()
    };
    let masks = BTreeMap::new();
    let gains = vec![Default::default(); 2];

    let compute = |band: u32, bias: Option<&DeghostBias>| -> SeamMap {
        let ctx = SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &masks,
            gains: &gains,
            priorities: None,
            seam_params: Some(SeamParams {
                priority_weight: 1.0,
                smoothness_weight: 0.01,
                levels: 1,
                mincut_band: band,
                precision_log2: 0,
                init: aurastitch_core::seam::SeamInit::Greedy,
                mask_seam_only: false,
            }),
            localwarp: None,
            deghost: bias,
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        };
        OptimumSeamFinder.compute_seam(&ctx).unwrap()
    };

    let base_seam = compute(0, None);
    let base_labels = mincut_test_labels(&base_seam);

    let gw = 128usize;
    let gh = 64usize;
    let bias = DeghostBias {
        out_w: 128,
        out_h: 64,
        w: gw as u32,
        h: gh as u32,
        ghost: vec![1.0; gw * gh],
        preferred_label: base_labels.clone(),
        capture_pass: None,
        dev: vec![Vec::new(), Vec::new()],
        params: DeghostParams {
            enabled: true,
            mode: DeghostMode::Hard,
            bias_weight: 5000.0,
            ..Default::default()
        },
    };

    let default_seam = compute(0, Some(&bias));
    let mincut_seam = compute(8, Some(&bias));

    assert_eq!(
        mincut_test_labels(&default_seam),
        base_labels,
        "deghost-aware default pass must reproduce the base labeling"
    );
    assert_eq!(
        mincut_test_labels(&mincut_seam),
        base_labels,
        "mincut refinement must not flip deghost-preferred labels"
    );
    assert_eq!(
        mincut_test_deghost_cost(&mincut_seam, &bias),
        0.0,
        "deghost penalty of the mincut seam must stay zero"
    );
}
