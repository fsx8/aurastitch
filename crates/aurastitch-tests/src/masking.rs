use aurastitch_core::final_render_quality::{
    render_quality_to_output, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::photometric::exposure::ImageGain;
use aurastitch_core::render::MaskImage;
use aurastitch_core::seam::optimum::OptimumSeamFinder;
use aurastitch_core::seam::{SeamContext, SeamFinder, SeamMap};
use aurastitch_core::types::{CameraPose, Projection};
use image::DynamicImage;
use std::collections::BTreeMap;

#[test]
fn test_red_mask_pushes_seams_away() {
    let w = 128;
    let h = 64;
    let img0 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        w,
        h,
        image::Rgba([255, 0, 0, 255]),
    ));
    let img1 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        w,
        h,
        image::Rgba([0, 255, 0, 255]),
    ));
    let images = vec![img0, img1];

    fn cam_yaw(yaw_deg: f64) -> CameraPose {
        let yaw = yaw_deg.to_radians();
        let (s, c) = yaw.sin_cos();
        let r = nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: 100.0,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    let cameras = vec![cam_yaw(-10.0), cam_yaw(10.0)];
    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: 256,
        output_height: 128,
        ..Default::default()
    };

    let mut ctx = SeamContext {
        images: &images,
        cameras: &cameras,
        editor: &editor,
        viewpoint_plane_axis: "z",
        parallax: None,
        masks: &BTreeMap::new(),
        gains: &vec![ImageGain::default(); 2],
        priorities: None,
        seam_params: None,
        localwarp: None,
        deghost: None,
        input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
        constraints: None,
    };

    let finder = OptimumSeamFinder;

    // Mask image 0 entirely with red (exclude).
    let mut mask0 = MaskImage::new_empty(w, h);
    mask0.values.fill(0);
    for i in 0..(w * h) {
        let idx = (i * 3) as usize;
        mask0.values[idx] = 255;
    }

    let mut masks = BTreeMap::new();
    masks.insert(0, mask0);
    ctx.masks = &masks;

    let seam = finder.compute_seam(&ctx).unwrap();
    let labels = match &seam {
        SeamMap::LabelMap { labels, .. } => labels,
    };

    let idx = 64 * 256 + 128;
    assert_ne!(labels[idx], 65535, "Should have a valid label at center");
    assert_eq!(
        labels[idx], 1,
        "Seam should prefer image 1 because image 0 is excluded"
    );

    // Now mask image 1 with red, image 0 with green.
    let mut mask1 = MaskImage::new_empty(w, h);
    for i in 0..(w * h) {
        let idx = (i * 3) as usize;
        mask1.values[idx] = 255;
    }
    let mut mask0_g = MaskImage::new_empty(w, h);
    for i in 0..(w * h) {
        let idx = (i * 3 + 1) as usize;
        mask0_g.values[idx] = 255;
    }
    let mut masks2 = BTreeMap::new();
    masks2.insert(0, mask0_g);
    masks2.insert(1, mask1);
    ctx.masks = &masks2;

    let seam2 = finder.compute_seam(&ctx).unwrap();
    let labels2 = match &seam2 {
        SeamMap::LabelMap { labels, .. } => labels,
    };
    assert_eq!(
        labels2[idx], 0,
        "Seam should prefer image 0 because image 1 is excluded and 0 is included"
    );
}

#[test]
fn test_mask_behavior_transparent_vs_seam_only() {
    let w = 64;
    let h = 32;
    let img0 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        w,
        h,
        image::Rgba([255, 0, 0, 255]),
    ));
    let img1 = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        w,
        h,
        image::Rgba([0, 255, 0, 255]),
    ));
    let images = vec![img0, img1];

    fn cam_yaw(yaw_deg: f64) -> CameraPose {
        let yaw = yaw_deg.to_radians();
        let (s, c) = yaw.sin_cos();
        let r = nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c);
        CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: 50.0,
            lens: None,
            ca: None,
            translation: None,
        }
    }
    let cameras = vec![cam_yaw(-10.0), cam_yaw(10.0)];
    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: 128,
        output_height: 64,
        ..Default::default()
    };

    // Entirely exclude image 1 with red mask.
    let mut mask1 = MaskImage::new_empty(w, h);
    for i in 0..(w * h) {
        let idx = (i * 3) as usize;
        mask1.values[idx] = 255;
    }
    let mut masks = BTreeMap::new();
    masks.insert(1, mask1);

    let mut params = QualityRenderParams {
        render_threads:
            aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: masks.clone(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 128,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: aurastitch_core::seam::SeamParams::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Feather,
        multiband_levels: None,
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
        hole_fill: aurastitch_core::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    };

    // Force a seam that picks image 1.
    let labels = vec![1u16; 128 * 64];
    let forced_seam = SeamMap::LabelMap {
        width: 128,
        height: 64,
        labels,
    };

    let mut out_t = aurastitch_core::render::InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &masks,
        &params,
        &mut out_t,
        None,
        Some(&forced_seam),
        None,
    )
    .unwrap();
    let img_t = out_t.into_image_rgba8().unwrap();
    // Transparent mask behavior: forced image 1 is excluded, nothing covers
    // the pixel, and the quality render writes real alpha (ADR-0011) — the
    // pixel is fully transparent, not opaque black.
    assert_eq!(img_t.get_pixel(75, 32).0, [0, 0, 0, 0]);

    params.mask_behavior = MaskBehavior::SeamOnly;
    let mut out_s = aurastitch_core::render::InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &masks,
        &params,
        &mut out_s,
        None,
        Some(&forced_seam),
        None,
    )
    .unwrap();
    let img_s = out_s.into_image_rgba8().unwrap();
    // SeamOnly: forced image 1 is still green even though masked red.
    assert_eq!(img_s.get_pixel(75, 32).0, [0, 255, 0, 255]);

    // Exercise the actual coarse graphcut, rather than the forced label map.
    // Identify sole-source pixels geometrically from forced-source renders.
    let forced_zero = SeamMap::LabelMap {
        width: 128,
        height: 64,
        labels: vec![0; 128 * 64],
    };
    let mut out_zero = aurastitch_core::render::InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &masks,
        &params,
        &mut out_zero,
        None,
        Some(&forced_zero),
        None,
    )
    .unwrap();
    let img_zero = out_zero.into_image_rgba8().unwrap();
    params.seam_mode = SeamMode::GraphCut;
    params.zero_overlap = true;
    params.seam_params.precision_log2 = -2;
    let gains = vec![ImageGain::default(); 2];
    let render_coarse = |behavior: MaskBehavior| {
        let mut p = params.clone();
        p.mask_behavior = behavior;
        p.seam_params.mask_seam_only = behavior == MaskBehavior::SeamOnly;
        let ctx = SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &masks,
            gains: &gains,
            priorities: None,
            seam_params: Some(p.seam_params),
            localwarp: None,
            deghost: None,
            input_decode: aurastitch_core::color::InputDecodePolicy::AssumeSRGB,
            constraints: None,
        };
        let seam = OptimumSeamFinder.compute_seam(&ctx).unwrap();
        let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &editor,
            &masks,
            &p,
            &mut out,
            None,
            Some(&seam),
            None,
        )
        .unwrap();
        out.into_image_rgba8().unwrap()
    };
    let coarse_t = render_coarse(MaskBehavior::Transparent);
    let coarse_s = render_coarse(MaskBehavior::SeamOnly);
    let mut sole = 0;
    for y in 0..64 {
        for x in 0..128 {
            if img_zero.get_pixel(x, y).0[3] == 0 && img_s.get_pixel(x, y).0[3] == 255 {
                sole += 1;
                assert_eq!(coarse_t.get_pixel(x, y).0[3], 0);
                assert_eq!(coarse_s.get_pixel(x, y).0[3], 255);
            }
        }
    }
    assert!(sole > 0, "fixture must contain masked sole-source coverage");
}
