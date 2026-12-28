//! Render-level dither tests (8-bit RGBA8 quantization boundary).

use std::collections::BTreeMap;

use image::DynamicImage;

use crate::photometric::exposure::{ExposureResult, ImageGain};
use crate::render::InMemoryTiledOutput;
use crate::types::{CameraPose, Projection};

use super::*;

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

fn gradient_source() -> DynamicImage {
    DynamicImage::ImageRgba8(image::RgbaImage::from_fn(64, 32, |x, y| {
        image::Rgba([
            (90 + (x * 60 / 63)) as u8,
            (100 + (y * 50 / 31)) as u8,
            (120 + ((x + y) * 30 / 94)) as u8,
            255,
        ])
    }))
}

fn dither_params(mode: crate::dither::DitherMode) -> QualityRenderParams {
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
            output_width: 97,
            output_height: 49,
            rectilinear_hfov_deg: Some(90.0),
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        // Deliberately small: several tiles per axis exercise the
        // tile-origin Bayer phase and the tile-local FS reset policy.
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
        dither: mode,
    }
}

fn render_gradient(mode: crate::dither::DitherMode) -> image::RgbaImage {
    let images = vec![gradient_source()];
    // Short focal = wide FOV on the sphere, so the gradient covers a
    // large share of the 97x49 output (dither must have pixels to act on).
    let cameras = vec![cam_yaw(0.0, 25.0)];
    let params = dither_params(mode);
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        Some(&ExposureResult {
            gains: vec![ImageGain::default()],
            warnings: Vec::new(),
            edges_used: Vec::new(),
        }),
        None,
        None,
    )
    .unwrap();
    out.into_image_rgba8().unwrap()
}

#[test]
fn dither_off_render_is_deterministic_and_dithered_differs() {
    let off_a = render_gradient(crate::dither::DitherMode::Off);
    let off_b = render_gradient(crate::dither::DitherMode::Off);
    assert_eq!(
        off_a.as_raw(),
        off_b.as_raw(),
        "Off render must be deterministic"
    );

    for (mode, max_step) in [
        (crate::dither::DitherMode::OrderedBayer8, 1u8),
        (crate::dither::DitherMode::FloydSteinberg, 2u8),
    ] {
        let a = render_gradient(mode);
        let b = render_gradient(mode);
        assert_eq!(
            a.as_raw(),
            b.as_raw(),
            "{mode:?} render must be deterministic"
        );
        assert_ne!(
            a.as_raw(),
            off_a.as_raw(),
            "{mode:?} must change dithered pixels vs Off"
        );

        let mut differing = 0usize;
        let mut max_diff = 0u8;
        for (pa, pb) in a.as_raw().iter().zip(off_a.as_raw().iter()) {
            let d = pa.abs_diff(*pb);
            if d > 0 {
                differing += 1;
            }
            max_diff = max_diff.max(d);
        }
        assert!(
            differing > 120,
            "{mode:?} changed too few pixels ({differing})"
        );
        assert!(
            max_diff <= max_step,
            "{mode:?} deviated by {max_diff} (expected <= {max_step})"
        );

        // Alpha (coverage) is never dithered.
        for (pa, pb) in a
            .as_raw()
            .iter()
            .skip(3)
            .step_by(4)
            .zip(off_a.as_raw().iter().skip(3).step_by(4))
        {
            assert_eq!(pa, pb, "alpha must be identical between Off and {mode:?}");
        }
    }
}
#[test]
fn tile_progress_callback_reports_monotone_completed_counts() {
    // ux-review follow-up: the render loop reports (completed, scheduled)
    // between chunk iterations. Observation only — the rendered pixels
    // must be identical with and without a reporter attached.
    use crate::render::InMemoryTiledOutput;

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
            output_width: 513,
            output_height: 257,
            rectilinear_hfov_deg: Some(90.0),
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 64,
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

    let mut reports: Vec<(usize, usize)> = Vec::new();
    let mut out_plain = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out_plain,
        None,
        None,
        None,
    )
    .unwrap();
    let plain = out_plain.into_image_rgba8().unwrap();

    let mut out = InMemoryTiledOutput::default();
    let mut diag = QualityRenderDiagnostics::default();
    {
        let mut report = |done: usize, total: usize| reports.push((done, total));
        render_quality_to_output_with_diagnostics(
            &images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            None,
            None,
            &mut diag,
            Some(&mut report),
        )
        .unwrap();
    }
    let tracked = out.into_image_rgba8().unwrap();

    assert!(
        !reports.is_empty(),
        "progress callback must fire at least once"
    );
    let total = reports[0].1;
    assert!(total > 0, "scheduled tile count must be positive");
    let mut last_done = 0usize;
    for (done, t) in &reports {
        assert_eq!(*t, total, "total must stay constant within one render");
        assert!(
            *done >= last_done,
            "completed count must be monotone: {reports:?}"
        );
        assert!(
            *done < total,
            "completion reports strictly precede the total"
        );
        last_done = *done;
    }
    // Pixel identity: attaching the reporter changes nothing.
    assert_eq!(plain.as_raw(), tracked.as_raw());
}
