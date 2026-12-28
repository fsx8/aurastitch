//! Automatic display, exposure and blend defaults.

use super::*;

#[test]
fn raw_display_policy_requires_all_enabled_sources_to_be_raw_and_output_to_be_sdr() {
    use panobella_core::color::{OutputEncoding, ViewTransform};
    use panobella_core::final_render_quality::BlendMode;
    use panobella_core::hdr::HdrWorkflow;
    let mut project = two_image_project_with_cps();
    let frame = |luma: f32| {
        image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            16,
            16,
            image::Rgb([luma; 3]),
        ))
    };
    let lit = [frame(0.3), frame(0.3)];
    let view = |p: &panobella_project::PanobellaProjectV1, encoding| {
        view_transform_from_project(
            Path::new("."),
            p,
            encoding,
            &lit,
            &[],
            &[],
            BlendMode::Multiband,
            false,
        )
    };
    let sdr = OutputEncoding::SRGB;
    assert_eq!(view(&project, sdr), ViewTransform::None);
    project.images[0].image.path = PathBuf::from("first.dng");
    assert_eq!(view(&project, sdr), ViewTransform::None);
    project.images[1].enabled = false;
    assert_eq!(view(&project, sdr), ViewTransform::RawSdr);
    project.images[1].enabled = true;
    project.images[1].image.path = PathBuf::from("second.NEF");
    assert_eq!(view(&project, sdr), ViewTransform::RawSdr);
    assert_eq!(
        view_transform_from_project(
            Path::new("."),
            &project,
            sdr,
            &lit,
            &[],
            &[],
            BlendMode::MultibandShadowLimit,
            false,
        ),
        ViewTransform::RawSdrHighlightRolloff
    );
    let dark = [frame(0.09), frame(0.1)];
    assert_eq!(
        view_transform_from_project(
            Path::new("."),
            &project,
            sdr,
            &dark,
            &[],
            &[],
            BlendMode::Multiband,
            false,
        ),
        ViewTransform::None
    );
    let gains = [panobella_core::photometric::exposure::ImageGain {
        gain_rgb: [3.0; 3],
        enabled: true,
        group_id: None,
    }];
    assert_eq!(
        view_transform_from_project(
            Path::new("."),
            &project,
            sdr,
            &dark,
            &gains,
            &[],
            BlendMode::Multiband,
            false,
        ),
        ViewTransform::RawSdr
    );
    assert_eq!(view(&project, OutputEncoding::Linear), ViewTransform::None);

    project.photometric.hdr_workflow = HdrWorkflow::MergeToHdr;
    assert_eq!(view(&project, sdr), ViewTransform::None);
    project.photometric.hdr_workflow = HdrWorkflow::None;
    project.photometric.exposure_fusion = true;
    assert_eq!(view(&project, sdr), ViewTransform::None);
    project.photometric.exposure_fusion = false;
    project.color_management.enabled = true;
    project.color_management.view = "Raw".into();
    assert_eq!(view(&project, sdr), ViewTransform::None);
}

#[test]
fn automatic_raw_display_restores_contrast_in_a_low_exposure_with_usable_highlights() {
    use panobella_core::color::{OutputEncoding, ViewTransform};
    use panobella_core::final_render_quality::BlendMode;
    let mut project = two_image_project_with_cps();
    for image in &mut project.images {
        image.image.path.set_extension("dng");
    }
    project.photometric.blend = "multiband".into();
    project.photometric.exposure_comp = "on".into();
    let frame = |highlight: f32| {
        image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(32, 32, |_, y| {
            let luma = match y {
                0..=7 => 0.008,
                8..=27 => 0.025,
                _ => highlight,
            };
            image::Rgb([luma; 3])
        }))
    };
    // Moderate exposure differences and moving foreground can select
    // the coarse-only feather. The same display view applies after it.
    let select = |project: &panobella_project::PanobellaProjectV1, highlight, output, fusion| {
        view_transform_from_project(
            Path::new("."),
            project,
            output,
            &[frame(highlight), frame(highlight)],
            &[],
            &[],
            BlendMode::MultibandCoarseFeather,
            fusion,
        )
    };
    let sdr = OutputEncoding::SRGB;
    let view = select(&project, 0.104, sdr, false);
    assert!(matches!(view, ViewTransform::RawSdrLowExposure { .. }));
    assert!(view.apply_linear_rgb([0.008; 3])[0] < 0.005);
    assert!(view.apply_linear_rgb([0.104; 3])[0] > 0.16);
    assert_eq!(select(&project, 0.037, sdr, false), ViewTransform::None);
    assert_eq!(select(&project, 0.104, sdr, true), ViewTransform::None);
    assert_eq!(
        select(&project, 0.104, OutputEncoding::Linear, false),
        ViewTransform::None
    );
    project.photometric.exposure_comp = "off".into();
    assert_eq!(select(&project, 0.104, sdr, false), ViewTransform::None);
}

#[test]
fn raw_headroom_requires_above_white_highlights_in_multiple_source_frames() {
    let frame = |bright: f32, rows: u32| {
        image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(40, 40, |_, y| {
            image::Rgb([if y < rows { bright } else { 0.12 }; 3])
        }))
    };
    let inputs = [frame(1.2, 4), frame(1.2, 4), frame(0.8, 20), frame(0.8, 20)];
    let tones = raw_capture_tone_references(&inputs, &[], &[]).unwrap();
    assert!(tones.has_highlight_headroom);
    let inputs = [frame(1.2, 1), frame(1.2, 4), frame(0.8, 20), frame(0.8, 20)];
    let tones = raw_capture_tone_references(&inputs, &[], &[]).unwrap();
    assert!(tones.has_bright_reference);
    assert!(!tones.has_highlight_headroom);
}

#[test]
fn raw_headroom_ignores_sensor_clipped_samples_lifted_above_white() {
    // DNG lens shading multiplies clipped sky in the frame corners to
    // several times white; a clipped sample carries no scene headroom.
    let frame = || {
        image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(40, 40, |_, y| {
            image::Rgb([if y < 4 { 2.5 } else { 0.12 }; 3])
        }))
    };
    let clipped = || {
        Some(std::sync::Arc::new(
            panobella_core::raw::SensorClipping::from_mask(
                image::GrayImage::from_fn(40, 40, |_, y| image::Luma([u8::from(y < 4)])),
                true,
            ),
        ))
    };
    let inputs = [frame(), frame(), frame(), frame()];
    let unclipped = vec![None; 4];
    let tones = raw_capture_tone_references(&inputs, &[], &unclipped).unwrap();
    assert!(tones.has_highlight_headroom);
    let clipping = vec![clipped(), clipped(), clipped(), clipped()];
    let tones = raw_capture_tone_references(&inputs, &[], &clipping).unwrap();
    assert!(!tones.has_highlight_headroom);
    // Shadow and midtone references still use every sample.
    let reference = raw_capture_tone_references(&inputs, &[], &unclipped).unwrap();
    assert_eq!(tones.median_luma, reference.median_luma);
    assert_eq!(tones.shadow_luma, reference.shadow_luma);
}

#[test]
fn automatic_raw_contrast_uses_a_gain_corrected_capture_shadow_anchor() {
    use panobella_core::color::{OutputEncoding, ViewTransform};
    use panobella_core::final_render_quality::BlendMode;
    use panobella_core::photometric::exposure::ImageGain;
    let mut project = two_image_project_with_cps();
    for image in &mut project.images {
        image.image.path.set_extension("dng");
    }
    let frame = |shadow, width| {
        image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(width, 16, |_, y| {
            image::Rgb([if y < 4 { shadow } else { 0.3 }; 3])
        }))
    };
    let images = [frame(0.012, 32), frame(0.042, 128)];
    let gains = [ImageGain {
        gain_rgb: [2.0; 3],
        enabled: true,
        group_id: None,
    }];
    let view = |fusion| {
        view_transform_from_project(
            Path::new("."),
            &project,
            OutputEncoding::SRGB,
            &images,
            &gains,
            &[],
            BlendMode::Multiband,
            fusion,
        )
    };
    let expected = ViewTransform::raw_sdr_with_capture_contrast(0.033, 0.45);
    assert!(matches!(expected, ViewTransform::RawSdrDetail { .. }));
    assert_eq!(view(false), expected);
    assert_eq!(view(true), ViewTransform::RawSdr);
}

#[test]
fn developed_exposure_reference_is_automatic_and_respects_a_pinned_frame() {
    use panobella_core::color::ColorPolicy;
    let mut project = two_image_project_with_cps();
    let mut third = project.images[1].clone();
    third.id = 2;
    third.image.path = "third.png".into();
    project.images.push(third);
    project.photometric.exposure_comp = "on".into();
    project.photometric.wb_kelvin = 0;
    let policy = ColorPolicy::with_strings("linear-srgb", "srgb", "srgb");
    let images = [0.20, 0.36, 0.45].map(|luma| {
        let rgb = policy.encode_linear_rgb_to_u8([luma; 3]);
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(48, 48, image::Rgb(rgb)))
    });
    let pose = panobella_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 32.0,
        lens: None,
        translation: None,
        ca: None,
    };
    let cameras = [pose.clone(), pose.clone(), pose];
    let dir = tempfile::tempdir().unwrap();
    let mut pipe = Pipeline::new(dir.path().join("cache"));
    let mut gains = |project: &panobella_project::PanobellaProjectV1| {
        pipe.compute_exposure(
            project,
            &images,
            &cameras,
            &BTreeMap::new(),
            &[None, None, None],
            &mut PipelineRunStats::default(),
        )
        .unwrap()
        .gains
    };
    let auto = gains(&project);
    assert!(auto[0].gain_rgb[1] > 1.7);
    assert!((auto[1].gain_rgb[1] - 1.0).abs() < 1e-6);
    assert!(raised_developed_exposure_reference(&project, &auto));
    project.photometric.exposure_reference_id = Some(0);
    let pinned = gains(&project);
    assert_eq!(pinned[0].gain_rgb[1], 1.0);
    assert!(pinned[1].gain_rgb[1] < 0.6);
    assert!(!raised_developed_exposure_reference(&project, &pinned));
}

#[test]
fn automatic_blend_respects_motion_and_explicit_settings() {
    use panobella_core::deghost::{CapturePassBias, DeghostBias};
    use panobella_core::final_render_quality::BlendMode;
    let mut project = two_image_project_with_cps();
    project.images.push(project.images[1].clone());
    for (i, image) in project.images.iter_mut().enumerate() {
        image.id = i as u32;
        image.image.path = PathBuf::from(format!("{i}.dng"));
    }
    project.photometric.seam = "on".into();
    project.photometric.seam_mode = "graphcut".into();
    project.photometric.deghost = "auto".into();
    project.photometric.feather_radius = 0;
    let exposure = ExposureResult {
        gains: [0.5, 1.0, 2.0]
            .map(|gain| panobella_core::photometric::exposure::ImageGain {
                gain_rgb: [gain; 3],
                enabled: true,
                group_id: None,
            })
            .to_vec(),
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let mode = |p: &panobella_project::PanobellaProjectV1, bias: Option<&DeghostBias>| {
        automatic_blend_mode(p, BlendMode::Multiband, &exposure, bias)
    };
    assert_eq!(
        mode(&project, None),
        BlendMode::MultibandLowTexture {
            first_motion_row: u16::MAX
        }
    );
    let mut bias = DeghostBias {
        out_w: 80,
        out_h: 80,
        w: 1,
        h: 5,
        ghost: vec![0.0, 0.0, 0.0, 1.0, 1.0],
        preferred_label: vec![u16::MAX, u16::MAX, u16::MAX, 0, 0],
        dev: vec![vec![0.0; 5]; 3],
        params: Default::default(),
        capture_pass: None,
    };
    assert_eq!(
        mode(&project, Some(&bias)),
        BlendMode::MultibandLowTexture {
            first_motion_row: u16::MAX / 2
        }
    );
    let mut moderate = exposure.clone();
    moderate.gains[0].gain_rgb = [0.8; 3];
    moderate.gains[2].gain_rgb = [1.2; 3];
    assert_eq!(
        automatic_blend_mode(&project, BlendMode::Multiband, &moderate, Some(&bias)),
        BlendMode::MultibandCoarseFeather
    );
    assert_eq!(
        automatic_blend_mode(&project, BlendMode::Multiband, &moderate, None),
        BlendMode::Multiband
    );
    bias.capture_pass = Some(CapturePassBias {
        image_passes: vec![0, 1, 1],
        preferred_donor: vec![0; 5],
    });
    assert_eq!(mode(&project, Some(&bias)), BlendMode::MultibandShadowLimit);
    assert_eq!(
        automatic_blend_mode(&project, BlendMode::Multiband, &moderate, Some(&bias)),
        BlendMode::Multiband
    );
    project.photometric.feather_radius = 7;
    assert_eq!(mode(&project, Some(&bias)), BlendMode::Multiband);
    assert_eq!(mode(&project, None), BlendMode::Multiband);
}
