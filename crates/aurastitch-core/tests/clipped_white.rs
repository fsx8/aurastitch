//! A frame whose sky is blown out keeps it white when its exposure gain is
//! below one, in every stage that applies gains, and the stages that compare
//! frames see the same white in all of them.

#[cfg(feature = "gpu")]
mod gpu_adapter;

use aurastitch_core::deghost::{
    compute_coherent_deghost_bias, gather_deghost_lumas, DeghostParams,
};
use aurastitch_core::final_render_quality::{
    render_quality_to_output, render_quality_to_output_rgb16, BlendMode, MaskBehavior,
    QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::patch::{Patch, PatchSource};
use aurastitch_core::photometric::exposure::{ExposureResult, ImageGain};
use aurastitch_core::photometric::vignetting::{VignettingParams, VignettingResult};
use aurastitch_core::render::{InMemoryTiledOutput, InMemoryTiledOutputRgb16};
use aurastitch_core::seam::{
    optimum::OptimumSeamFinder, SeamContext, SeamFinder, SeamMap, SeamParams,
};
use aurastitch_core::{
    panorama::{CropRect, EditorState},
    types::{CameraPose, Projection},
};
use image::{DynamicImage, Rgb, RgbImage, RgbaImage};
use std::collections::BTreeMap;

const W: u32 = 96;
const H: u32 = 64;
const GAIN: f32 = 0.6;

fn cam_yaw(yaw_deg: f64) -> CameraPose {
    let (s, c) = yaw_deg.to_radians().sin_cos();
    CameraPose {
        rotation: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: None,
    }
}

fn editor() -> EditorState {
    EditorState {
        projection: Projection::Spherical,
        output_width: 720,
        output_height: 360,
        ..Default::default()
    }
}

fn gains(values: &[f32]) -> Vec<ImageGain> {
    values
        .iter()
        .map(|&gain| ImageGain {
            gain_rgb: [gain; 3],
            enabled: true,
            group_id: None,
        })
        .collect()
}

fn exposure(values: &[f32]) -> ExposureResult {
    ExposureResult {
        gains: gains(values),
        warnings: Vec::new(),
        edges_used: Vec::new(),
    }
}

/// The scene at `exposure` times its real brightness: blown sky on top (at
/// least three times the clip level), textured ground below, seen by a camera
/// turned by `yaw_deg`.
fn frame(yaw_deg: f64, exposure: f32) -> DynamicImage {
    let mut img = RgbImage::new(W, H);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let value = if y < H / 2 {
            1.0
        } else {
            // A pattern fixed to the world, so overlapping frames agree.
            let azimuth = yaw_deg
                + ((f64::from(x) - f64::from(W - 1) / 2.0) / 100.0)
                    .atan()
                    .to_degrees();
            (0.2 + 0.05 * (azimuth * 0.7).sin() as f32) * exposure
        };
        *p = Rgb([aurastitch_core::color::transfer::linear_f32_to_srgb_u8(value); 3]);
    }
    DynamicImage::ImageRgb8(img)
}

fn params(blend: BlendMode, seam: SeamEnable) -> QualityRenderParams {
    QualityRenderParams {
        render_threads: 1,
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor(),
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
        seam_params: Default::default(),
        priorities: None,
        blend_priorities: None,
        blend,
        multiband_levels: Some(3),
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        color_policy: aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            "srgb",
            "srgb",
        ),
        view_transform: aurastitch_core::color::ViewTransform::None,
        localwarp: None,
        hole_fill: Default::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    }
}

fn render(
    images: &[DynamicImage],
    yaws: &[f64],
    gains: &[f32],
    params: &QualityRenderParams,
    seam: Option<&SeamMap>,
    vignetting: Option<&VignettingResult>,
) -> RgbaImage {
    let cameras: Vec<_> = yaws.iter().map(|&yaw| cam_yaw(yaw)).collect();
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        images,
        &cameras,
        &params.editor,
        &BTreeMap::new(),
        params,
        &mut out,
        Some(&exposure(gains)),
        seam,
        vignetting,
    )
    .unwrap();
    out.into_image_rgba8().unwrap()
}

/// Every opaque pixel well above the horizon.
fn sky(img: &RgbaImage) -> Vec<[u8; 3]> {
    let sky: Vec<_> = img
        .enumerate_pixels()
        .filter(|(_, y, p)| *y < img.height() / 2 - 8 && p.0[3] == 255)
        .map(|(_, _, p)| [p.0[0], p.0[1], p.0[2]])
        .collect();
    assert!(sky.len() > 1000);
    sky
}

#[test]
fn blown_sky_is_white_across_exposures_in_the_quality_render() {
    let images = [frame(-12.0, 1.0 / GAIN), frame(12.0, 1.0)];
    for blend in [BlendMode::Feather, BlendMode::Multiband] {
        let out = render(
            &images,
            &[-12.0, 12.0],
            &[GAIN, 1.0],
            &params(blend, SeamEnable::Off),
            None,
            None,
        );
        // The pyramid carries a trace of the ground into the sky, so compare
        // with the same scene taken at one exposure.
        let equal = render(
            &[frame(-12.0, 1.0), frame(12.0, 1.0)],
            &[-12.0, 12.0],
            &[1.0, 1.0],
            &params(blend, SeamEnable::Off),
            None,
            None,
        );
        let worst = sky(&out)
            .iter()
            .flatten()
            .zip(sky(&equal).iter().flatten())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "{blend:?}: {worst}");
        if blend == BlendMode::Feather {
            assert!(sky(&out).iter().all(|&p| p == [255; 3]));
        }
        // The ground keeps its plain gain.
        let row = out.height() / 2 + 30;
        for x in 0..out.width() {
            let (a, b) = (out.get_pixel(x, row).0, equal.get_pixel(x, row).0);
            assert!(a[0].abs_diff(b[0]) <= 2, "{blend:?} at {x}: {a:?} {b:?}");
        }
    }
}

#[test]
fn blown_sky_is_white_in_16_bit_renders_of_16_bit_sources() {
    let images = [frame(-12.0, 1.0 / GAIN), frame(12.0, 1.0)]
        .map(|f| DynamicImage::ImageRgb16(f.to_rgb16()));
    let cameras = [cam_yaw(-12.0), cam_yaw(12.0)];
    let params = params(BlendMode::Multiband, SeamEnable::Off);
    let mut out = InMemoryTiledOutputRgb16::default();
    render_quality_to_output_rgb16(
        &images,
        &cameras,
        &params.editor,
        &BTreeMap::new(),
        &params,
        &mut out,
        Some(&exposure(&[GAIN, 1.0])),
        None,
        None,
    )
    .unwrap();
    let (width, height, data) = out.into_rgb16().unwrap();
    // Straight up from the center of each frame.
    for yaw in [-12.0f64, 12.0] {
        let x = ((yaw / 360.0 + 0.5) * f64::from(width - 1)).round() as u32;
        let at = (((height / 2 - 12) * width + x) * 3) as usize;
        let p = &data[at..at + 3];
        assert!(p.iter().all(|&v| v >= 65500), "{yaw}: {p:?}");
    }
}

#[test]
fn vignetting_correction_leaves_no_halo_in_a_blown_sky() {
    let images = [frame(-12.0, 1.0 / GAIN), frame(12.0, 1.0)];
    let vignetting = VignettingResult {
        by_lens_group: BTreeMap::from([(
            "default".to_string(),
            VignettingParams {
                enabled: true,
                b1: -0.6,
                ..Default::default()
            },
        )]),
        image_lens_group_ids: vec!["default".to_string(); 2],
        warnings: Vec::new(),
    };
    let out = render(
        &images,
        &[-12.0, 12.0],
        &[GAIN, 1.0],
        &params(BlendMode::Feather, SeamEnable::Off),
        None,
        Some(&vignetting),
    );
    assert!(sky(&out).iter().all(|&p| p == [255; 3]));
}

#[test]
fn float_sources_keep_their_headroom_and_the_plain_gain() {
    let sky_level = 1.5f32;
    let image =
        DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(W, H, Rgb([sky_level; 3])));
    let out = render(
        &[image.clone(), image],
        &[0.0, 40.0],
        &[0.4, 1.0],
        &params(BlendMode::Feather, SeamEnable::Off),
        None,
        None,
    );
    let expected = aurastitch_core::color::transfer::linear_f32_to_srgb_u8(sky_level * 0.4);
    let p = out.get_pixel(out.width() / 2, out.height() / 2).0;
    assert_eq!([p[0], p[1], p[2]], [expected; 3]);
}

#[test]
fn a_patch_taken_from_a_blown_frame_is_white() {
    let images = [frame(-12.0, 1.0 / GAIN), frame(12.0, 1.0)];
    let mut params = params(BlendMode::Feather, SeamEnable::Off);
    let mut patch = Patch::new(
        "p".to_string(),
        "sky".to_string(),
        CropRect {
            x: 336,
            y: 150,
            width: 8,
            height: 8,
        },
        PatchSource::Image {
            image_id: 0,
            viewpoint_correction: false,
        },
    );
    patch.feather = 0.0;
    params.patches = vec![patch];
    let out = render(&images, &[-12.0, 12.0], &[GAIN, 1.0], &params, None, None);
    assert_eq!(out.get_pixel(340, 154).0, [255; 4]);
}

#[test]
fn single_source_views_and_layers_show_the_panorama_white() {
    let images = [frame(0.0, 1.0 / GAIN), frame(30.0, 1.0)];
    let cameras = [cam_yaw(0.0), cam_yaw(30.0)];
    let gains = gains(&[GAIN, 1.0]);
    let editor = editor();
    let view = aurastitch_core::render::render_single_source_rgba8_with_photometry(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        0,
        "z",
        Some(&gains),
        None,
    )
    .unwrap();
    let (x, y) = (editor.output_width / 2, editor.output_height / 2 - 12);
    assert_eq!(view.get_pixel(x, y).0, [255; 4]);

    let layer = aurastitch_core::export::layers::render_warped_layer_linear_rgba(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &gains,
        aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        None,
        "z",
        0,
        editor.output_width,
        editor.output_height,
    )
    .unwrap();
    let at = ((y * editor.output_width + x) * 4) as usize;
    assert_eq!(layer[at..at + 3], [1.0; 3]);

    let stack = aurastitch_core::stack::render_luma_stack(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &gains,
        None,
        1.0,
    )
    .unwrap();
    assert!((stack.luma[0][(y * stack.w + x) as usize] - 1.0).abs() < 1e-6);
}

#[test]
fn a_blown_sky_at_different_gains_is_not_motion() {
    // One of the frames is short enough to resolve the sky at 0.7.
    let resolved = {
        let mut img = frame(0.0, 1.0).to_rgb8();
        for (_, y, p) in img.enumerate_pixels_mut() {
            if y < H / 2 {
                *p = Rgb([aurastitch_core::color::transfer::linear_f32_to_srgb_u8(0.7); 3]);
            }
        }
        DynamicImage::ImageRgb8(img)
    };
    for third in [frame(0.0, 1.0), resolved] {
        check_no_motion(&[frame(0.0, 1.0 / GAIN), frame(0.0, 1.0 / GAIN), third]);
    }
}

fn check_no_motion(images: &[DynamicImage]) {
    let cameras = [cam_yaw(0.0), cam_yaw(0.0), cam_yaw(0.0)];
    let gains = gains(&[0.62, GAIN, 1.0]);
    let params = DeghostParams {
        enabled: true,
        ghost_res: 0.5,
        min_views: 3,
        ..Default::default()
    };
    let maps = gather_deghost_lumas(
        images,
        &cameras,
        &editor(),
        &BTreeMap::new(),
        &gains,
        None,
        &params,
        "z",
    )
    .unwrap()
    .unwrap();
    let above = ((maps.gh / 2 - 6) * maps.gw + maps.gw / 2) as usize;
    let seen: Vec<f32> = maps.lumas.iter().map(|l| l[above]).collect();
    assert!(seen.iter().all(|v| (v - seen[2]).abs() < 0.03), "{seen:?}");

    let bias = compute_coherent_deghost_bias(
        images,
        &cameras,
        &editor(),
        &BTreeMap::new(),
        &gains,
        None,
        &params,
        "z",
        aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        None,
    )
    .unwrap();
    assert!(bias.is_none(), "a still scene has no motion region");
}

/// Ownership of the panorama between two frames.
fn seam_labels(
    finder: &dyn SeamFinder,
    images: &[DynamicImage; 2],
    cameras: &[CameraPose; 2],
    gain: f32,
    seam_params: SeamParams,
) -> Vec<u16> {
    let ctx = SeamContext {
        images,
        cameras,
        editor: &editor(),
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &BTreeMap::new(),
        gains: &gains(&[gain, 1.0]),
        priorities: None,
        seam_params: Some(seam_params),
        localwarp: None,
        deghost: None,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };
    let SeamMap::LabelMap { labels, .. } = finder.compute_seam(&ctx).unwrap();
    labels
}

/// Two frames of blown sky show the same thing, so the seam between them is
/// free to run anywhere, whatever their exposures.
#[test]
fn an_exposure_difference_costs_no_seam_in_a_blown_sky() {
    let white = || DynamicImage::ImageRgb8(RgbImage::from_pixel(W, H, Rgb([255; 3])));
    let images = [white(), white()];
    let mut rolled = cam_yaw(8.0);
    rolled.rotation =
        aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(8.0, 0.0, 45.0).into();
    let cameras = [cam_yaw(-8.0), rolled];
    for mincut_band in [0, 16] {
        let labels = |gain| {
            let params = SeamParams {
                mincut_band,
                ..Default::default()
            };
            seam_labels(&OptimumSeamFinder, &images, &cameras, gain, params)
        };
        let moved = labels(GAIN)
            .iter()
            .zip(&labels(1.0))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(moved, 0, "min-cut band {mincut_band}");
    }
}

/// Ramps through the fade, clipped single channels, a tinted gain and
/// vignetting: the GPU warp has to land on the CPU reference.
#[cfg(feature = "gpu")]
#[test]
fn the_gpu_warp_keeps_clipped_white_like_the_cpu() {
    if !gpu_adapter::has_wgpu_adapter() {
        eprintln!("skipping: no wgpu adapter available");
        return;
    }
    let ramp = |tint: [f32; 3]| {
        DynamicImage::ImageRgba8(RgbaImage::from_fn(W, H, |x, y| {
            let v = 150.0 + 120.0 * x as f32 / W as f32;
            let c = if y < H / 2 {
                [v; 3]
            } else {
                tint.map(|t| v * t)
            };
            image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
        }))
    };
    let images = [ramp([1.0, 0.9, 0.5]), ramp([0.7, 0.9, 1.0])];
    let cameras = [cam_yaw(-12.0), cam_yaw(12.0)];
    let vignetting = VignettingResult {
        by_lens_group: BTreeMap::from([(
            "default".to_string(),
            VignettingParams {
                enabled: true,
                b1: -0.3,
                ..Default::default()
            },
        )]),
        image_lens_group_ids: vec!["default".to_string(); 2],
        warnings: Vec::new(),
    };
    let mut set = exposure(&[GAIN, 1.0]);
    set.gains[0].gain_rgb = [0.55, 0.6, 0.65];
    let render = |gpu: bool| {
        let mut params = params(BlendMode::Feather, SeamEnable::Off);
        params.gpu = gpu;
        let mut out = InMemoryTiledOutput::default();
        let mut diagnostics = Default::default();
        aurastitch_core::final_render_quality::render_quality_to_output_with_diagnostics(
            &images,
            &cameras,
            &params.editor,
            &BTreeMap::new(),
            &params,
            &mut out,
            Some(&set),
            None,
            Some(&vignetting),
            &mut diagnostics,
            None,
        )
        .unwrap();
        if gpu {
            let warp = diagnostics.gpu_warp.expect("gpu diagnostics");
            assert!(warp.used, "{:?}", warp.fallback_reason);
        }
        out.into_image_rgba8().unwrap()
    };
    let (cpu, gpu) = (render(false), render(true));
    let worst = cpu
        .as_raw()
        .iter()
        .zip(gpu.as_raw())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(worst <= 1, "largest difference {worst}");
}
