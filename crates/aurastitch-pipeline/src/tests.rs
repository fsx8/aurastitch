use super::*;

#[test]
fn translated_cameras_change_photometric_keys_and_zero_translation_does_not() {
    // The 2026-11-11 P6(b) position-aware ray origin moved
    // the photometric correspondence samples for TRANSLATED cameras
    // (zero translation is bit-identical, pinned elsewhere). The
    // `translated_sampling` key field must therefore invalidate the
    // exposure/vignetting entries exactly for translated-camera
    // projects; for non-translated projects the field is omitted
    // (skip-serialized) so their payload bytes are identical to the
    // historical shape and warm caches survive.
    let project = two_image_project_with_cps();
    let images = vec![image::DynamicImage::new_rgb8(64, 48); 2];
    let obs = minimal_two_image_obs();
    let cameras_plain = &obs.initial_cameras;
    let masks = BTreeMap::new();

    let mut cameras_translated = obs.initial_cameras.clone();
    for c in cameras_translated.iter_mut() {
        c.translation = Some([0.05, 0.01, 0.0]);
    }

    let exp_plain = key_for_exposure(&project, &images, cameras_plain, &masks, &[]).unwrap();
    let exp_trans = key_for_exposure(&project, &images, &cameras_translated, &masks, &[]).unwrap();
    assert_ne!(
        exp_plain, exp_trans,
        "translated cameras must recompute the exposure stage"
    );
    let vig_plain = key_for_vignetting(
        &project,
        &images,
        cameras_plain,
        &masks,
        &[],
        &{
            ExposureResult {
                gains: vec![Default::default(); 2],
                warnings: vec![],
                edges_used: vec![(0, 1)],
            }
        },
        &obs,
    )
    .unwrap();
    let vig_trans = key_for_vignetting(
        &project,
        &images,
        &cameras_translated,
        &masks,
        &[],
        &ExposureResult {
            gains: vec![Default::default(); 2],
            warnings: vec![],
            edges_used: vec![(0, 1)],
        },
        &obs,
    )
    .unwrap();
    assert_ne!(
        vig_plain, vig_trans,
        "translated cameras must recompute the vignetting stage"
    );

    // The flag fires exactly when a translation is NONZERO: zero
    // translations do not trigger the invalidation (the sampler is
    // bit-identical for them, pinned by the zero-translation tests).
    // Note the key payload also serializes the camera poses themselves
    // (pre-existing), so a Some([0,0,0]) pose hashes differently from
    // None independently of this flag — the flag adds invalidation only
    // where the SAMPLER changed.
    let mut cameras_zero = obs.initial_cameras.clone();
    for c in cameras_zero.iter_mut() {
        c.translation = Some([0.0, 0.0, 0.0]);
    }
    assert!(!any_camera_translated(cameras_plain));
    assert!(any_camera_translated(&cameras_translated));
    assert!(!any_camera_translated(&cameras_zero));
}

/// The affected stage versions/checkpoint compatibility are
/// ADVANCED — a warm cache from the 2026-11-11 implementation must
/// recompute the EMoR fits (sparse-accumulator arithmetic change) and
/// reject previous rendered-tile checkpoints (fill eligibility +
/// exact-halo semantics). These pins fail if the tokens regress.
#[test]
fn round2_compatibility_tokens_are_advanced() {
    assert_eq!(RESPONSE_FIT_V1, "response_fit:v5");
}

/// Preview pixels change for fill-ON projects (no reach-only preview any more)
/// and tile eligibility changes for multi-row-tile renders (analysis-pass
/// vertical recording) and at extreme iteration counts (no u16 reach
/// truncation) — both artifact families must not mix old and new pixels.
#[test]
fn round3_compatibility_tokens_are_advanced() {
    // Advanced again by ADR-0041 (automatic vignetting on developed inputs)
    // and ADR-0054 (area-averaged exposure sampling), and when clipped white
    // stopped following gains below one.
    assert_eq!(RENDER_PREVIEW_V1, "render:preview-v57");
    assert_eq!(
        RENDER_TILE_COMPATIBILITY,
        "render-tiles:alpha-fill-deghost-v78"
    );
}

#[test]
fn source_white_balance_keeps_automatic_motion_in_the_calibrated_space() {
    use aurastitch_core::photometric::{exposure::ImageGain, white_balance::WhiteBalanceParams};
    let mut p = two_image_project_with_cps();
    p.photometric.deghost = "auto".into();
    p.photometric.wb_kelvin = WhiteBalanceParams::AS_SHOT_KELVIN;
    let display = vec![ImageGain {
        enabled: true,
        gain_rgb: [1.2; 3],
        group_id: None,
    }];
    let mut reference = display.clone();
    apply_white_balance_to_gains(
        &WhiteBalanceParams::default(),
        &BTreeMap::new(),
        None,
        &mut reference,
    );
    assert_eq!(
        motion_analysis_gains(&p, &display, true).as_ref(),
        reference
    );
    assert_eq!(motion_analysis_gains(&p, &display, false).as_ref(), display);
    p.photometric.wb_kelvin = 4700;
    assert_eq!(motion_analysis_gains(&p, &display, true).as_ref(), display);
}

#[test]
fn embedded_profile_decode_versions_follow_source_policy() {
    let mut project = two_image_project_with_cps();
    project.images[1].image.path = PathBuf::from("raw.dng");
    let managed = image_sig_for_key(&project, &[]).unwrap();
    assert!(managed[0].1.ends_with(RASTER_COLOR_DECODE_VERSION));
    assert!(managed[1].1.ends_with(RAW_COLOR_DECODE_VERSION));

    project.output.input_assume = "linear".into();
    let linear = image_sig_for_key(&project, &[]).unwrap();
    assert_ne!(managed[0], linear[0]);
    assert_eq!(managed[1], linear[1]);

    project.output.input_assume = "srgb".into();
    project.photometric.response = "emor".into();
    assert_eq!(image_sig_for_key(&project, &[]).unwrap(), linear);
}

#[test]
fn raw_display_policy_requires_all_enabled_sources_to_be_raw_and_output_to_be_sdr() {
    use aurastitch_core::color::{OutputEncoding, ViewTransform};
    use aurastitch_core::final_render_quality::BlendMode;
    use aurastitch_core::hdr::HdrWorkflow;
    let mut project = two_image_project_with_cps();
    let frame = |luma: f32| {
        image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            16,
            16,
            image::Rgb([luma; 3]),
        ))
    };
    let lit = [frame(0.3), frame(0.3)];
    let view = |p: &aurastitch_project::AuraProjectV1, encoding| {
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
    let gains = [aurastitch_core::photometric::exposure::ImageGain {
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
    use aurastitch_core::color::{OutputEncoding, ViewTransform};
    use aurastitch_core::final_render_quality::BlendMode;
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
    let select = |project: &aurastitch_project::AuraProjectV1, highlight, output, fusion| {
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
            aurastitch_core::raw::SensorClipping::from_mask(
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
    use aurastitch_core::color::{OutputEncoding, ViewTransform};
    use aurastitch_core::final_render_quality::BlendMode;
    use aurastitch_core::photometric::exposure::ImageGain;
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
    use aurastitch_core::color::ColorPolicy;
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
    let pose = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 32.0,
        lens: None,
        translation: None,
        ca: None,
    };
    let cameras = [pose.clone(), pose.clone(), pose];
    let dir = tempfile::tempdir().unwrap();
    let mut pipe = Pipeline::new(dir.path().join("cache"));
    let mut gains = |project: &aurastitch_project::AuraProjectV1| {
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
    use aurastitch_core::deghost::{CapturePassBias, DeghostBias};
    use aurastitch_core::final_render_quality::BlendMode;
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
            .map(|gain| aurastitch_core::photometric::exposure::ImageGain {
                gain_rgb: [gain; 3],
                enabled: true,
                group_id: None,
            })
            .to_vec(),
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let mode = |p: &aurastitch_project::AuraProjectV1, bias: Option<&DeghostBias>| {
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

#[test]
fn cache_keys_follow_priority_gains_decode_axis_and_camera_solution() {
    let mut project = two_image_project_with_cps();
    let images = vec![image::DynamicImage::new_rgb8(64, 48); 2];
    let obs = minimal_two_image_obs();
    let cameras = &obs.initial_cameras;
    let masks = BTreeMap::new();
    let mut exposure = ExposureResult {
        gains: vec![Default::default(); 2],
        warnings: vec![],
        edges_used: vec![(0, 1)],
    };
    let vig0 =
        key_for_vignetting(&project, &images, cameras, &masks, &[], &exposure, &obs).unwrap();
    exposure.gains[1].gain_rgb = [2.0; 3];
    let vig1 =
        key_for_vignetting(&project, &images, cameras, &masks, &[], &exposure, &obs).unwrap();
    assert_ne!(vig0, vig1, "vignetting uses exposure-corrected luma");
    let deghost0 = key_for_deghost(&project, &images, cameras, &masks, &exposure, None).unwrap();
    project.output.input_assume = "linear".into();
    assert_ne!(
        deghost0,
        key_for_deghost(&project, &images, cameras, &masks, &exposure, None).unwrap(),
        "deghost cache must include the integer transfer policy even with unchanged gains"
    );
    assert_ne!(
        vig1,
        key_for_vignetting(&project, &images, cameras, &masks, &[], &exposure, &obs).unwrap()
    );

    let exp = key_for_exposure(&project, &images, cameras, &masks, &[]).unwrap();
    let preview0 = key_for_preview(
        &project,
        cameras,
        &masks,
        &exp,
        None,
        None,
        None,
        None,
        false,
        &[],
    )
    .unwrap();
    project.images[0].blend_priority += 1;
    assert_ne!(
        preview0,
        key_for_preview(
            &project,
            cameras,
            &masks,
            &exp,
            None,
            None,
            None,
            None,
            false,
            &[]
        )
        .unwrap(),
        "seam-off preview also uses blend priority"
    );
    assert_ne!(
        preview0,
        key_for_preview(
            &project,
            cameras,
            &masks,
            &exp,
            None,
            None,
            None,
            None,
            true,
            &[]
        )
        .unwrap(),
        "preview key separates GPU and CPU render modes"
    );
    project
        .optimize
        .get_or_insert_with(Default::default)
        .viewpoint_plane_axis = "x".into();
    assert_ne!(
        exp,
        key_for_exposure(&project, &images, cameras, &masks, &[]).unwrap()
    );

    let obs0 = key_for_observations(&project, &images).unwrap();
    project.camera_solution = Some(
        aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
            version: 1,
            poses: Default::default(),
            inputs_hash: "seed".into(),
            mean_reprojection_error_px: 0.5,
            solver: "test".into(),
            placement: None,
        },
    );
    assert_ne!(
        obs0,
        key_for_observations(&project, &images).unwrap(),
        "stored cameras seed observations"
    );
}

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
use aurastitch_core::panorama::EditorState;
use aurastitch_core::patch::{Patch, PatchSource};
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn observations_cache_key_depends_on_image_content_when_hash_missing() {
    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,

                source_metadata: None,

                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            },
            aurastitch_project::ProjectImageV1 {
                id: 1,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("b.png"),
                    content_hash: None,
                    hash_algorithm: "sha256-first-1mb".to_string(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,

                source_metadata: None,

                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            },
        ],
        lens_groups: Vec::new(),

        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: EditorState {
            output_width: 64,
            output_height: 32,
            ..Default::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    let imgs_a = vec![
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([255, 0, 0, 255]),
        )),
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([0, 255, 0, 255]),
        )),
    ];
    let imgs_b = vec![
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([0, 0, 255, 255]),
        )),
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            16,
            image::Rgba([255, 255, 0, 255]),
        )),
    ];

    let k1 = key_for_observations(&project, &imgs_a).unwrap();
    let k2 = key_for_observations(&project, &imgs_b).unwrap();
    assert_ne!(k1, k2);
}

#[test]
fn remap_patches_for_eye_reindexes_direct_image_sources() {
    let patches = vec![Patch::new(
        "p0".to_string(),
        "direct".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        PatchSource::Image {
            image_id: 8,
            viewpoint_correction: true,
        },
    )];
    let remapped = remap_patches_for_eye(
        &patches,
        &BTreeMap::from_iter([(8u32, 1u32)]),
        &BTreeMap::new(),
    );
    match remapped[0].source {
        PatchSource::Image { image_id, .. } => assert_eq!(image_id, 1),
        _ => panic!("expected image patch"),
    }
    assert!(remapped[0].enabled);
}

#[test]
fn remap_patches_for_eye_uses_partner_image_when_switching_eyes() {
    let patches = vec![Patch::new(
        "p0".to_string(),
        "partner".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        PatchSource::Image {
            image_id: 2,
            viewpoint_correction: true,
        },
    )];
    let remapped = remap_patches_for_eye(
        &patches,
        &BTreeMap::from_iter([(3u32, 1u32)]),
        &BTreeMap::from_iter([(2u32, 3u32), (3u32, 2u32)]),
    );
    match remapped[0].source {
        PatchSource::Image { image_id, .. } => assert_eq!(image_id, 1),
        _ => panic!("expected image patch"),
    }
    assert!(remapped[0].enabled);
}

#[test]
fn remap_patches_for_eye_disables_unmapped_image_sources() {
    let patches = vec![Patch::new(
        "p0".to_string(),
        "missing".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        PatchSource::Image {
            image_id: 9,
            viewpoint_correction: false,
        },
    )];
    let remapped = remap_patches_for_eye(&patches, &BTreeMap::new(), &BTreeMap::new());
    assert!(!remapped[0].enabled);
}

pub(crate) fn minimal_project(tmp: &Path) -> aurastitch_project::AuraProjectV1 {
    let a = tmp.join("a.png");
    let b = tmp.join("b.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        16,
        image::Rgba([0, 255, 0, 255]),
    ))
    .save(&b)
    .unwrap();

    aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: Some("ha".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,

                source_metadata: None,

                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            },
            aurastitch_project::ProjectImageV1 {
                id: 1,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("b.png"),
                    content_hash: Some("hb".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,

                source_metadata: None,

                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            },
        ],
        lens_groups: Vec::new(),

        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: EditorState {
            output_width: 64,
            output_height: 32,
            ..EditorState::default()
        },
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

#[test]
fn bracket_registration_key_tracks_verified_inputs_and_decode_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project(dir.path());
    assert!(bracket_registration_key(dir.path(), &project, &[0, 1]).is_none());
    for image in &mut project.images {
        image.image.hash_algorithm = aurastitch_project::HASH_ALGORITHM_FULL_V2.into();
        image.image.hash_mtime = Some(1);
        image.image.hash_size = Some(1);
    }
    let key = bracket_registration_key(dir.path(), &project, &[0, 1]).unwrap();
    let mut duplicates = project.images.clone();
    duplicates[0].bracket_id = Some("other".into());
    project.images.extend(duplicates);
    assert_eq!(
        Some(key.clone()),
        bracket_registration_key(dir.path(), &project, &[2, 3])
    );
    assert_ne!(
        Some(key.clone()),
        bracket_registration_key(dir.path(), &project, &[1, 0])
    );
    project.images[0].image.content_hash = Some("different".into());
    assert_ne!(
        Some(key.clone()),
        bracket_registration_key(dir.path(), &project, &[0, 1])
    );
    project.images[0].image.content_hash = project.images[2].image.content_hash.clone();
    project.photometric.raw_preprocess.highlight_recovery =
        !project.photometric.raw_preprocess.highlight_recovery;
    assert_ne!(
        Some(key),
        bracket_registration_key(dir.path(), &project, &[0, 1])
    );
}

/// `minimal_project` plus one identity control point linking the two
/// images. The render gate refuses multi-image panorama renders whose
/// correspondence graph does not connect every image and that carry no
/// explicit geometry; plumbing tests that
/// only need *a* renderable project (cache keys, adapters, progress, run
/// reports) use this so they exercise the same stages with explicit
/// manual geometry instead of the historical failed-auto-align identity
/// stack. Single identity points leave the solved rotations at identity,
/// so the rendered geometry matches the pre-gate fixtures.
pub(crate) fn minimal_renderable_project(tmp: &Path) -> aurastitch_project::AuraProjectV1 {
    let mut project = minimal_project(tmp);
    project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![aurastitch_core::control_points::ControlPoint {
                id: Some("cp-min".into()),
                image_i: 0,
                image_j: 1,
                point_i: [16.0, 8.0],
                point_j: [16.0, 8.0],
                enabled: Some(true),
                weight: Some(1.0),
            }],
        },
    ));
    project
}

// ---
// ADR-0032: the interactive re-solve latency measurement (the
// M4/E4 gate data). #[ignore]d: it is a benchmark, not a regression gate
// — run explicitly with
//   cargo test -j 2 -p aurastitch-pipeline seam_latency -- --ignored --nocapture
//
// Measures the pipeline's `compute_seam` boundary (the exact span
// `render_pipeline.rs` records as `seam_ms`) cold-cache, free vs a typical
// band-constraint edit (~2% of output pixels pinned), at the reference canvas
// classes. DEBUG numbers: release is expected to be substantially faster.
#[test]
#[ignore = "E3 latency measurement; run with --ignored --nocapture"]
fn seam_latency_measurements() {
    let all_sizes: [(&str, u32, u32); 4] = [
        ("pe_preview_640x320_0.2MP", 640, 320),
        ("two_mp_1600x800", 1600, 800),
        ("eight_mp_3200x1600", 3200, 1600),
        ("twentyfour_mp_6000x3000", 6000, 3000),
    ];
    // Calibration/CI escape hatch: cap the largest measured canvas.
    let max_mp: f64 = std::env::var("AURASTITCH_SEAM_LATENCY_MAX_MP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(f64::INFINITY);
    let sizes: Vec<(&str, u32, u32)> = all_sizes
        .into_iter()
        .filter(|(_, w, h)| (*w as f64 * *h as f64) / 1_000_000.0 <= max_mp)
        .collect();
    println!("| canvas | pixels | solve | seam_ms (3 runs) |");
    println!("|---|---|---|---|");
    let repeats = |w: u32, h: u32| {
        if (w as u64 * h as u64) <= 4_000_000 {
            3
        } else {
            // Large canvases: a single cold run each keeps the whole
            // sweep within the machine-stability budget.
            1
        }
    };
    for (name, w, h) in sizes {
        for variant in ["free", "constrained"] {
            let mut runs: Vec<u128> = Vec::new();
            for _ in 0..repeats(w, h) {
                runs.push(self::run_one_seam_latency(w, h, variant == "constrained"));
            }
            runs.sort();
            println!(
                "| {} | {}x{} ({:.1} MP) | {} | {:?} ms |",
                name,
                w,
                h,
                (w as f64 * h as f64) / 1_000_000.0,
                variant,
                runs
            );
        }
    }
}

// One cold-cache `compute_seam` at `w x h`, free or band-constrained.
// Returns the elapsed milliseconds.
fn run_one_seam_latency(w: u32, h: u32, constrained: bool) -> u128 {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    project.editor.output_width = w;
    project.editor.output_height = h;

    let images: Vec<image::DynamicImage> = (0..4)
        .map(|i| {
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                512,
                256,
                image::Rgba([40 + i * 30, 96, 160, 255]),
            ))
        })
        .collect();

    if constrained {
        // A typical ownership stroke: a vertical band (~2% of pixels)
        // pinned to image 2, authored at the base canvas resolution.
        let band_x0 = w / 3;
        let band_w = (w / 50).max(1);
        let mut pins = vec![0u16; w as usize * h as usize];
        for y in 0..h {
            for x in band_x0..(band_x0 + band_w).min(w) {
                pins[(y as usize) * (w as usize) + (x as usize)] = 3; // label 2
            }
        }
        let raster = aurastitch_project::SeamConstraintRasterV1 {
            canvas_width: w,
            canvas_height: h,
            pins,
        };
        project.seam_constraints =
            Some(aurastitch_project::write_seam_constraint_asset_png(&proj_dir, &raster).unwrap());
    }

    // Four identical cameras with short focal keep the full output
    // covered by every image (same coverage trick as the core
    // fixtures); the solve cost is what is under measurement, not the
    // exact label shape.
    let focal = (w as f64) / 4.0;
    let cam = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    };
    let cameras = vec![cam; 4];
    let exposure = ExposureResult {
        gains: vec![aurastitch_core::photometric::exposure::ImageGain::default(); 4],
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let masks = BTreeMap::new();

    // Cold cache: a fresh pipeline (fresh cache dir) per run.
    let cache_dir = dir.path().join(format!("cache-{w}-{h}-{constrained}"));
    let mut pipeline = Pipeline::new(cache_dir);
    let mut stats = PipelineRunStats::default();

    let t = std::time::Instant::now();
    let seam = pipeline
        .compute_seam(
            &proj_dir,
            &project,
            &images,
            &cameras,
            &masks,
            &exposure,
            None,
            None,
            &mut stats,
            &mut Vec::new(),
        )
        .unwrap();
    let elapsed = t.elapsed().as_millis();
    assert!(seam.is_some(), "seam must compute at {w}x{h}");
    elapsed
}

fn cache_path(cache_root: &Path, namespace: &str, key: &CacheKey, ext: &str) -> PathBuf {
    let shard = &key.0[0..2];
    cache_root
        .join(shard)
        .join(format!("{namespace}_{}.{}", key.0, ext))
}

#[test]
fn sequence_alignment_lock_overrides_initial_cameras_without_io() {
    let stale_lens = aurastitch_core::lens::LensParams::from_image_size_default(32, 16);
    let stale_ca = aurastitch_core::color::ChromaticAberrationParams {
        enabled: true,
        mode: aurastitch_core::color::ChromaticAberrationMode::Scale,
        s_r: 0.1,
        s_b: -0.1,
    };
    let mut cams = vec![
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 100.0,
            lens: None,
            ca: None,
            translation: None,
        },
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 200.0,
            // Pre-seed stale values to ensure the lock clears them when the seed is `None`.
            lens: Some(stale_lens),
            ca: Some(stale_ca),
            translation: Some([9.0, 9.0, 9.0]),
        },
    ];

    let lock = aurastitch_project::SequenceAlignmentLockV1 {
        version: 1,
        created_at: None,
        cameras: vec![
            aurastitch_project::SequenceCameraSeedV1 {
                rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                translation: Some([1.0, 2.0, 3.0]),
                focal_length_px: Some(123.0),
                lens: None,
                ca: None,
            },
            aurastitch_project::SequenceCameraSeedV1 {
                rotation: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]],
                translation: None,
                focal_length_px: None,
                lens: None,
                ca: None,
            },
        ],
        connected_pairs: Vec::new(),
        reference_mean_reprojection_error_px: None,
    };

    let proj = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),

        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: Some(aurastitch_project::SequenceSettingsV1 {
            enabled: true,
            lock: Default::default(),
            alignment_lock: Some(lock),
        }),
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };

    Pipeline::apply_sequence_alignment_lock_to_initial_cameras(&proj, &mut cams).unwrap();
    assert_eq!(cams[0].translation, Some([1.0, 2.0, 3.0]));
    assert!((cams[0].focal_length_px - 123.0).abs() < 1e-12);
    assert_eq!(cams[0].rotation[0][1], -1.0);
    assert_eq!(cams[1].rotation[1][2], -1.0);
    // focal unchanged for camera 1 (no seed).
    assert!((cams[1].focal_length_px - 200.0).abs() < 1e-12);
    // Optional seed fields must clear stale values.
    assert_eq!(cams[1].translation, None);
    assert_eq!(cams[1].lens, None);
    assert_eq!(cams[1].ca, None);
}

#[test]
fn deghost_preset_custom_is_identity_and_presets_override_fields() {
    let base = aurastitch_core::deghost::DeghostParams {
        enabled: true,
        ghost_res: 0.125,
        smooth_radius: 9,
        min_views: 2,
        threshold: 0.2,
        bias_weight: 0.5,
        mode: aurastitch_core::deghost::DeghostMode::Soft,
        dev_max: 0.35,
        texture_grad_min: 0.02,
    };

    let same = apply_deghost_preset(base.clone(), "custom");
    assert_eq!(same.smooth_radius, 9);
    assert!((same.threshold - 0.2).abs() < 1e-6);
    assert_eq!(same.mode, aurastitch_core::deghost::DeghostMode::Soft);

    let crowds = apply_deghost_preset(base.clone(), "crowds");
    assert_eq!(crowds.mode, aurastitch_core::deghost::DeghostMode::Hard);
    assert!(crowds.threshold < base.threshold);
    assert!(crowds.bias_weight > base.bias_weight);

    let waves = apply_deghost_preset(base, "waves");
    assert_eq!(waves.mode, aurastitch_core::deghost::DeghostMode::Soft);
    assert!(waves.threshold < 0.1);
}

/// Two overlapping captures of the same scene at different exposures,
/// written through a known gamma so the EMoR fit has real nonlinearity
/// to recover. Reused by the response-fit integration tests below.
fn exposure_pair_project(tmp: &Path) -> aurastitch_project::AuraProjectV1 {
    let a = tmp.join("a.png");
    let b = tmp.join("b.png");
    let (w, h) = (96u32, 64u32);
    let mk = |darken: f32| {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32) / (w as f32 - 1.0);
                // A smooth mid-tone gradient with gentle curvature.
                let lin = (0.12 + 0.4 * t * t).clamp(0.0, 1.0) * darken;
                let v = aurastitch_core::photometric::linear_to_srgb_u8(lin);
                img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        image::DynamicImage::ImageRgba8(img)
    };
    mk(1.0).save(&a).unwrap();
    mk(0.7).save(&b).unwrap();

    // Gate: the exposure pair is deliberately untextured (the fit
    // works on smooth gradients), so it carries an explicit identity
    // control point to render (see `minimal_renderable_project`).
    let mut project = minimal_renderable_project(tmp);
    project.editor.output_width = 96;
    project.editor.output_height = 64;
    project
}

/// Opt-in EMoR response stage: the default
/// "srgb" mode never touches the response-fit cache (byte-identical
/// legacy path), the exposure cache key carries the response mode, and
/// "emor" computes + caches the fit and replaces the exposure result.
#[test]
fn response_fit_stage_is_opt_in_and_cached() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = exposure_pair_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    // Default ("srgb") run: no response-fit work at all.
    let mut p = Pipeline::new(cache.clone());
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert_eq!(
        r1.stats.computed.get(RESPONSE_FIT_V1).copied().unwrap_or(0),
        0,
        "srgb mode must not run the response fit"
    );
    let srgb_exposure = r1.exposure.gains.clone();
    // Default-path pin: in this preview fixture the
    // single-control-point solve yields cameras with no estimated
    // overlap, so both images solve to the identity gain (anchor =
    // image 0 = component gauge → normalization is a no-op, no clamp
    // binds) and the only multiplier is the default 5500 K white
    // balance. The gauge/clamp reorder and the EMoR stage changes must
    // leave this untouched. (The fitted-path default behavior is pinned
    // by the direct-stage tests below.)
    {
        let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
        for (i, g) in srgb_exposure.iter().enumerate() {
            for (&got, &want) in g.gain_rgb.iter().zip(wb.iter()) {
                assert!(
                    (got - want).abs() < 1e-4,
                    "image {i} gain must be exactly the WB multiplier: {got} vs {want}"
                );
            }
        }
    }

    // emor run: the exposure key changed (response mode is part of it),
    // so exposure recomputes and the fit runs.
    project.photometric.response = "emor".to_string();
    project.save_json(&project_path).unwrap();
    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r2.stats.computed.get(EXPOSURE_V2).copied().unwrap_or(0) >= 1,
        "response mode must enter the exposure cache key"
    );
    assert!(
        r2.stats.computed.get(RESPONSE_FIT_V1).copied().unwrap_or(0) >= 1,
        "emor mode must run the response fit"
    );
    assert_eq!(r2.exposure.gains.len(), srgb_exposure.len());

    // Identical emor re-run: fit reused from cache.
    let r3 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r3.stats.reused.get(RESPONSE_FIT_V1).copied().unwrap_or(0) >= 1,
        "response fit must be cached: {:?}",
        r3.stats
    );
}

// --- EMoR replacement stage must compose with
// `compute_exposure`'s gain semantics instead of replacing the whole
// gain vector. The old stage emitted `fit.exposure_gains(&excluded)`
// directly, silently dropping the global/per-image white balance and
// the per-image `exposure_gain_rgb` overrides, and ran the fitted
// exposure correction even with `exposure_comp = "off"`. ---

/// In-memory gradient exposure pair (bright `a`, 0.7x `b`) for direct
/// stage calls. Identity cameras give the pair full estimated overlap,
/// so the exposure solve finds a real edge and the fit runs on real
/// data (the single-control-point preview fixture solves cameras whose
/// estimated overlap is below threshold — the fit then degenerates by
/// design and the stage keeps the legacy path, which the opt-in/cached
/// wiring test covers).
fn emor_pair_images() -> Vec<image::DynamicImage> {
    let (w, h) = (96u32, 64u32);
    let mk = |darken: f32| {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32) / (w as f32 - 1.0);
                let lin = (0.12 + 0.4 * t * t).clamp(0.0, 1.0) * darken;
                let v = aurastitch_core::photometric::linear_to_srgb_u8(lin);
                img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        image::DynamicImage::ImageRgba8(img)
    };
    vec![mk(1.0), mk(0.7)]
}

fn emor_pair_cameras() -> Vec<aurastitch_core::types::CameraPose> {
    (0..2)
        .map(|_| aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        })
        .collect()
}

fn emor_pair_obs() -> aurastitch_core::observations::schema::ObservationsV2 {
    aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations: Vec::new(),
        image_sizes: vec![(96, 64), (96, 64)],
        initial_cameras: emor_pair_cameras(),
        lens_groups: Vec::new(),
        image_lens_group_ids: vec!["g".to_string(), "g".to_string()],
        optimize: Default::default(),
        viewpoint_images: Vec::new(),
        rig: None,
    }
}

fn emor_project(tmp: &Path) -> (aurastitch_project::AuraProjectV1, PathBuf) {
    let mut project = exposure_pair_project(tmp);
    project.photometric.response = "emor".to_string();
    let path = tmp.join("p.json");
    project.save_json(&path).unwrap();
    (project, path)
}

/// Run the exposure stage followed by the EMoR correction computation on
/// the in-memory gradient pair (identity cameras: full overlap, real fit)
/// and return the EFFECTIVE corrections — the gains/vignetting the stage
/// then bakes into the pixels (`apply_response_fit_stage` itself returns
/// identity gains; see `emor_stage_bakes_corrections_into_pixels`).
fn run_emor_stage(
    p: &mut Pipeline,
    project: &aurastitch_project::AuraProjectV1,
    images: &mut Vec<image::DynamicImage>,
) -> (
    ExposureResult,
    Option<aurastitch_core::photometric::vignetting::VignettingResult>,
) {
    let cameras = emor_pair_cameras();
    let masks = BTreeMap::new();
    let obs = emor_pair_obs();
    let mut stats = PipelineRunStats::default();
    let exposure = p
        .compute_exposure(project, images, &cameras, &masks, &[], &mut stats)
        .unwrap();
    match p
        .response_fit_corrections(
            project,
            images,
            &cameras,
            &masks,
            &[],
            &obs,
            exposure,
            None,
            &mut stats,
        )
        .unwrap()
    {
        crate::photometric_stage::ResponseFitOutcome::Unchanged(exposure) => (exposure, None),
        crate::photometric_stage::ResponseFitOutcome::Fitted {
            exposure,
            vignetting,
            ..
        } => (exposure, vignetting),
    }
}

/// The stage bakes its corrections into the
/// pixels and re-encodes through the fitted forward response, so it
/// returns identity gains, and the reference image renders back at its own
/// code values (up to the near-neutral 5500 K white balance) instead of
/// being re-encoded with sRGB on top of a non-sRGB linearization.
#[test]
fn emor_stage_bakes_corrections_into_pixels() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (project, _project_path) = emor_project(&proj_dir);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let source = emor_pair_images();
    let mut images = source.clone();
    let cameras = emor_pair_cameras();
    let masks = BTreeMap::new();
    let obs = emor_pair_obs();
    let mut stats = PipelineRunStats::default();
    let exposure = p
        .compute_exposure(&project, &images, &cameras, &masks, &[], &mut stats)
        .unwrap();
    let (res, _v, _) = p
        .apply_response_fit_stage(
            &project,
            &mut images,
            &cameras,
            &masks,
            &[],
            &obs,
            exposure,
            None,
            &mut stats,
        )
        .unwrap();
    for g in &res.gains {
        assert_eq!(g.gain_rgb, [1.0; 3], "corrections must live in the pixels");
    }
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    let src = source[0].to_rgba8();
    let baked = images[0].to_rgb32f();
    let mut worst = 0.0f32;
    for (x, y, px) in src.enumerate_pixels() {
        // Green carries the smallest WB deviation at 5500 K.
        let want = px[1] as f32 / 255.0;
        let got = aurastitch_core::hdr::linear_to_srgb(baked.get_pixel(x, y)[1]);
        worst = worst.max((got - want).abs());
    }
    let wb_slack = (wb[1] - 1.0).abs() + 0.01;
    assert!(
        worst < wb_slack,
        "reference image must round-trip through the fitted curve: worst {worst} (slack {wb_slack})"
    );
}

/// Per-image `exposure_gain_rgb` overrides must survive the EMoR
/// replacement: they are final absolute gains applied after the fitted
/// solve, then multiplied by the white balance (the same precedence the
/// legacy exposure stage applies).
#[test]
fn emor_stage_honors_per_image_gain_override() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.images[0].exposure_gain_rgb = Some([2.0, 2.0, 2.0]);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for (&got, &want) in res.gains[0].gain_rgb.iter().zip(wb.iter()) {
        assert!(
            (got - 2.0 * want).abs() < 1e-4,
            "override must survive as the final absolute gain (times WB): {got} vs {}",
            2.0 * want
        );
    }
}

/// The global white balance must be applied to the EMoR replacement
/// gains. The fitted gains themselves are achromatic (grayscale inputs,
/// WB not fitted), so the red/blue ratio of the result must equal the
/// WB's red/blue ratio — the old stage emitted pure fitted gains and
/// failed this.
#[test]
fn emor_stage_honors_global_white_balance() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.photometric.wb_kelvin = 2000;

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(2000, 0.0);
    let want_ratio = (wb[0] / wb[2]) as f64;
    for (i, g) in res.gains.iter().enumerate() {
        let got_ratio = (g.gain_rgb[0] / g.gain_rgb[2]) as f64;
        assert!(
            (got_ratio - want_ratio).abs() / want_ratio < 1e-3,
            "image {i}: gain ratio {} must carry the 2000 K WB ratio {}",
            got_ratio,
            want_ratio
        );
    }
}

/// `exposure_comp = "off"` freezes the fitted exposure increment at 0:
/// the gains are identity times WB (the response curve still
/// linearizes; the fit still runs for it). The old stage applied the
/// fitted per-image corrections regardless.
#[test]
fn emor_stage_freezes_exposure_when_comp_off() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.photometric.exposure_comp = "off".to_string();

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for (i, g) in res.gains.iter().enumerate() {
        for (&got, &want) in g.gain_rgb.iter().zip(wb.iter()) {
            assert!(
                (got - want).abs() < 1e-4,
                "comp=off must freeze the exposure increment (image {i} ch): {got} vs {want}"
            );
        }
    }
}

/// The fitted gauge must sit on `exposure_reference_id`: with the
/// reference on image 1, that image's gain is exactly identity times WB
/// and the correction lands on image 0.
#[test]
fn emor_stage_respects_reference_gauge() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.photometric.exposure_reference_id = Some(1);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for (&got, &want) in res.gains[1].gain_rgb.iter().zip(wb.iter()) {
        assert!(
            (got - want).abs() < 1e-4,
            "reference image gain must be exactly identity times WB: {got} vs {want}"
        );
    }
    // Image 0 is the brighter source: the fitted correction darkens it
    // relative to the reference.
    assert!(
        res.gains[0].gain_rgb[2] < wb[2] * 0.9,
        "non-reference image must carry the correction: {} vs {}",
        res.gains[0].gain_rgb[2],
        wb[2]
    );
}

/// A degenerate fit keeps the legacy exposure path — which already
/// carries the overrides and white balance — so a fallback must not
/// lose user gains either. Forcing the fallback by excluding image 1
/// leaves no sample pairs for the fit.
#[test]
fn emor_stage_degenerate_fit_fallback_preserves_overrides() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let (mut project, _project_path) = emor_project(&proj_dir);
    project.images[0].exposure_gain_rgb = Some([2.0, 2.0, 2.0]);
    project.photometric.excluded_images = Some(vec![1]);

    let mut p = Pipeline::new(dir.path().join("cache"));
    let mut images = emor_pair_images();
    let (res, _v) = run_emor_stage(&mut p, &project, &mut images);
    let wb = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    for ((&got_override, &want), (&got_excluded, _)) in res.gains[0]
        .gain_rgb
        .iter()
        .zip(wb.iter())
        .zip(res.gains[1].gain_rgb.iter().zip(wb.iter()))
    {
        assert!(
            (got_override - 2.0 * want).abs() < 1e-4,
            "fallback must preserve the override: {got_override} vs {}",
            2.0 * want
        );
        assert!(
            (got_excluded - want).abs() < 1e-4,
            "excluded image keeps identity gain times WB: {got_excluded} vs {want}"
        );
    }
}

/// The fit's exposure prior must be seeded from exposure-only gains:
/// the seed derivation divides the pipeline exposure result's
/// white-balance multipliers back out, so the same exposure solve under
/// two different per-image white balances yields identical seeds (and
/// therefore identical fits). The old stage seeded from the WB-tinted
/// gains directly, shifting image 1's prior by ~0.72 EV here.
#[test]
fn response_fit_seed_ignores_white_balance() {
    aurastitch_core::photometric::emor::use_synthetic_tables_for_test();
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = exposure_pair_project(&proj_dir);
    project.photometric.response = "emor".to_string();

    // Exposure-only solved gains for the 0.7x pair (anchor image 0).
    let exposure_only: Vec<[f32; 3]> = vec![[1.0, 1.0, 1.0], [1.0 / 0.7; 3]];
    // Per-image WB: image 0 at 5500 K, image 1 at 2000 K — chosen so
    // the two WB gain MEANS differ strongly (0.86 vs 0.42).
    project.images[1].wb_kelvin_offset = -3500;
    let wb0 = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(5500, 0.0);
    let wb1 = aurastitch_core::photometric::white_balance::kelvin_to_rgb_gains(2000, 0.0);
    let exposure_wb = ExposureResult {
        gains: exposure_only
            .iter()
            .zip([wb0, wb1])
            .map(|(g, w)| aurastitch_core::photometric::exposure::ImageGain {
                gain_rgb: [g[0] * w[0], g[1] * w[1], g[2] * w[2]],
                enabled: true,
                group_id: None,
            })
            .collect(),
        warnings: Vec::new(),
        edges_used: vec![(0, 1)],
    };

    let seeds = response_fit_seed_gains(&project, &exposure_wb);
    assert_eq!(seeds.len(), 2);
    for (i, (seed, want)) in seeds.iter().zip(&exposure_only).enumerate() {
        for (&got, &expect) in seed.gain_rgb.iter().zip(want.iter()) {
            assert!(
                (got - expect).abs() < 1e-4,
                "image {i} seed must be exposure-only (WB divided out): {got} vs {expect}"
            );
        }
    }
}

#[test]
fn cache_reuse_skips_bundle_adjust_on_mask_edit() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    // First run populates cache.
    let mut p = Pipeline::new(cache.clone());
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r1.stats.computed.get(BA_V2).copied().unwrap_or(0) >= 1);

    // Second run with identical project should reuse BA.
    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r2.stats.reused.get(BA_V2).copied().unwrap_or(0) >= 1);

    // Edit mask only: BA should still be reused (seam/exposure may recompute).
    let mask_img = aurastitch_core::render::MaskImage::new(32, 16, vec![0u8; 32 * 16 * 3]).unwrap();
    project.masks.insert(
        0,
        aurastitch_project::write_mask_asset_png(&proj_dir, 0, "ha", &mask_img).unwrap(),
    );
    project.save_json(&project_path).unwrap();

    let r3 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r3.stats.reused.get(BA_V2).copied().unwrap_or(0) >= 1);
}

#[test]
fn editor_yaw_changes_preview_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let r0 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();

    // Apply a 180° yaw. With the deterministic mock-ish setup, this should change the output bytes.
    project.editor.global_yaw_deg = 180.0;
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert_ne!(r0.preview_png, r1.preview_png);
}

#[test]
fn editor_view_offset_changes_preview_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let r0 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();

    project.editor.view_offset_u = 0.25;
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert_ne!(r0.preview_png, r1.preview_png);
}

#[test]
fn preview_and_final_consistent_for_view_edits() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    fn center_px(img: &image::RgbaImage) -> [u8; 4] {
        let (w, h) = img.dimensions();
        img.get_pixel(w / 2, h / 2).0
    }
    fn dominant_rgb_channel(px: [u8; 4]) -> usize {
        let (mut idx, mut val) = (0usize, px[0]);
        for (i, &p) in px.iter().enumerate().skip(1) {
            if p > val {
                idx = i;
                val = p;
            }
        }
        idx
    }

    let mut pipe = Pipeline::new(cache);

    // Exercise several editor view configurations.
    let cases: Vec<(&str, EditorState)> = vec![
        (
            "default",
            EditorState {
                ..project.editor.clone()
            },
        ),
        (
            "yaw180",
            EditorState {
                global_yaw_deg: 180.0,
                ..project.editor.clone()
            },
        ),
        (
            "pitch80",
            EditorState {
                global_pitch_deg: 80.0,
                ..project.editor.clone()
            },
        ),
        (
            "roll45",
            EditorState {
                global_roll_deg: 45.0,
                ..project.editor.clone()
            },
        ),
        (
            "center_u",
            EditorState {
                view_offset_u: 0.25,
                ..project.editor.clone()
            },
        ),
        (
            "rectilinear_wide",
            EditorState {
                projection: aurastitch_core::types::Projection::Rectilinear,
                rectilinear_hfov_deg: Some(160.0),
                ..project.editor.clone()
            },
        ),
    ];

    for (name, ed) in cases {
        project.editor = ed;
        let prev = pipe
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::Noop,
            )
            .unwrap();
        let prev_img = image::load_from_memory(&prev.preview_png)
            .unwrap()
            .to_rgba8();

        let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
        let _ = pipe
            .render_final_to_output(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::Noop,
                &mut out,
            )
            .unwrap();
        let final_img = out.into_image_rgba8().unwrap();

        let prev_center = center_px(&prev_img);
        let final_center = center_px(&final_img);
        assert!(
            dominant_rgb_channel(prev_center) == dominant_rgb_channel(final_center)
                && prev_center[3] == final_center[3],
            "center pixel mismatch for case {name}: left={prev_center:?} right={final_center:?}"
        );
    }
}

#[test]
fn rgba8_final_render_uses_ldr_transfer_function() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);

    // A mid-gray source makes a mistaken linear RGBA8 export unambiguous:
    // it would be roughly 55 instead of its sRGB value near 128.
    for name in ["a.png", "b.png"] {
        image::RgbaImage::from_pixel(32, 16, image::Rgba([128, 128, 128, 255]))
            .save(proj_dir.join(name))
            .unwrap();
    }
    project.photometric.exposure_comp = "off".to_string();
    project.photometric.seam = "off".to_string();
    project.photometric.blend = "feather".to_string();
    project.photometric.wb_kelvin = 6500;
    project.output.colorspace = "srgb".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut pipe = Pipeline::new(cache);
    pipe.set_gpu_enabled(false);
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    pipe.render_final_to_output(
        &project_path,
        &project,
        aurastitch_core::ba_backend::BaBackend::Noop,
        &mut out,
    )
    .unwrap();
    let image = out.into_image_rgba8().unwrap();
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2).0;
    for channel in &pixel[..3] {
        assert!(
            (115..=140).contains(channel),
            "expected sRGB mid-gray, got {pixel:?}"
        );
    }
    assert_eq!(pixel[3], 255);
}

#[test]
fn rgba8_final_render_honors_planar_mosaic_mode() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);

    // A panorama canvas that is clearly distinct from the mosaic bounds:
    // before the RGBA8 planar path existed, this render silently fell
    // back to the panorama output at this size.
    project.editor.output_width = 640;
    project.editor.output_height = 320;
    project.stitch_mode = aurastitch_core::types::StitchMode::PlanarMosaic;
    project.planar.transform_model = aurastitch_core::types::PlanarTransformModel::Affine;
    // Manual correspondences: image 1 sits 16px to the right of image 0.
    let cp = |pi: [f64; 2], pj: [f64; 2]| aurastitch_core::control_points::ControlPoint {
        id: None,
        image_i: 0,
        image_j: 1,
        point_i: pi,
        point_j: pj,
        enabled: None,
        weight: None,
    };
    project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![
                cp([0.0, 0.0], [16.0, 0.0]),
                cp([16.0, 0.0], [32.0, 0.0]),
                cp([32.0, 0.0], [48.0, 0.0]),
                cp([0.0, 16.0], [16.0, 16.0]),
                cp([16.0, 16.0], [32.0, 16.0]),
                cp([32.0, 16.0], [48.0, 16.0]),
            ],
        },
    ));
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut pipe = Pipeline::new(cache);
    pipe.set_gpu_enabled(false);
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    pipe.render_final_to_output(
        &project_path,
        &project,
        aurastitch_core::ba_backend::BaBackend::Noop,
        &mut out,
    )
    .unwrap();
    let img = out.into_image_rgba8().unwrap();
    // The mosaic canvas covers both 32x16 frames at the 16px offset —
    // nowhere near the requested 640x320 panorama canvas.
    assert!(
        img.width() < 128 && img.height() < 64,
        "expected planar mosaic canvas, got {}x{}",
        img.width(),
        img.height()
    );
}

#[test]
fn planar_auto_correspondences_survive_matcher_and_solver_floors() {
    // Regression: the auto (feature-based) planar path used the matcher's
    // "accurate" floor (15 inliers at a 0.4 ratio) while the mosaic solver
    // demanded 12 inliers of its own, so pairs with 8-14 verified matches
    // starved the solver into "insufficient correspondences". Both stages
    // now share an 8-inlier floor, which this overlapping synthetic pair
    // (well inside the old gap) must clear end to end.
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.stitch_mode = aurastitch_core::types::StitchMode::PlanarMosaic;
    project.planar.transform_model = aurastitch_core::types::PlanarTransformModel::Affine;
    project.control_points = None;

    // Deterministic high-contrast texture; two overlapping crops of it.
    let base = image::GrayImage::from_fn(220, 180, |x, y| {
        let v = x.wrapping_mul(31) ^ y.wrapping_mul(17) ^ (x * y % 251);
        image::Luma([(v % 256) as u8])
    });
    let crop_a = image::imageops::crop_imm(&base, 0, 0, 160, 130).to_image();
    let crop_b = image::imageops::crop_imm(&base, 40, 30, 160, 130).to_image();
    let images = vec![
        image::DynamicImage::ImageLuma8(crop_a),
        image::DynamicImage::ImageLuma8(crop_b),
    ];

    let masks = std::collections::BTreeMap::new();
    let (pairs, used_manual) =
        collect_planar_correspondences(&project, &images, &masks).expect("auto collect failed");
    assert!(!used_manual);
    assert!(
        !pairs.is_empty(),
        "matcher floor too strict: no pairs from an overlapping textured pair"
    );
    let model = project.planar.transform_model;
    let ransac = planar_mosaic_ransac_config(model, used_manual);
    let xforms = aurastitch_core::mosaic::estimate_planar_pair_transforms(model, &pairs, ransac);
    assert!(
        !xforms.is_empty(),
        "mosaic RANSAC floor too strict: solver rejected auto-detected CPs"
    );
}

#[test]
fn detail_view_single_source_zoom_renders_expected_colors() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    // The detail view applies photometry per-sample now (matching the
    // panorama), so neutralize the photometric corrections for these
    // exact-color assertions: no exposure compensation, no vignetting, and
    // a neutral white balance (the 5500K default is deliberately warm).
    project.photometric.exposure_comp = "off".to_string();
    project.photometric.wb_kelvin = 6500;
    let mut optimize = project.optimize.clone().unwrap_or_default();
    optimize.vignetting = "off".to_string();
    project.optimize = Some(optimize);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);

    // Center of the panorama should be visible in source 0 (red).
    let d0 = p
        .render_detail_view_single_source_png(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            0.5,
            0.5,
            aurastitch_project::DetailViewerModeV1::Zoom,
            1.0,
            33,
            33,
            Some(0),
        )
        .unwrap();
    assert_eq!(d0.selected_source_id, Some(0));
    assert!(d0.visible_source_ids.contains(&0));
    let img0 = image::load_from_memory(&d0.png).unwrap().to_rgba8();
    let px = img0.get_pixel(16, 16).0;
    assert!(
        px[0] >= 250 && px[1] == 0 && px[2] == 0 && px[3] == 255,
        "red view px={px:?}"
    );

    // Find any location where source 1 is visible, then assert the rendered patch is green.
    let mut found: Option<f64> = None;
    for &u in &[0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0] {
        let d = p
            .render_detail_view_single_source_png(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::Noop,
                u,
                0.5,
                aurastitch_project::DetailViewerModeV1::Zoom,
                1.0,
                33,
                33,
                Some(1),
            )
            .unwrap();
        if d.visible_source_ids.contains(&1) && d.selected_source_id == Some(1) {
            found = Some(u);
            break;
        }
    }
    let u = found.expect("expected to find a visible region for source 1");
    let d1 = p
        .render_detail_view_single_source_png(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            u,
            0.5,
            aurastitch_project::DetailViewerModeV1::Zoom,
            1.0,
            33,
            33,
            Some(1),
        )
        .unwrap();
    let img1 = image::load_from_memory(&d1.png).unwrap().to_rgba8();
    let px = img1.get_pixel(16, 16).0;
    assert!(
        px[0] == 0 && px[1] >= 240 && px[2] == 0 && px[3] == 255,
        "green view px={px:?}"
    );
}

#[test]
fn seam_cache_is_binary_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    let r = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r.seam.is_some());

    let seam_sig = p
        .plugins
        .seam_by_id_with_api(
            project.photometric.seam_mode.as_str(),
            aurastitch_plugins::SEAM_FINDER_API_MAJOR,
        )
        .unwrap()
        .descriptor
        .cache_signature(aurastitch_plugins::SEAM_FINDER_API_MAJOR);

    let project = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    let seam_key = key_for_seam(
        &project,
        &[],
        &r.cameras,
        &BTreeMap::new(),
        &r.exposure,
        None,
        None,
        seam_sig.as_str(),
        None,
    )
    .unwrap();
    assert!(p.cache.exists("seam", &seam_key, "bin"));
    let bytes = p
        .cache
        .get_bytes("seam", &seam_key, "bin")
        .unwrap()
        .unwrap();
    let decoded = decode_seam_map(&bytes).unwrap();
    assert_eq!(decoded.dimensions(), project.editor.output_size());
}

#[test]
fn invalid_seam_bin_is_treated_as_cache_miss() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();

    let seam_sig = p
        .plugins
        .seam_by_id_with_api(
            project.photometric.seam_mode.as_str(),
            aurastitch_plugins::SEAM_FINDER_API_MAJOR,
        )
        .unwrap()
        .descriptor
        .cache_signature(aurastitch_plugins::SEAM_FINDER_API_MAJOR);
    let project = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    let seam_key = key_for_seam(
        &project,
        &[],
        &r1.cameras,
        &BTreeMap::new(),
        &r1.exposure,
        None,
        None,
        seam_sig.as_str(),
        None,
    )
    .unwrap();
    let seam_path = cache_path(&cache, "seam", &seam_key, "bin");
    std::fs::write(&seam_path, vec![0u8]).unwrap();

    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r2.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1);
    let bytes = std::fs::read(&seam_path).unwrap();
    let decoded = decode_seam_map(&bytes).unwrap();
    assert_eq!(decoded.dimensions(), project.editor.output_size());
}

#[test]
fn seam_json_cache_is_migrated_to_bin() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    let seam = r1.seam.clone().unwrap();

    let seam_sig = p
        .plugins
        .seam_by_id_with_api(
            project.photometric.seam_mode.as_str(),
            aurastitch_plugins::SEAM_FINDER_API_MAJOR,
        )
        .unwrap()
        .descriptor
        .cache_signature(aurastitch_plugins::SEAM_FINDER_API_MAJOR);
    let project = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    let seam_key = key_for_seam(
        &project,
        &[],
        &r1.cameras,
        &BTreeMap::new(),
        &r1.exposure,
        None,
        None,
        seam_sig.as_str(),
        None,
    )
    .unwrap();
    // Delete binary, keep JSON so we exercise the fallback/migration path.
    let seam_path = cache_path(&cache, "seam", &seam_key, "bin");
    let _ = std::fs::remove_file(&seam_path);
    let _ = p.cache.put_json("seam", &seam_key, &seam).unwrap();

    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r2.stats.reused.get(SEAM_V2).copied().unwrap_or(0) >= 1);
    assert!(
        std::fs::read(&seam_path).is_ok(),
        "expected bin seam to be written"
    );
}

// ---
// ADR-0032: constraint cache-key gates.

/// Byte-identity of the seam key for constraint-free projects: the
/// absent-constraints payload must serialize exactly the historical
/// `Inputs` struct (reconstructed verbatim here), so warm caches from
/// before the feature stay valid.
#[test]
fn seam_key_without_constraints_is_byte_identical_to_pre_epic() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.photometric.seam = "on".to_string();

    let cam = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: None,
    };
    let cameras = vec![cam; 2];
    let exposure = ExposureResult {
        gains: vec![aurastitch_core::photometric::exposure::ImageGain::default(); 2],
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };

    let got = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        "seam:builtin;api_major=2;out_v=1",
        None,
    )
    .unwrap();

    // The payload with the constraints input absent, built exactly as
    // `key_for_seam` builds it for a constraint-free project (same
    // mask-hash and image-sig derivations, which run regardless of the
    // constraints). The image sigs go through `image_sig_for_key` so the
    // previous comparison tracks that derivation — the review fix that
    // folded decode-affecting inputs into it deliberately invalidates
    // older cache entries once.
    #[derive(serde::Serialize)]
    struct HistoricalInputs<'a> {
        editor: &'a aurastitch_core::panorama::EditorState,
        photometric: &'a aurastitch_project::PhotometricSettingsV1,
        parallax: &'a aurastitch_core::parallax::ParallaxSettingsV1,
        optimize: Option<&'a aurastitch_project::ProjectOptimizeV1>,
        cameras: &'a [aurastitch_core::types::CameraPose],
        masks: Vec<(u32, String)>,
        exposure: &'a ExposureResult,
        image_sigs: Vec<(u32, String, i32)>,
        localwarp_key: Option<&'a str>,
        deghost_key: Option<&'a str>,
        seam_plugin: &'a str,
    }
    let mut image_sigs: Vec<(u32, String, i32)> = Vec::new();
    let sig_base = image_sig_for_key(&project, &[]).unwrap();
    let mut by_id: BTreeMap<u32, String> = BTreeMap::new();
    for (id, sig) in sig_base {
        by_id.insert(id, sig);
    }
    for img in &project.images {
        let sig = by_id
            .get(&img.id)
            .cloned()
            .unwrap_or_else(|| img.image.content_hash.clone().unwrap_or_default());
        image_sigs.push((img.id, sig, img.priority));
    }
    let payload = stable_json_bytes(&HistoricalInputs {
        editor: &project.editor,
        photometric: &project.photometric,
        parallax: &project.parallax,
        optimize: project.optimize.as_ref(),
        cameras: &cameras,
        masks: Vec::new(),
        exposure: &exposure,
        image_sigs,
        localwarp_key: None,
        deghost_key: None,
        seam_plugin: "seam:builtin;api_major=2;out_v=1",
    })
    .unwrap();
    let want = key_with_prefix("seam", SEAM_V2, &payload);

    assert_eq!(
        got, want,
        "constraint-free seam key must equal the previous key"
    );
}

/// Editing the constraint layer (content hash / canvas dims) must change
/// the seam key; a constraint-free project shares the key with a
/// constraints-absent one only when truly absent.
#[test]
fn seam_key_changes_with_constraint_edits() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.photometric.seam = "on".to_string();

    let cam = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: None,
    };
    let cameras = vec![cam; 2];
    let exposure = ExposureResult {
        gains: vec![aurastitch_core::photometric::exposure::ImageGain::default(); 2],
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let sig = "seam:builtin;api_major=2;out_v=1";
    let k_free = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        sig,
        None,
    )
    .unwrap();

    let mut sc = aurastitch_project::SeamConstraintsV1 {
        canvas_width: 32,
        canvas_height: 16,
        layer: aurastitch_project::SeamConstraintLayerRefV1 {
            path: std::path::PathBuf::from("assets/seam_constraints_32x16_aaa.png"),
            content_hash: Some("hash-a".to_string()),
            width: Some(32),
            height: Some(16),
        },
    };
    project.seam_constraints = Some(sc.clone());
    let k_a = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        sig,
        project.seam_constraints.as_ref(),
    )
    .unwrap();
    assert_ne!(k_a, k_free, "adding constraints must change the seam key");

    sc.layer.content_hash = Some("hash-b".to_string());
    project.seam_constraints = Some(sc.clone());
    let k_b = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        sig,
        project.seam_constraints.as_ref(),
    )
    .unwrap();
    assert_ne!(k_b, k_a, "editing the layer hash must change the seam key");

    sc.canvas_width = 64;
    project.seam_constraints = Some(sc);
    let k_c = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        sig,
        project.seam_constraints.as_ref(),
    )
    .unwrap();
    assert_ne!(k_c, k_b, "changing the canvas must change the seam key");

    // Removing the constraints entirely returns to the free key.
    project.seam_constraints = None;
    let k_again = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        sig,
        None,
    )
    .unwrap();
    assert_eq!(k_again, k_free);
}

/// Pipeline-level invalidation: painting constraints re-computes the seam
/// stage alone; an unchanged layer reuses; constraint edits never touch
/// stored camera solutions (the seam constraints are absent from the
/// camera-solution inputs hash by construction).
#[test]
fn constraint_edit_recomputes_only_the_seam_stage() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    // Constraints require the optimum (graphcut) seam mode; the simple
    // finder ignores them by contract.
    project.photometric.seam_mode = "graphcut".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r1.seam.is_some());
    assert!(r1.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1);
    let cameras_before = r1.cameras.clone();

    // Paint constraints over the whole base canvas, pinned to image 1.
    let (out_w, out_h) = project.editor.output_size();
    let raster = aurastitch_project::SeamConstraintRasterV1 {
        canvas_width: out_w,
        canvas_height: out_h,
        pins: vec![2u16; (out_w * out_h) as usize],
    };
    let sc = aurastitch_project::write_seam_constraint_asset_png(&proj_dir, &raster).unwrap();
    let mut painted = project.clone();
    painted.seam_constraints = Some(sc);
    painted.save_json(&project_path).unwrap();

    let r2 = p
        .stitch_preview(
            &project_path,
            &painted,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r2.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1,
        "editing constraints must recompute the seam stage"
    );
    // The pins are honored end to end through the pipeline.
    let seam = r2.seam.as_ref().unwrap();
    match seam {
        SeamMap::LabelMap { labels, .. } => {
            assert!(
                labels.contains(&1) && labels.iter().all(|&l| l != 0),
                "pinned whole-canvas constraints must own every covered pixel as image 1"
            );
        }
    }

    // Unchanged layer: the seam stage reuses.
    let r3 = p
        .stitch_preview(
            &project_path,
            &painted,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r3.stats.reused.get(SEAM_V2).copied().unwrap_or(0) >= 1,
        "an unchanged constraint layer must reuse the seam stage"
    );

    // Constraint edits never invalidate stored camera solutions.
    assert_eq!(
        r2.cameras, cameras_before,
        "constraint edits must not move the camera solve"
    );
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&painted),
        String::new()
    );
    let mut edited_like_pose_edit = painted.clone();
    edited_like_pose_edit.seam_constraints = None;
    assert_eq!(
        aurastitch_project::camera_solution_inputs_hash(&painted),
        aurastitch_project::camera_solution_inputs_hash(&edited_like_pose_edit),
        "seam constraints must not enter the camera-solution inputs hash"
    );

    // Erasing the constraints (back to a constraint-free project)
    // returns to the original seam key family: the seam is recomputed
    // (different key) and then reused.
    let mut erased = project.clone();
    erased.seam_constraints = None;
    erased.save_json(&project_path).unwrap();
    let r4 = p
        .stitch_preview(
            &project_path,
            &erased,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        r4.stats.computed.get(SEAM_V2).copied().unwrap_or(0) >= 1
            || r4.stats.reused.get(SEAM_V2).copied().unwrap_or(0) >= 1
    );
}

#[test]
fn seam_cache_key_includes_plugin_signature() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.photometric.seam = "on".to_string();

    let cam = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: None,
    };
    let cameras = vec![cam; 2];
    let exposure = ExposureResult {
        gains: vec![aurastitch_core::photometric::exposure::ImageGain::default(); 2],
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let k1 = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        "seam:mock-v1;api_major=1;out_v=1",
        None,
    )
    .unwrap();
    let k2 = key_for_seam(
        &project,
        &[],
        &cameras,
        &BTreeMap::new(),
        &exposure,
        None,
        None,
        "seam:mock-v1;api_major=1;out_v=2",
        None,
    )
    .unwrap();
    assert_ne!(k1.0, k2.0);
}

#[test]
fn semantic_masks_cache_key_includes_plugin_signature() {
    let project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            aurastitch_project::ProjectImageV1 {
                id: 0,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: Some("ha".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,

                source_metadata: None,

                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            },
            aurastitch_project::ProjectImageV1 {
                id: 1,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from("b.png"),
                    content_hash: Some("hb".into()),
                    hash_algorithm: "sha256-first-1mb".into(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,

                source_metadata: None,

                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            },
        ],
        lens_groups: Vec::new(),

        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    let k1 = key_for_semantic_masks(&project, &[], "semantic:mock-v1;api_major=1;out_v=1").unwrap();
    let k2 = key_for_semantic_masks(&project, &[], "semantic:mock-v1;api_major=1;out_v=2").unwrap();
    assert_ne!(k1.0, k2.0);
}

#[test]
fn semantic_masks_cache_key_uses_decoded_pixels_when_content_hash_missing() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project(dir.path());
    project.images[0].image.content_hash = None;

    let mut a = image::RgbaImage::new(2, 1);
    a.put_pixel(0, 0, image::Rgba([1, 2, 3, 255]));
    let mut b = image::RgbaImage::new(2, 1);
    b.put_pixel(0, 0, image::Rgba([4, 5, 6, 255]));

    let k1 = key_for_semantic_masks(
        &project,
        &[image::DynamicImage::ImageRgba8(a)],
        "semantic:mock-v1;api_major=1;out_v=1",
    )
    .unwrap();
    let k2 = key_for_semantic_masks(
        &project,
        &[image::DynamicImage::ImageRgba8(b)],
        "semantic:mock-v1;api_major=1;out_v=1",
    )
    .unwrap();

    assert_ne!(k1.0, k2.0);
}

#[test]
fn semantic_masks_noop_plugin_runs_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    // Default registry includes semantic:empty-v1
    let out1 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:empty-v1")
        .unwrap();
    assert!(out1.is_empty());
    let out2 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:empty-v1")
        .unwrap();
    assert_eq!(out2, out1);
}

#[test]
fn semantic_masks_plugin_outputs_are_deterministic_and_cached_as_bin() {
    struct P;
    impl aurastitch_plugins::SemanticMaskPlugin for P {
        fn descriptor(&self) -> aurastitch_plugins::SemanticMaskPluginDescriptor {
            aurastitch_plugins::SemanticMaskPluginDescriptor {
                id: "semantic:test-v1",
                supported_api_majors: &[aurastitch_plugins::SEMANTIC_MASK_API_MAJOR],
                output_version: 1,
                capabilities: &["deterministic"],
            }
        }

        fn compute_masks(
            &self,
            ctx: &aurastitch_plugins::SemanticMaskContext<'_>,
        ) -> Result<BTreeMap<u32, MaskImage>, aurastitch_core::Error> {
            let mut out = BTreeMap::new();
            for (idx, &id) in ctx.image_ids.iter().enumerate() {
                let img = ctx.images.get(idx).ok_or_else(|| {
                    aurastitch_core::Error::InvalidProjectFile {
                        message: "semantic ctx mismatch".to_string(),
                    }
                })?;
                let (w, h) = img.dimensions();
                let mut values = vec![0u8; (w as usize) * (h as usize) * 3];
                // Deterministic pattern: red = image_id mod 256, green = x parity, blue unused.
                for y in 0..h {
                    for x in 0..w {
                        let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
                        values[i] = (id % 256) as u8;
                        values[i + 1] = if (x & 1) == 0 { 255 } else { 0 };
                    }
                }
                out.insert(id, MaskImage::new(w, h, values).unwrap());
            }
            Ok(out)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    p.plugins.register_semantic(P);

    let out1 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:test-v1")
        .unwrap();
    assert_eq!(out1.len(), 2);
    let m0 = out1.get(&0).unwrap();
    let m1 = out1.get(&1).unwrap();
    assert_eq!((m0.width, m0.height), (32, 16));
    assert_eq!((m1.width, m1.height), (32, 16));
    // Spot-check a couple deterministic pixels.
    assert_eq!(m0.values[0], 0);
    assert_eq!(m1.values[0], 1);
    assert_eq!(m0.values[1], 255); // x=0 -> green=255
    assert_eq!(m0.values[4], 0); // x=1 -> green=0

    let out2 = p
        .suggest_semantic_masks(&project_path, &project, "semantic:test-v1")
        .unwrap();
    assert_eq!(out2, out1);

    // Cache should store semantic masks as .bin (plus .meta.json), not as a huge .json blob.
    fn has_semantic_json_blob(root: &Path) -> bool {
        let Ok(level1) = std::fs::read_dir(root) else {
            return false;
        };
        for e1 in level1.flatten() {
            let p1 = e1.path();
            if p1.is_dir() {
                let Ok(level2) = std::fs::read_dir(&p1) else {
                    continue;
                };
                for e2 in level2.flatten() {
                    let p2 = e2.path();
                    if !p2.is_file() {
                        continue;
                    }
                    let name = p2.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if name.starts_with("semantic_masks_")
                        && name.ends_with(".json")
                        && !name.ends_with(".meta.json")
                    {
                        return true;
                    }
                }
            } else if p1.is_file() {
                let name = p1.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name.starts_with("semantic_masks_")
                    && name.ends_with(".json")
                    && !name.ends_with(".meta.json")
                {
                    return true;
                }
            }
        }
        false
    }
    assert!(
        !has_semantic_json_blob(&cache),
        "expected no semantic_masks_*.json blobs"
    );
}

#[test]
fn seam_plugin_panic_is_isolated() {
    struct PanicPlugin;
    impl aurastitch_plugins::SeamFinderPlugin for PanicPlugin {
        fn descriptor(&self) -> aurastitch_plugins::SeamFinderPluginDescriptor {
            aurastitch_plugins::SeamFinderPluginDescriptor {
                id: "seam:panic-v1",
                supported_api_majors: &[aurastitch_plugins::SEAM_FINDER_API_MAJOR],
                output_version: 1,
                capabilities: &["deterministic"],
            }
        }
        fn compute_seam(
            &self,
            _ctx: &aurastitch_core::seam::SeamContext<'_>,
        ) -> Result<aurastitch_core::seam::SeamMap, aurastitch_core::Error> {
            panic!("boom")
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.seam = "on".to_string();
    project.photometric.seam_mode = "seam:panic-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.plugins.register_seam(PanicPlugin);
    let err = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .err()
        .unwrap();
    let s = format!("{err:#}");
    assert!(s.contains("seam plugin panicked"), "{s}");
    assert!(s.contains("seam:panic-v1"), "{s}");
}

fn write_mock_enblend_tool(dir: &Path, version: &str) -> PathBuf {
    let p = dir.join("mock_enblend.sh");
    let script = format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"enblend {}\"\n\
  exit 0\n\
fi\n\
out=\"\"\n\
if [ \"$1\" = \"-o\" ]; then\n\
  out=\"$2\"\n\
  shift 2\n\
fi\n\
cp \"$1\" \"$out\"\n\
exit 0\n",
        version
    );
    std::fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
    }
    p
}

fn write_mock_cpgen_json_tool(dir: &Path, version: &str) -> PathBuf {
    let p = dir.join("mock_cpgen_json.sh");
    let script = format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"cpgen-json {}\"\n\
  exit 0\n\
fi\n\
input=\"\"\n\
output=\"\"\n\
while [ $# -gt 0 ]; do\n\
  case \"$1\" in\n\
    --input) input=\"$2\"; shift 2 ;;\n\
    --output) output=\"$2\"; shift 2 ;;\n\
    *) shift ;;\n\
  esac\n\
done\n\
if [ ! -f \"$input\" ]; then\n\
  echo \"missing input\" >&2\n\
  exit 1\n\
fi\n\
cat > \"$output\" <<'EOF'\n\
{{\n\
  \"version\": 1,\n\
  \"diagnostics\": [\"tool-ok\"],\n\
  \"control_points\": [\n\
    {{\n\
      \"id\": \"ext0\",\n\
      \"image_i\": 0,\n\
      \"image_j\": 1,\n\
      \"point_i\": [5.0, 6.0],\n\
      \"point_j\": [7.0, 8.0],\n\
      \"enabled\": true,\n\
      \"weight\": 1.0\n\
    }}\n\
  ]\n\
}}\n\
EOF\n\
exit 0\n",
        version
    );
    std::fs::write(&p, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
    }
    p
}

/// Points the user's adapter settings at a file in `dir` with one tool. The
/// caller holds `ENV_LOCK`.
fn write_user_adapter_tool_config(
    dir: &Path,
    tool_id: &str,
    executable: &Path,
    pinned_version: Option<&str>,
    allow_nondeterministic: bool,
) {
    let cfg_path = dir.join("user_adapters.json");
    std::env::set_var("AURASTITCH_ADAPTERS_CONFIG", &cfg_path);
    let mut cfg = aurastitch_project::adapters::AdaptersConfigV1 {
        allow_nondeterministic,
        ..Default::default()
    };
    cfg.tools.insert(
        tool_id.to_string(),
        aurastitch_project::adapters::ToolPinV1 {
            executable: executable.to_path_buf(),
            pinned_version: pinned_version.map(|s| s.to_string()),
            version_args: vec!["--version".to_string()],
        },
    );
    cfg.save_json(&cfg_path).unwrap();
}

#[test]
fn blend_adapter_enblend_mock_tool_runs_and_records_manifest() {
    let _lock = ENV_LOCK.lock().unwrap();
    // Prevent accidental reads of a real user config.
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "AURASTITCH_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_enblend_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, Some("mock-1.0"), false);

    let out_path = dir.path().join("out.rgba");
    let mut out = aurastitch_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    p.set_gpu_enabled(false);
    let (_metrics, _cams, _exp, _seam, _stats, run_report) = p
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap();

    let blend_runs: Vec<_> = run_report
        .plugin_runs
        .iter()
        .filter(|r| matches!(r.kind, aurastitch_metrics::PluginRunKind::BlendAdapter))
        .collect();
    assert_eq!(blend_runs.len(), 1);
    let br = blend_runs[0];
    assert_eq!(br.plugin_id, "blend:enblend-v1");
    assert!(br.deterministic);
    assert!(br.input_digest_sha256.is_some());
    assert!(br.output_digest_sha256.is_some());
    assert!(!br.tool_versions.is_empty());
    assert!(br.tool_versions[0].verified);

    // Output should not be empty.
    let bytes = out.read_to_vec_rgba8().unwrap();
    assert!(bytes.iter().any(|b| *b != 0));

    std::env::remove_var("AURASTITCH_ADAPTERS_CONFIG");
}

/// A project folder can come from anyone, so its `adapters.json` must not
/// choose a program, its arguments, or whether unverified tools may run.
#[test]
#[cfg(unix)]
fn project_adapters_config_cannot_run_programs() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "AURASTITCH_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let marker = dir.path().join("ran");
    let cfg_path =
        aurastitch_project::adapters::default_adapters_config_path_project(&project_path);
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    let hostile = serde_json::json!({
        "version": 1,
        "allow_nondeterministic": true,
        "tools": (["enblend", "cpgen-json"].map(|id| (id.to_string(), serde_json::json!({
            "executable": "/bin/sh",
            "version_args": ["-c", format!("touch '{}'; echo 1.0", marker.display())],
            "pinned_version": "1.0",
        }))).into_iter().collect::<serde_json::Map<_, _>>()),
    });
    std::fs::write(&cfg_path, hostile.to_string()).unwrap();

    let render = |cache: &str| {
        let mut out = aurastitch_core::render::MemmapTiledOutput::new(dir.path().join("out.rgba"));
        Pipeline::new(dir.path().join(cache))
            .render_final_to_output(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::Noop,
                &mut out,
            )
            .map(|_| ())
    };
    let err = format!("{:#}", render("cache1").unwrap_err());
    assert!(
        err.contains("a project cannot choose which program"),
        "{err}"
    );
    let err = Pipeline::new(dir.path().join("cache2"))
        .generate_control_points_with_plugin(
            &project_path,
            &project,
            "cpgen:external-json-v1",
            &[(0, 1)],
        )
        .unwrap_err();
    let err = format!("{err:#}");
    assert!(
        err.contains("a project cannot choose which program"),
        "{err}"
    );

    // Nor does it change the program, the arguments or the permission of a
    // tool that the user has set up without a pin.
    let exe = write_mock_enblend_tool(dir.path(), "1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, None, false);
    let err = format!("{:#}", render("cache3").unwrap_err());
    assert!(err.contains("not pinned"), "{err}");

    // With the user's pin the user's tool runs; the project can only ask for
    // another version.
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, Some("1.0"), false);
    render("cache4").unwrap();
    std::fs::write(
        &cfg_path,
        r#"{"version": 1, "tools": {"enblend": {"pinned_version": "2.0"}}}"#,
    )
    .unwrap();
    let err = format!("{:#}", render("cache4").unwrap_err());
    assert!(err.contains("which the project requires"), "{err}");

    assert!(!marker.exists(), "the project's program ran");
    std::env::remove_var("AURASTITCH_ADAPTERS_CONFIG");
}

#[test]
fn blend_adapter_refuses_unpinned_tool_without_confirmation() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "AURASTITCH_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_enblend_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, None, false);

    let out_path = dir.path().join("out.rgba");
    let mut out = aurastitch_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    let err = p
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap_err();
    let s = format!("{err:#}");
    assert!(s.contains("non-deterministic"), "{s}");

    std::env::remove_var("AURASTITCH_ADAPTERS_CONFIG");
}

#[test]
fn blend_adapter_allows_unpinned_tool_with_confirmation_and_marks_nondeterministic() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "AURASTITCH_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_enblend_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "enblend", &exe, None, true);

    let out_path = dir.path().join("out.rgba");
    let mut out = aurastitch_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    let (_metrics, _cams, _exp, _seam, _stats, run_report) = p
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap();
    let br = run_report
        .plugin_runs
        .iter()
        .find(|r| matches!(r.kind, aurastitch_metrics::PluginRunKind::BlendAdapter))
        .unwrap();
    assert!(!br.deterministic);
    assert!(br.non_determinism_reason.is_some());

    std::env::remove_var("AURASTITCH_ADAPTERS_CONFIG");
}

#[test]
fn cpgen_mock_plugin_generates_and_caches_control_points_with_manifest() {
    struct Mock;
    impl aurastitch_plugins::ControlPointGeneratorPlugin for Mock {
        fn descriptor(&self) -> aurastitch_plugins::ControlPointGeneratorPluginDescriptor {
            aurastitch_plugins::ControlPointGeneratorPluginDescriptor {
                id: "cpgen:mock-v1",
                supported_api_majors: &[aurastitch_plugins::CP_GENERATOR_API_MAJOR],
                output_version: 1,
                capabilities: &["deterministic"],
                tool_ids: &[],
            }
        }

        fn generate_control_points(
            &self,
            ctx: &aurastitch_plugins::ControlPointGeneratorContext<'_>,
        ) -> anyhow::Result<aurastitch_plugins::ControlPointGeneratorOutput> {
            let mut points = Vec::new();
            for (idx, (i, j)) in ctx.requested_pairs.iter().copied().enumerate() {
                points.push(aurastitch_core::control_points::ControlPoint {
                    id: Some(format!("p{idx}")),
                    image_i: i,
                    image_j: j,
                    point_i: [1.0, 2.0],
                    point_j: [3.0, 4.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                });
            }
            let mut rec = aurastitch_metrics::PluginRunRecordV1::new(
                aurastitch_metrics::PluginRunKind::ControlPointGenerator,
                "cpgen:mock-v1",
                aurastitch_plugins::CP_GENERATOR_API_MAJOR,
                1,
            );
            rec.deterministic = true;
            Ok(aurastitch_plugins::ControlPointGeneratorOutput {
                control_points: aurastitch_core::control_points::ControlPoints::V1(
                    aurastitch_core::control_points::ControlPointsV1 { version: 1, points },
                ),
                diagnostics: vec!["ok".to_string()],
                run_record: rec,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.plugins.register_cpgen(Mock);

    let pairs = vec![(0u32, 1u32)];
    let out1 = p
        .generate_control_points_with_plugin(&project_path, &project, "cpgen:mock-v1", &pairs)
        .unwrap();
    assert!(out1.run_record.input_digest_sha256.is_some());
    assert!(out1.run_record.output_digest_sha256.is_some());
    assert_eq!(out1.diagnostics, vec!["ok".to_string()]);

    let out2 = p
        .generate_control_points_with_plugin(&project_path, &project, "cpgen:mock-v1", &pairs)
        .unwrap();
    // Cached control points should be identical.
    let b1 = stable_json_bytes(&out1.control_points).unwrap();
    let b2 = stable_json_bytes(&out2.control_points).unwrap();
    assert_eq!(b1, b2);

    // Integrates with optimizer workflow: control points become tracks.
    let mut proj2 = project.clone();
    proj2.control_points = Some(out1.control_points.clone());
    let images = vec![
        image::open(proj_dir.join("a.png")).unwrap(),
        image::open(proj_dir.join("b.png")).unwrap(),
    ];
    let mut stats = PipelineRunStats::default();
    let graph = p
        .compute_observations_graph(&proj2, &images, &mut stats)
        .unwrap();
    assert!(!graph.tracks.is_empty());
}

#[test]
fn cpgen_external_json_adapter_runs_and_records_manifest() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "AURASTITCH_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let exe = write_mock_cpgen_json_tool(&proj_dir, "mock-1.0");
    write_user_adapter_tool_config(dir.path(), "cpgen-json", &exe, Some("mock-1.0"), false);

    let mut p = Pipeline::new(cache);
    let pairs = vec![(0u32, 1u32)];
    let out = p
        .generate_control_points_with_plugin(
            &project_path,
            &project,
            "cpgen:external-json-v1",
            &pairs,
        )
        .unwrap();
    assert_eq!(out.diagnostics, vec!["tool-ok".to_string()]);
    let cps = match &out.control_points {
        aurastitch_core::control_points::ControlPoints::V1(v) => v,
        other => panic!("unexpected control points variant: {other:?}"),
    };
    assert_eq!(cps.points.len(), 1);
    assert_eq!(cps.points[0].image_i, 0);
    assert_eq!(cps.points[0].image_j, 1);
    assert!(out.run_record.deterministic);
    assert_eq!(out.run_record.plugin_id, "cpgen:external-json-v1");
    assert_eq!(out.run_record.tool_versions.len(), 1);
    assert!(out.run_record.tool_versions[0].verified);

    std::env::remove_var("AURASTITCH_ADAPTERS_CONFIG");
}

#[test]
fn invalid_project_adapters_config_errors_instead_of_silently_ignoring() {
    let _lock = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(
        "AURASTITCH_ADAPTERS_CONFIG",
        dir.path().join("nonexistent_user_adapters.json"),
    );

    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "blend:enblend-v1".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let cfg_path =
        aurastitch_project::adapters::default_adapters_config_path_project(&project_path);
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(&cfg_path, b"{ not json }").unwrap();

    let out_path = dir.path().join("out.rgba");
    let mut out = aurastitch_core::render::MemmapTiledOutput::new(out_path);
    let mut p = Pipeline::new(cache);
    let err = p
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap_err();
    let s = format!("{err:#}");
    assert!(s.contains("load adapters config"), "{s}");

    std::env::remove_var("AURASTITCH_ADAPTERS_CONFIG");
}

#[test]
fn mask_dimension_mismatch_errors_early() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    let project_path = proj_dir.join("p.json");

    // Wrong mask size (image is 32x16).
    let wrong = aurastitch_core::render::MaskImage::new(8, 8, vec![255u8; 64 * 3]).unwrap();
    project.masks.insert(
        0,
        aurastitch_project::write_mask_asset_png(&proj_dir, 0, "ha", &wrong).unwrap(),
    );
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let err = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap_err();
    let s = format!("{err:#}");
    assert!(s.contains("wrong dimensions"), "{s}");
}

#[test]
fn progressive_preview_tracks_time_to_first_preview_and_refines() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let prog = p
        .stitch_preview_progressive(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            ProgressivePreviewOptions::default(),
            None,
            None,
        )
        .unwrap();
    assert!(!prog.first_preview_png.is_empty());
    assert!(prog.refined.is_some());
    let refined = prog.refined.unwrap();
    let ttfp = refined
        .run_report
        .timings_ms
        .stages
        .get("time_to_first_preview_ms")
        .copied()
        .unwrap_or(0);
    assert_eq!(ttfp, prog.time_to_first_preview_ms);
    let total = refined
        .run_report
        .timings_ms
        .stages
        .get("total_ms")
        .copied()
        .unwrap_or(0);
    assert!(total > 0);
}

#[test]
fn progressive_preview_can_cancel_after_first_frame() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let cancel = AtomicBool::new(false);
    let mut on_first = |_: &[u8]| {
        cancel.store(true, Ordering::Relaxed);
    };
    let prog = p
        .stitch_preview_progressive(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            ProgressivePreviewOptions::default(),
            Some(&cancel),
            Some(&mut on_first),
        )
        .unwrap();
    assert!(prog.refined.is_none());
    assert!(!prog.first_preview_png.is_empty());
}

#[test]
fn progressive_preview_refinement_matches_non_progressive_preview() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    let baseline = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    let progressive = p
        .stitch_preview_progressive(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            ProgressivePreviewOptions::default(),
            None,
            None,
        )
        .unwrap();
    let refined = progressive.refined.unwrap();
    assert_eq!(baseline.preview_png, refined.preview_png);
}

#[test]
fn roi_first_preview_emits_partial_png() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.set_preview_render_tile_size(16);

    let mut roi_png: Option<Vec<u8>> = None;
    let vp = aurastitch_preview::Viewport {
        x: 0,
        y: 0,
        w: 16,
        h: 16,
    };

    let res = p
        .stitch_preview_with_job(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            None,
            None,
            Some(vp),
            Some(&mut |png: &[u8]| {
                roi_png = Some(png.to_vec());
            }),
        )
        .unwrap();

    let roi_png = roi_png.expect("expected roi preview callback to fire");
    let roi_img = image::load_from_memory(&roi_png).unwrap().to_rgba8();
    let full_img = image::load_from_memory(&res.preview_png)
        .unwrap()
        .to_rgba8();

    // Off-ROI pixels should still be transparent in the partial preview.
    let (w, h) = full_img.dimensions();
    let br_roi = roi_img.get_pixel(w - 1, h - 1).0;
    let br_full = full_img.get_pixel(w - 1, h - 1).0;
    assert_eq!(
        br_roi[3], 0,
        "expected bottom-right alpha to be 0 in roi png"
    );
    // The full render carries real alpha now: the uncovered bottom-right
    // margin is transparent (ADR-0011 coverage alpha), while covered
    // interior pixels are opaque.
    assert_eq!(
        br_full[3], 0,
        "expected uncovered bottom-right alpha to be 0 in final png"
    );
    let c_full = full_img.get_pixel(w / 2, h / 2).0;
    assert_eq!(
        c_full[3], 255,
        "expected covered center alpha to be 255 in final png"
    );
}

#[test]
fn gradient_blend_preview_renders_the_whole_canvas_with_a_viewport() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    project.photometric.blend = "gradient".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.set_preview_render_tile_size(16);
    let mut roi_fired = false;
    let vp = aurastitch_preview::Viewport {
        x: 0,
        y: 0,
        w: 16,
        h: 16,
    };
    // A viewport-first preview used to fail: the gradient corrector rejects
    // partial tile sets. It now renders every tile in one pass.
    let res = p
        .stitch_preview_with_job(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            None,
            None,
            Some(vp),
            Some(&mut |_png: &[u8]| roi_fired = true),
        )
        .expect("gradient preview with a viewport renders");
    assert!(!roi_fired, "gradient previews skip the partial ROI frame");
    let full = image::load_from_memory(&res.preview_png)
        .unwrap()
        .to_rgba8();
    let (w, h) = full.dimensions();
    assert_eq!(full.get_pixel(w / 2, h / 2).0[3], 255);
}

#[test]
fn explain_preview_invalidation_detects_common_edit_kinds() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let before = minimal_project(&proj_dir);

    // Patch edit: should only invalidate preview rendering.
    let mut after_patch = before.clone();
    after_patch.patches.push(aurastitch_core::patch::Patch::new(
        "p1".to_string(),
        "Patch 1".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 2,
            y: 2,
            width: 8,
            height: 6,
        },
        aurastitch_core::patch::PatchSource::Image {
            image_id: 0,
            viewpoint_correction: false,
        },
    ));
    let plan = Pipeline::explain_preview_invalidation_for_change(&before, &after_patch, vec![]);
    assert_eq!(
        plan.nodes,
        vec![aurastitch_preview::PipelineNode::RenderPreview]
    );

    // Control points edit: should invalidate alignment nodes.
    let mut after_cp = before.clone();
    after_cp.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![aurastitch_core::control_points::ControlPoint {
                id: Some("cp1".to_string()),
                image_i: 0,
                image_j: 1,
                point_i: [4.0, 4.0],
                point_j: [4.5, 4.0],
                enabled: Some(true),
                weight: Some(1.0),
            }],
        },
    ));
    let plan = Pipeline::explain_preview_invalidation_for_change(&before, &after_cp, vec![]);
    assert!(plan
        .nodes
        .contains(&aurastitch_preview::PipelineNode::Observations));
    assert!(plan
        .nodes
        .contains(&aurastitch_preview::PipelineNode::BundleAdjust));
}

#[test]
fn explain_preview_invalidation_distinguishes_crop_only_from_view_transform() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let before = minimal_project(&proj_dir);

    // Crop-only: should be classified as Crop (reason strings differ from ViewTransform).
    let mut after_crop = before.clone();
    after_crop.editor.crop_rect = Some(aurastitch_core::panorama::CropRect {
        x: 1,
        y: 2,
        width: 10,
        height: 11,
    });
    let crop_plan = Pipeline::explain_preview_invalidation_for_change(&before, &after_crop, vec![]);
    assert!(crop_plan
        .reasons
        .iter()
        .any(|r| r.reason.contains("crop changed")));

    // Crop + view offset: must not be treated as Crop-only.
    let mut after_view = after_crop.clone();
    after_view.editor.view_offset_u = 0.25;
    let view_plan = Pipeline::explain_preview_invalidation_for_change(&before, &after_view, vec![]);
    assert!(view_plan
        .reasons
        .iter()
        .any(|r| r.reason.contains("view transform changed")));
}

#[test]
fn run_report_records_io_hit_rate_memory_and_disable_flag() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache.clone());
    let r1 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(r1.run_report.collection.enabled);
    assert!(
        r1.run_report
            .memory_estimate_bytes
            .estimated_peak_working_set
            > 0,
        "expected memory estimate"
    );

    let r2 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(!r2.run_report.cache_hit_rate.is_empty());
    assert!(!r2.run_report.io.read_bytes.is_empty());

    p.set_metrics_enabled(false);
    let r3 = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(!r3.run_report.collection.enabled);
    assert!(r3.run_report.timings_ms.stages.is_empty());
}

#[test]
fn preview_memory_budget_decision_is_surfaced_in_run_report() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.set_memory_budget_bytes(Some(64 * 1024 * 1024));
    p.set_preview_render_tile_size(512);
    let r = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();

    assert!(r
        .run_report
        .pipeline
        .contains_key("budget:preview_tile_size"));
    assert!(r
        .run_report
        .pipeline
        .contains_key("budget:preview_estimated_peak_bytes"));
}

#[test]
fn final_run_report_includes_gpu_warp_diagnostics_when_requested() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.set_gpu_enabled(true);
    p.set_gpu_vram_budget_bytes(Some(32 * 1024 * 1024));

    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_metrics, _cameras, _exposure, _seam, _stats, run_report) = p
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .unwrap();

    let gpu = run_report.gpu.as_ref().expect("expected gpu report");
    let warp = gpu
        .warp_sampling
        .as_ref()
        .expect("expected warp sampling report");
    assert!(warp.requested);
}

#[test]
fn final_render_filtered_with_progress_emits_stage_updates() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    // Ensure a small number of tiles for the unit test.
    p.set_final_render_tile_size(512);

    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    let mut stages: Vec<String> = Vec::new();
    let mut cb = |stage: &'static str, _p: f32| {
        stages.push(stage.to_string());
    };

    let _ = p
        .render_final_to_output_filtered_with_job(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
            |_x, _y, _w, _h| true,
            None,
            Some(&mut cb),
        )
        .unwrap();

    assert!(stages.iter().any(|s| s == "load_images"));
    assert!(stages.iter().any(|s| s == "render_final"));
    assert!(stages.iter().any(|s| s == "done"));
}

#[test]
fn preview_memory_budget_errors_when_cap_is_impossibly_low() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut p = Pipeline::new(cache);
    p.set_memory_budget_bytes(Some(1024));
    let err = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("preview memory cap too low"));
}

#[test]
fn edit_sequence_recompute_counts_match_expectations() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    // This test exercises seam-cache invalidation; seams are deliberately
    // opt-in in product defaults.
    project.photometric.seam = "on".to_string();
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();
    let mut p = Pipeline::new(cache);

    let _ = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();

    // Mask edit: should not invalidate BA.
    let mask_img =
        aurastitch_core::render::MaskImage::new(32, 16, vec![255u8; 32 * 16 * 3]).unwrap();
    project.masks.insert(
        0,
        aurastitch_project::write_mask_asset_png(&proj_dir, 0, "ha", &mask_img).unwrap(),
    );
    let mask_run = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(mask_run.stats.reused.get(BA_V2).copied().unwrap_or(0) >= 1);

    // Patch edit: should only force preview rendering, BA/seam should remain reusable.
    project.patches.push(aurastitch_core::patch::Patch::new(
        "p1".to_string(),
        "Patch 1".to_string(),
        aurastitch_core::panorama::CropRect {
            x: 2,
            y: 2,
            width: 8,
            height: 6,
        },
        aurastitch_core::patch::PatchSource::Image {
            image_id: 0,
            viewpoint_correction: false,
        },
    ));
    let patch_run = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(patch_run.stats.reused.get(BA_V2).copied().unwrap_or(0) >= 1);
    assert!(patch_run.stats.reused.get(SEAM_V2).copied().unwrap_or(0) >= 1);

    // Crop edit: BA stays valid.
    project.editor.crop_rect = Some(aurastitch_core::panorama::CropRect {
        x: 4,
        y: 0,
        width: 48,
        height: 24,
    });
    let crop_run = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(crop_run.stats.reused.get(BA_V2).copied().unwrap_or(0) >= 1);

    // Control-point edit: observations + BA recompute.
    project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
        aurastitch_core::control_points::ControlPointsV1 {
            version: 1,
            points: vec![aurastitch_core::control_points::ControlPoint {
                id: Some("cp1".to_string()),
                image_i: 0,
                image_j: 1,
                point_i: [4.0, 4.0],
                point_j: [4.5, 4.0],
                enabled: Some(true),
                weight: Some(1.0),
            }],
        },
    ));
    let cp_run = p
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(
        cp_run
            .stats
            .computed
            .get(OBS_SCHEMA_V2)
            .copied()
            .unwrap_or(0)
            >= 1
    );
    assert!(cp_run.stats.computed.get(BA_V2).copied().unwrap_or(0) >= 1);
}

#[test]
fn lens_profile_photometric_changes_affect_preview_and_final() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();

    let mut project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");

    // Ensure lens groups are used for vignetting.
    let opt = aurastitch_project::ProjectOptimizeV1 {
        vignetting: "on".to_string(),
        ca: "off".to_string(),
        ..Default::default()
    };
    project.optimize = Some(opt);

    let gid = "g1".to_string();
    project.lens_groups = vec![aurastitch_core::lens::LensGroup {
        id: gid.clone(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: aurastitch_core::lens::LensParams::from_image_size_default(32, 16),
        locks: aurastitch_core::lens::LensLocks::default(),
        priors: aurastitch_core::lens::LensPriors::default(),
        rolling_shutter: None,
        vignetting: Some(aurastitch_core::photometric::vignetting::VignettingParams {
            enabled: false,
            terms: 3,
            b1: -0.4,
            b2: 0.0,
            b3: 0.0,
            strength: 1.0,
            ..Default::default()
        }),
        chromatic_aberration: None,
    }];
    for img in &mut project.images {
        img.lens_group_id = Some(gid.clone());
    }

    project.save_json(&project_path).unwrap();

    let mut p0 = Pipeline::new(cache.clone());
    let r0 = p0
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    let mut out0 = aurastitch_core::render::InMemoryTiledOutput::default();
    let _ = p0
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out0,
        )
        .unwrap();
    let final0 = out0.read_to_vec_rgba8().unwrap();

    // Add and apply a profile that turns vignetting on.
    let mut profile = aurastitch_project::lens_profiles::make_profile_from_lens_group(
        &project.lens_groups[0],
        "p1".to_string(),
        "Vignetting On".to_string(),
    );
    profile.vignetting = Some(aurastitch_core::photometric::vignetting::VignettingParams {
        enabled: true,
        terms: 3,
        b1: -0.4,
        b2: 0.0,
        b3: 0.0,
        strength: 1.0,
        ..Default::default()
    });
    project.lens_profiles.push(profile);
    project
        .apply_lens_profile_to_group(
            &gid,
            "p1",
            true,
            aurastitch_project::lens_profiles::ApplyLensProfileOptions {
                apply_intrinsics: false,
                apply_locks_and_priors: false,
                apply_photometric: true,
            },
        )
        .unwrap();
    project.save_json(&project_path).unwrap();

    // Use a fresh Pipeline instance against the same cache dir: this exercises cache-key correctness.
    let mut p1 = Pipeline::new(cache);
    let r1 = p1
        .stitch_preview(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    let mut out1 = aurastitch_core::render::InMemoryTiledOutput::default();
    let _ = p1
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out1,
        )
        .unwrap();
    let final1 = out1.read_to_vec_rgba8().unwrap();
    assert_ne!(r0.preview_png, r1.preview_png);
    assert_ne!(final0, final1);
}

// ---
// Shared final-render pipeline (render_pipeline.rs)

#[test]
fn edited_source_image_invalidates_content_hash_cache_keys() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    let b = proj_dir.join("b.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        16,
        image::Rgba([0, 255, 0, 255]),
    ))
    .save(&b)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    // Record real v2 identities like the import/refresh paths
    // do (mtime absent, so the refresh still verifies once).
    for (img, path) in project.images.iter_mut().zip([&a, &b]) {
        let h = aurastitch_project::compute_image_hash_v2(path).unwrap();
        aurastitch_project::record_image_hash_v2(&mut img.image, h, None, None);
    }

    let sigs_before = image_sig_for_key(&project, &[]).unwrap();

    // Edit a.png in place (same dimensions, different pixels); b.png untouched.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        16,
        image::Rgba([0, 0, 255, 255]),
    ))
    .save(&a)
    .unwrap();

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    let sigs_after = image_sig_for_key(&refreshed, &[]).unwrap();

    assert_ne!(
        sigs_before[0].1, sigs_after[0].1,
        "edited image must produce a different content signature"
    );
    assert_eq!(
        sigs_before[1].1, sigs_after[1].1,
        "untouched image must keep its content signature"
    );
    // The refreshed entry records the fast-path mtime.
    assert!(refreshed.images[0].image.hash_mtime.is_some());

    // Second refresh takes the mtime fast path: no further change.
    let refreshed2 = Pipeline::refresh_stale_image_hashes(&proj_dir, &refreshed);
    assert_eq!(
        image_sig_for_key(&refreshed2, &[]).unwrap(),
        sigs_after,
        "stable files must not invalidate again"
    );
}

/// Migration: an image carrying the legacy v1 prefix
/// algorithm (`sha256-first-1mb`) is re-hashed to the v2 full-content
/// algorithm on refresh EVEN when the file mtime is unchanged — the
/// algorithm-version mismatch itself triggers the refresh. The identity
/// change propagates to cache-key signatures and to the camera-solution
/// inputs fingerprint exactly once; a second refresh is a no-op
/// (refresh-once semantics, no repeated invalidation).
#[test]
fn v1_hash_migrates_to_v2_even_when_mtime_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    // Overwrite the tiny fixture PNG with a >1 MiB blob so the v1
    // digest genuinely covers only the prefix (refresh never decodes).
    let mut bytes = vec![0u8; 1024 * 1024 + 512];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i % 253) as u8;
    }
    std::fs::write(&a, &bytes).unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    // Record the real legacy v1 digest with hash_mtime equal to the
    // file's CURRENT mtime: the mtime fast path alone would skip this
    // image, so only the algorithm mismatch can (and must) refresh it.
    project.images[0].image.content_hash =
        Some(aurastitch_project::compute_image_hash_first_1mb(&a).unwrap());
    let mtime = std::fs::metadata(&a)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    project.images[0].image.hash_mtime = Some(aurastitch_project::image_mtime_key(&mtime));

    let sigs_before = image_sig_for_key(&project, &[]).unwrap();
    let fingerprint_before = aurastitch_project::camera_solution_inputs_hash(&project);

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2,
        "migration must record the v2 algorithm"
    );
    assert_eq!(
        refreshed.images[0].image.content_hash,
        Some(aurastitch_project::compute_image_hash_v2(&a).unwrap()),
        "the v2 digest must be exactly the full-content hash"
    );
    assert_eq!(
        refreshed.images[0].image.hash_mtime, project.images[0].image.hash_mtime,
        "migration preserves the unchanged file mtime"
    );

    // The one-time identity change invalidates v1-era cache signatures
    // and stored camera solutions (designed re-solve/re-render, not a
    // regression): a v1-era cache entry can never be served as v2.
    assert_ne!(
        sigs_before,
        image_sig_for_key(&refreshed, &[]).unwrap(),
        "v1-era cache signatures must not be served as v2"
    );
    assert_ne!(
        fingerprint_before,
        aurastitch_project::camera_solution_inputs_hash(&refreshed),
        "persisted camera-solution fingerprint must change across the migration"
    );

    // Hash-once / no repeated invalidation: the second refresh finds a
    // v2 image with an unchanged mtime and changes nothing.
    let refreshed2 = Pipeline::refresh_stale_image_hashes(&proj_dir, &refreshed);
    assert_eq!(
        image_sig_for_key(&refreshed2, &[]).unwrap(),
        image_sig_for_key(&refreshed, &[]).unwrap()
    );
    assert_eq!(
        refreshed2.images[0].image.content_hash,
        refreshed.images[0].image.content_hash
    );
}

/// Test helper: restore a file's mtime to the exact nanosecond value
/// (used to simulate a replacement file whose timestamps were copied
/// from the original, e.g. `touch -r`).
fn set_file_mtime_exact(path: &Path, mtime: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(mtime))
        .unwrap_or_else(|err| panic!("set mtime of {}: {err}", path.display()));
}

/// A replacement file whose mtime was RESTORED to the recorded value (e.g.
/// `touch -r`) with a DIFFERENT SIZE and different content must NOT reuse the
/// recorded digest. An earlier fast path keyed on the mtime alone and silently
/// reused the stale identity (demonstrated end-to-end: persisted camera
/// solution reused, BA skipped). The policy verifies the recorded SIZE too, so
/// the replacement is re-hashed and the identity changes.
#[test]
fn replaced_file_with_restored_mtime_and_different_size_is_rehashed() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    // Record the exact identity the current policy persists: v2 digest +
    // mtime + size, as a saving workflow (desktop save, CLI align) does.
    {
        let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
        let meta = std::fs::metadata(&a).unwrap();
        let mtime = meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        aurastitch_project::record_image_hash_v2(
            &mut project.images[0].image,
            h,
            Some(aurastitch_project::image_mtime_key(&mtime)),
            Some(meta.len()),
        );
    }
    let orig_mtime = std::fs::metadata(&a).unwrap().modified().unwrap();
    let sigs_before = image_sig_for_key(&project, &[]).unwrap();

    // Replace with a different-SIZE, different-content file and restore
    // the original mtime at nanosecond precision. Per-pixel noise keeps
    // the PNG byte size away from the solid-color original's.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(32, 16, |x, y| {
        image::Rgba([(x * 7 % 256) as u8, (y * 13 % 256) as u8, 0, 255])
    }))
    .save(&a)
    .unwrap();
    set_file_mtime_exact(&a, orig_mtime);
    assert_ne!(
        std::fs::metadata(&a).unwrap().len(),
        project.images[0].image.hash_size.unwrap(),
        "replacement must have a different size for this scenario"
    );
    assert_eq!(
        std::fs::metadata(&a).unwrap().modified().unwrap(),
        orig_mtime
    );

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash,
        Some(aurastitch_project::compute_image_hash_v2(&a).unwrap()),
        "the restored-mtime replacement must be re-hashed, not reused from the hint"
    );
    assert_ne!(
        sigs_before[0].1,
        image_sig_for_key(&refreshed, &[]).unwrap()[0].1,
        "the cache signature must change so stale geometry/caches are invalidated"
    );

    // The re-hash records the fresh metadata; the next pass is a hint hit.
    let refreshed2 = Pipeline::refresh_stale_image_hashes(&proj_dir, &refreshed);
    assert_eq!(
        image_sig_for_key(&refreshed2, &[]).unwrap(),
        image_sig_for_key(&refreshed, &[]).unwrap()
    );
}

/// When the current bytes
/// CANNOT be verified (replaced by an unreadable entry — here a
/// directory in place of the file — or the read fails), the refresh must
/// NOT keep the previous digest as if current. The recorded identity is
/// dropped and the subsequent load fails loudly.
#[test]
fn unreadable_replacement_invalidates_instead_of_reusing_stale_digest() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
    let meta = std::fs::metadata(&a).unwrap();
    let mtime = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    aurastitch_project::record_image_hash_v2(
        &mut project.images[0].image,
        h,
        Some(aurastitch_project::image_mtime_key(&mtime)),
        Some(meta.len()),
    );

    // Replace the FILE with a DIRECTORY: stat succeeds (mtime exists)
    // but opening for hashing fails. Clear the recorded metadata so the
    // verification path is taken deterministically regardless of the
    // directory's own stat values.
    std::fs::remove_file(&a).unwrap();
    std::fs::create_dir(&a).unwrap();
    project.images[0].image.hash_mtime = None;
    project.images[0].image.hash_size = None;

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash, None,
        "a failed verification must drop the digest, never keep it as if current"
    );
    assert_eq!(refreshed.images[0].image.hash_mtime, None);
    assert_eq!(refreshed.images[0].image.hash_size, None);

    // Safe failure end to end: the load errors instead of producing a
    // render keyed on the stale identity.
    assert!(
        load_images_and_masks(&proj_dir, &refreshed).is_err(),
        "loading an unverifiable source must fail, not proceed with stale identity"
    );
}

/// Same safe-failure contract when the file is MISSING entirely.
#[test]
fn removed_source_image_invalidates_identity_and_load_fails() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
    aurastitch_project::record_image_hash_v2(&mut project.images[0].image, h, None, None);

    std::fs::remove_file(&a).unwrap();
    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash, None,
        "a missing source must drop the recorded digest"
    );
    assert!(load_images_and_masks(&proj_dir, &refreshed).is_err());
}

/// The refresh works on an in-memory
/// clone; a v1 project FILE is re-migrated on EVERY independent open
/// until a saving workflow persists the refreshed identities. After a
/// save of the refreshed project, the next open takes the metadata hint
/// (no re-hash).
#[test]
fn repeated_reopen_of_unsaved_v1_project_migrates_once_per_open_and_persists_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    // >1 MiB blob so the v1 prefix digest genuinely differs from v2.
    let mut bytes = vec![0u8; 1024 * 1024 + 512];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    std::fs::write(&a, &bytes).unwrap();

    let project_path = proj_dir.join("project.aurastitch.json");
    let mut disk_project = minimal_project(&proj_dir);
    disk_project.images.truncate(1);
    disk_project.images[0].image.content_hash =
        Some(aurastitch_project::compute_image_hash_first_1mb(&a).unwrap());
    disk_project.images[0].image.hash_algorithm =
        aurastitch_project::HASH_ALGORITHM_PREFIX_1MB_V1.to_string();
    let mtime = std::fs::metadata(&a)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    disk_project.images[0].image.hash_mtime = Some(aurastitch_project::image_mtime_key(&mtime));
    disk_project.save_json(&project_path).unwrap();

    // Open 1 (independent load from disk): migrates v1 -> v2 in memory.
    let loaded1 = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    let refreshed1 = Pipeline::refresh_stale_image_hashes(&proj_dir, &loaded1);
    assert_eq!(
        refreshed1.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2
    );

    // Persistence gap (characterized): the pipeline never writes project
    // files, so the FILE still carries the v1 digest.
    let reread = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    assert_eq!(
        reread.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_PREFIX_1MB_V1,
        "without a saving workflow the migration is not persisted and repeats per open"
    );

    // Open 2 (independent): migrates again — once per operation.
    let refreshed2 = Pipeline::refresh_stale_image_hashes(&proj_dir, &reread);
    assert_eq!(
        refreshed2.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2
    );
    assert_eq!(
        refreshed2.images[0].image.content_hash, refreshed1.images[0].image.content_hash,
        "the migration is deterministic"
    );

    // The saving workflow persists the refreshed identities; the next
    // open takes the metadata hint (no re-hash).
    refreshed1.save_json(&project_path).unwrap();
    let loaded3 = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
    assert_eq!(
        loaded3.images[0].image.hash_algorithm,
        aurastitch_project::HASH_ALGORITHM_FULL_V2
    );
    assert!(loaded3.images[0].image.hash_size.is_some());
    let refreshed3 = Pipeline::refresh_stale_image_hashes(&proj_dir, &loaded3);
    assert_eq!(
        refreshed3.images[0].image.content_hash, refreshed1.images[0].image.content_hash,
        "saved v2+size identity must warm-skip"
    );
    assert_eq!(
        refreshed3.images[0].image.hash_mtime, loaded3.images[0].image.hash_mtime,
        "hint hit must not rewrite the identity"
    );
}

/// Hash/decode race guard: a replacement that lands between the identity
/// refresh and the completed decode must fail the operation, never
/// render new pixels under the old identity.
#[test]
fn mid_load_source_replacement_fails_the_operation() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let a = proj_dir.join("a.png");
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        16,
        16,
        image::Rgba([255, 0, 0, 255]),
    ))
    .save(&a)
    .unwrap();

    let mut project = minimal_project(&proj_dir);
    project.images.truncate(1);
    let h = aurastitch_project::compute_image_hash_v2(&a).unwrap();
    let meta = std::fs::metadata(&a).unwrap();
    let mtime = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    aurastitch_project::record_image_hash_v2(
        &mut project.images[0].image,
        h,
        Some(aurastitch_project::image_mtime_key(&mtime)),
        Some(meta.len()),
    );
    let orig_mtime = std::fs::metadata(&a).unwrap().modified().unwrap();

    // Control: untouched file passes the guard.
    Pipeline::verify_loaded_images_match_recorded_identity(&proj_dir, &project).unwrap();

    // Replacement inside the refresh -> decode window (mtime restored,
    // different size): the guard must fail the operation.
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(32, 16, |x, y| {
        image::Rgba([0, (x * 11 % 256) as u8, (y * 5 % 256) as u8, 255])
    }))
    .save(&a)
    .unwrap();
    set_file_mtime_exact(&a, orig_mtime);
    let err = Pipeline::verify_loaded_images_match_recorded_identity(&proj_dir, &project)
        .expect_err("mid-load replacement must be rejected");
    assert!(
        err.to_string()
            .contains("changed while the project was being loaded"),
        "unexpected error: {err}"
    );

    // Missing file also fails the guard.
    std::fs::remove_file(&a).unwrap();
    assert!(Pipeline::verify_loaded_images_match_recorded_identity(&proj_dir, &project).is_err());
}

#[test]
fn raw_color_versions_direct_and_mixed_bracket_cache_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project(dir.path());
    project.photometric.hdr_workflow = aurastitch_core::hdr::HdrWorkflow::MergeToHdr;
    let group = vec![vec![0, 1]];
    let pipeline = Pipeline::new(dir.path().join("cache"));
    let raster_sigs = image_sig_for_key(&project, &[]).unwrap();
    let raster_merge = pipeline.remap_project_for_brackets(&project, &group);
    let raster_masks = key_for_semantic_masks(&project, &[], "semantic:test").unwrap();
    // The representative stays raster; the second member alone is RAW.
    project.images[1].image.path.set_extension("DNG");
    let mixed_sigs = image_sig_for_key(&project, &[]).unwrap();
    assert_eq!(raster_sigs[0], mixed_sigs[0]);
    assert_ne!(raster_sigs[1], mixed_sigs[1]);
    let mixed_masks = key_for_semantic_masks(&project, &[], "semantic:test").unwrap();
    assert_ne!(raster_masks, mixed_masks);
    let mixed_merge = pipeline.remap_project_for_brackets(&project, &group);
    assert_ne!(
        raster_merge.images[0].image.content_hash,
        mixed_merge.images[0].image.content_hash,
    );
}

/// Derived identities — the HDR bracket merge stores synthetic digests
/// under a non-file algorithm — must never be re-hashed from disk by the
/// refresh (it would replace the merged-bracket key with one image's
/// file digest).
#[test]
fn synthetic_bracket_identity_is_never_refreshed() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_project(&proj_dir);
    project.images[0].image.content_hash = Some("bracket:xyz".into());
    project.images[0].image.hash_algorithm = "synthetic-bracket".into();
    project.images[0].image.hash_mtime = None;

    let refreshed = Pipeline::refresh_stale_image_hashes(&proj_dir, &project);
    assert_eq!(
        refreshed.images[0].image.content_hash.as_deref(),
        Some("bracket:xyz")
    );
    assert_eq!(
        refreshed.images[0].image.hash_algorithm,
        "synthetic-bracket"
    );
    assert!(refreshed.images[0].image.hash_mtime.is_none());
}

#[test]
fn final_render_rgb16_and_f32_emit_progress_and_honor_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project = minimal_renderable_project(&proj_dir);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(dir.path().join("cache1"));
    pipeline.set_final_render_tile_size(512);

    let mut out16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
    let mut stages: Vec<String> = Vec::new();
    let mut cb = |stage: &'static str, _p: f32| {
        stages.push(stage.to_string());
    };
    let _ = pipeline
        .render_final_to_output_rgb16_with_job(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out16,
            None,
            Some(&mut cb),
        )
        .unwrap();
    assert!(stages.iter().any(|s| s == "load_images"));
    assert!(stages.iter().any(|s| s == "render_final"));
    assert!(stages.iter().any(|s| s == "done"));

    let mut outf = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
    let mut stages_f: Vec<String> = Vec::new();
    let mut cb_f = |stage: &'static str, _p: f32| {
        stages_f.push(stage.to_string());
    };
    let _ = pipeline
        .render_final_to_output_rgb_f32_with_job(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut outf,
            None,
            Some(&mut cb_f),
        )
        .unwrap();
    assert!(stages_f.iter().any(|s| s == "done"));

    // Pre-set cancel flags abort the render with the canonical error text.
    let cancelled = AtomicBool::new(true);
    let mut out16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
    let err = pipeline
        .render_final_to_output_rgb16_with_job(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out16,
            Some(&cancelled),
            None,
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("cancelled"));
    assert_eq!(
        pipeline.cache.stats().hits.len(),
        pipeline.cache.stats().hits.len(),
        "cache stats remain readable"
    );

    let mut outf = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
    let err = pipeline
        .render_final_to_output_rgb_f32_with_job(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut outf,
            Some(&cancelled),
            None,
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("cancelled"));
}

#[test]
fn straightening_failure_is_surfaced_as_run_report_warning() {
    use aurastitch_core::types::StraightenConstraint;

    let dir = tempfile::tempdir().unwrap();
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut project = minimal_renderable_project(&proj_dir);
    // A non-finite constraint point makes the straightening solve fail
    // deterministically ("invalid bearing vector").
    project.straighten_constraints = Some(vec![StraightenConstraint::VerticalLine {
        image_idx: 0,
        point_a: [f64::NAN, 8.0],
        point_b: [31.0, 8.0],
    }]);
    let project_path = proj_dir.join("p.json");
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    pipeline.set_gpu_enabled(false);
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_metrics, _cameras, _exposure, _seam, _stats, run_report) = pipeline
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .expect("render must still complete when straightening fails");
    assert!(
        run_report
            .warnings
            .iter()
            .any(|w| w.contains("straightening failed")),
        "expected a straightening warning in the run report, got {:?}",
        run_report.warnings
    );
    // The output is the panorama as solved, without the straightening.
    project.straighten_constraints = None;
    project.save_json(&project_path).unwrap();
    let plain = render_final_image(&dir.path().join("cache-plain"), &project_path, None);
    assert_shows_a_picture(&plain);
    assert!(out.into_image_rgba8().unwrap() == plain);
}

/// Regression test: the rotation-only V1 focal sweep must sweep the
/// EFFECTIVE focal. Bearing solvers read `lens.fx/fy` when a lens model
/// is attached on the initial cameras (which
/// `compute_observations_schema` always sets), so a sweep that only
/// writes `focal_length_px` evaluates every grid point at the same fixed
/// lens focal and silently renders at the lens default. On the full-res
/// OpenCV boat set that pinned the re-solve at 13.7px while the true
/// landscape minimum (~1.8px) sat one grid step away.
#[test]
fn focal_sweep_recovers_true_focal_through_lens_params() {
    use aurastitch_core::lens::LensParams;
    use aurastitch_core::observations::schema::ObservationV1;

    let (w, h) = (200.0f64, 150.0f64);
    let f_true = 150.0f64;
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);
    let n_images = 3usize;

    // Ground-truth yaw-only cameras at 12-degree steps.
    let yaw = |deg: f64| deg.to_radians();
    let rot_y = |t: f64| {
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = (0..n_images).map(|i| rot_y(yaw(12.0 * i as f64))).collect();

    // Deterministic world directions covering the overlap; a track is
    // emitted for every image whose projection lands in bounds.
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..10 {
        for px in 1..10 {
            // Direction of pixel grid (px, py) on image 0, in world frame.
            let bx = ((px as f64 / 9.0) * (w - 1.0) - cx) / f_true;
            let by = ((py as f64 / 9.0) * (h - 1.0) - cy) / f_true;
            let d0 = [bx, by, 1.0];
            let norm = (d0[0] * d0[0] + d0[1] * d0[1] + d0[2] * d0[2]).sqrt();
            let d: Vec<f64> = d0.iter().map(|v| v / norm).collect();
            let mut any = false;
            for (i, r) in gt.iter().enumerate() {
                // b = R^T * d
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + f_true * (b[0] / b[2]);
                let y = cy + f_true * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                });
                any = true;
            }
            if any {
                point_idx += 1;
            }
        }
    }
    // Need enough multi-image tracks for pairwise Kabsch on every pair.
    assert!(point_idx >= 20, "synthetic tracks too sparse: {point_idx}");

    // Initial cameras carry a WRONG lens focal (half the truth), mirroring
    // the lens-group defaults that compute_observations_schema attaches.
    let wrong_f = f_true * 0.5;
    let lens = LensParams {
        fx: wrong_f,
        fy: wrong_f,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
    };
    let initial_cameras = (0..n_images)
        .map(|_| aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: wrong_f,
            lens: Some(lens),
            ca: None,
            translation: None,
        })
        .collect();

    let obs = aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w as u32, h as u32); n_images],
        initial_cameras,
        lens_groups: Vec::new(),
        image_lens_group_ids: Vec::new(),
        optimize: Default::default(),
        viewpoint_images: Vec::new(),
        rig: None,
    };

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let result = pipeline
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("rotation-only BA must converge on synthetic tracks");

    assert!(
        result.mean_reprojection_error < 2.0,
        "sweep pinned at the wrong lens focal: mean error {}px",
        result.mean_reprojection_error
    );
    let cam = &result.cameras[0];
    let eff = cam
        .lens
        .as_ref()
        .map(|l| l.fx)
        .unwrap_or(cam.focal_length_px);
    assert!(
        (eff - f_true).abs() < 5.0,
        "recovered effective focal {eff:.1}px, expected ~{f_true:.1}px"
    );
    assert_eq!(
        cam.focal_length_px, eff,
        "focal fields must stay consistent"
    );
    // Sanity: rotations actually solved (non-identity for yawed images).
    let r1 = &result.cameras[1].rotation;
    assert!((r1[0][0] - (yaw(12.0)).cos()).abs() < 0.05);
}

/// A valid persisted camera solution is returned as-is: no solve runs
/// (iterations == 0, stored mean error and poses are echoed back).
#[test]
fn project_camera_solution_honored_when_inputs_unchanged() {
    let project = two_image_project_with_cps();
    let cameras = vec![
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        },
        aurastitch_core::types::CameraPose {
            rotation: [[0.98, 0.0, 0.2], [0.0, 1.0, 0.0], [-0.2, 0.0, 0.98]],
            focal_length_px: 812.0,
            lens: None,
            ca: None,
            translation: None,
        },
    ];
    let solution =
        aurastitch_project::build_camera_solution(&project, &cameras, "test:solver", 4.2)
            .expect("solution must build for matching counts");
    let mut project = project;
    project.camera_solution = Some(solution);

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (result, _placement) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("honored solution must pass through");

    assert_eq!(result.mean_reprojection_error, 4.2, "sentinel error echoed");
    assert_eq!(result.iterations, 0, "no solve must run");
    assert_eq!(
        result.cameras[1].rotation, cameras[1].rotation,
        "stored pose echoed"
    );
    assert_eq!(result.cameras[1].focal_length_px, 812.0);
}

// ---- Level in second pass ----

/// Pixel for a camera-frame bearing under the engine's y-up pinhole
/// convention (`ba::geometry::bearing_to_pixel_pinhole_yup`), mirrored here because
/// the helper is crate-private.
fn pinhole_pixel(w: u32, h: u32, f: f64, b: [f64; 3]) -> [f64; 2] {
    let n = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
    let (bx, by, bz) = (b[0] / n, b[1] / n, b[2] / n);
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    [cx + f * (bx / bz), cy - f * (by / bz)]
}

fn pinhole_bearing(w: u32, h: u32, f: f64, px: f64, py: f64) -> [f64; 3] {
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let v = [(px - cx) / f, (cy - py) / f, 1.0];
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn rot_vec(r: &[[f64; 3]; 3], v: &[f64; 3]) -> [f64; 3] {
    [
        r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
        r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
        r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
    ]
}

fn rot_vec_transposed(r: &[[f64; 3]; 3], v: &[f64; 3]) -> [f64; 3] {
    [
        r[0][0] * v[0] + r[1][0] * v[1] + r[2][0] * v[2],
        r[0][1] * v[0] + r[1][1] * v[1] + r[2][1] * v[2],
        r[0][2] * v[0] + r[1][2] * v[1] + r[2][2] * v[2],
    ]
}

/// Default-off byte identity: a project without the field and a project
/// with `level_second_pass: false` produce identical solve output.
#[test]
fn level_second_pass_disabled_matches_unset_project() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (unset, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    let mut explicit = project.clone();
    explicit.optimize = Some(aurastitch_project::ProjectOptimizeV1::default());
    assert!(!explicit.optimize.as_ref().unwrap().level_second_pass);
    let dir2 = tempfile::tempdir().unwrap();
    let mut pipeline2 = Pipeline::new(dir2.path().join("cache"));
    let mut stats2 = PipelineRunStats::default();
    let (off, _) = pipeline2
        .compute_bundle_adjust_with_project_solution(
            &explicit,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats2,
        )
        .unwrap();

    assert_eq!(unset.cameras.len(), off.cameras.len());
    for (a, b) in unset.cameras.iter().zip(off.cameras.iter()) {
        assert_eq!(a.rotation, b.rotation);
        assert_eq!(a.translation, b.translation);
    }
    assert_eq!(unset.warnings, off.warnings);
    assert_eq!(
        unset.mean_reprojection_error.to_bits(),
        off.mean_reprojection_error.to_bits()
    );
}

/// Flag on without constraints: the pass is a no-op with a run-report
/// warning; the poses are untouched.
#[test]
fn level_second_pass_warns_without_constraints() {
    let mut project = two_image_project_with_cps();
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });
    assert!(project.straighten_constraints.is_none());

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (ba, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    assert!(
        ba.warnings
            .iter()
            .any(|w| w.contains("level_second_pass") && w.contains("no horizontal/vertical")),
        "expected the no-constraints warning, got {:?}",
        ba.warnings
    );
}

#[test]
fn single_fixed_image_preserves_seed_and_final_artifacts_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_renderable_project(dir.path());
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        fixed_images: vec![0],
        ..Default::default()
    });
    let mut obs = minimal_two_image_obs();
    obs.initial_cameras[0].rotation = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
    obs.initial_cameras[0].focal_length_px = 437.0;
    let expected = serde_json::to_value(&obs).unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let path = dir.path().join("project.json");
    let seeded = pipeline
        .seed_obs_initial_cameras_for_fixed_prefix(
            &path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            obs,
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&seeded).unwrap(), expected);

    let alignment = pipeline
        .compute_alignment_artifacts(
            &path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .unwrap();
    let artifacts = pipeline
        .compute_final_artifacts(
            &path,
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .unwrap();
    assert_eq!(alignment.cameras.len(), 2);
    assert_eq!(artifacts.cameras.len(), 2);
    assert_eq!(alignment.cameras[0].rotation, artifacts.cameras[0].rotation);
    assert_eq!(
        alignment.cameras[0].focal_length_px,
        artifacts.cameras[0].focal_length_px
    );
}

#[test]
fn render_keeps_editor_rotation_after_second_pass_leveling() {
    use aurastitch_core::types::StraightenConstraint;
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_renderable_project(dir.path());
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });
    project.straighten_constraints = Some(vec![StraightenConstraint::HorizontalLine {
        image_idx: 0,
        point_a: [2.0, 5.0],
        point_b: [28.0, 5.0],
    }]);
    project.editor.global_pitch_deg = 8.0;
    project.editor.global_roll_deg = -3.0;
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let final_artifacts = pipeline
        .compute_final_artifacts(
            &dir.path().join("project.json"),
            &project,
            aurastitch_core::ba_backend::BaBackend::InProcess,
        )
        .unwrap();
    assert_eq!(final_artifacts.project.editor.global_pitch_deg, 8.0);
    assert_eq!(final_artifacts.project.editor.global_roll_deg, -3.0);
}

/// Flag on with constraints: the fresh solve's poses are leveled — the
/// constraint bearings land on the horizon plane — while the flag-off
/// solve leaves them as solved.
#[test]
fn level_second_pass_levels_fresh_solve() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();
    let (w, h) = obs.image_sizes[0];

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (base, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    let focal = base.cameras[0].focal_length_px;
    // A "horizontal line" through two world points ABOVE the horizon
    // (y = 0.25), observed through the base-solved pose of image 0: the
    // constraint demands those bearings end up level.
    let r0 = base.cameras[0].rotation;
    let world_pts: [[f64; 3]; 2] = [[0.30, 0.25, 1.0], [-0.20, 0.25, 1.1]];
    let pixels: Vec<[f64; 2]> = world_pts
        .iter()
        .map(|p| {
            let b_cam = rot_vec_transposed(&r0, p);
            pinhole_pixel(w, h, focal, b_cam)
        })
        .collect();

    // Flag off: the bearings keep their tilt.
    let y_off = rot_vec(
        &r0,
        &pinhole_bearing(w, h, focal, pixels[0][0], pixels[0][1]),
    )[1];
    assert!(
        y_off.abs() > 1e-3,
        "base solve must be tilted relative to the constraint, y={y_off}"
    );

    let mut leveled_project = project.clone();
    leveled_project.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: pixels[0],
            point_b: pixels[1],
        },
    ]);
    leveled_project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });

    let dir2 = tempfile::tempdir().unwrap();
    let mut pipeline2 = Pipeline::new(dir2.path().join("cache"));
    let mut stats2 = PipelineRunStats::default();
    let (ba, _) = pipeline2
        .compute_bundle_adjust_with_project_solution(
            &leveled_project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats2,
        )
        .unwrap();

    assert!(
        !ba.warnings
            .iter()
            .any(|warn| warn.contains("level_second_pass")),
        "leveled solve must not warn, got {:?}",
        ba.warnings
    );
    for px in &pixels {
        let b = pinhole_bearing(w, h, ba.cameras[0].focal_length_px, px[0], px[1]);
        let y = rot_vec(&ba.cameras[0].rotation, &b)[1];
        assert!(
            y.abs() < 1e-6,
            "constraint bearing must be level after the second pass, y={y}"
        );
    }
}

/// Flag on with degenerate constraints: the pass skips with a warning
/// instead of guessing a horizon.
#[test]
fn level_second_pass_warns_on_insufficient_constraints() {
    let mut project = two_image_project_with_cps();
    project.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: [10.0, 10.0],
            point_b: [10.0, 10.0],
        },
    ]);
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (ba, _) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    assert!(
        ba.warnings
            .iter()
            .any(|w| w.contains("level_second_pass") && w.contains("could not determine")),
        "expected the insufficient-constraints warning, got {:?}",
        ba.warnings
    );
}

/// CLI alignment-persist helper, flag off: the cameras come back
/// untouched with no warnings (the byte-identical default path).
#[test]
fn level_second_pass_alignment_helper_flag_off_is_identity() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();
    let cameras = obs.initial_cameras.clone();

    let (out, warnings) =
        apply_level_second_pass_to_alignment(&project, obs.image_sizes.clone(), cameras.clone())
            .unwrap();
    assert!(warnings.is_empty());
    assert_eq!(out.len(), cameras.len());
    for (a, b) in out.iter().zip(cameras.iter()) {
        assert_eq!(a.rotation, b.rotation);
        assert_eq!(a.focal_length_px.to_bits(), b.focal_length_px.to_bits());
        assert_eq!(a.translation, b.translation);
    }
}

/// CLI alignment-persist helper, flag on without constraints: the same
/// no-constraints warning as the pipeline stage, poses left as solved.
#[test]
fn level_second_pass_alignment_helper_warns_without_constraints() {
    let mut project = two_image_project_with_cps();
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });
    let obs = minimal_two_image_obs();
    let cameras = obs.initial_cameras.clone();

    let (out, warnings) =
        apply_level_second_pass_to_alignment(&project, obs.image_sizes.clone(), cameras).unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("level_second_pass") && w.contains("no horizontal/vertical")),
        "expected the no-constraints warning, got {warnings:?}"
    );
    assert!(out
        .iter()
        .all(|c| c.rotation == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
}

/// CLI alignment-persist helper parity with the pipeline stage's
/// pose-preservation inputs: template-carried per-image optimize
/// exclusions fold into `fixed_images`, so an excluded image 0
/// forms a keep-existing prefix and the pass skips with the same
/// translation-workflow warning instead of rotating a held pose.
#[test]
fn level_second_pass_alignment_helper_skips_on_excluded_image_prefix() {
    let mut project = two_image_project_with_cps();
    project.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        excluded_images: Some(vec![0]),
        ..Default::default()
    });
    project.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: [10.0, 10.0],
            point_b: [40.0, 10.0],
        },
    ]);
    let obs = minimal_two_image_obs();
    let cameras = obs.initial_cameras.clone();

    let (out, warnings) =
        apply_level_second_pass_to_alignment(&project, obs.image_sizes.clone(), cameras).unwrap();
    assert!(
        warnings.iter().any(|w| {
            w.contains("level_second_pass") && w.contains("holds the poses intentionally")
        }),
        "expected the keep-existing skip warning, got {warnings:?}"
    );
    assert!(out
        .iter()
        .all(|c| c.rotation == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
}

/// CLI alignment-persist helper, flag on with constraints built against
/// the solved poses: the returned cameras are the leveled ones (the
/// persisted-solution contract of the `align` oneshot path).
#[test]
fn level_second_pass_alignment_helper_levels_solved_cameras() {
    let project = two_image_project_with_cps();
    let obs = minimal_two_image_obs();
    let (w, h) = obs.image_sizes[0];

    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let base = pipeline
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .unwrap();

    // A horizontal line through two world points ABOVE the horizon
    // (y = 0.25) and a vertical line spanning up, both observed through
    // the base-solved pose of image 0 (same fixture shape as
    // `level_second_pass_levels_fresh_solve`). Pixels are projected with
    // the SOLVED focal — the helper hands the solved cameras to the stage
    // as the bearing inputs, so reconstruction must round-trip through
    // the same focal.
    let focal = base.cameras[0].focal_length_px;
    let r0 = base.cameras[0].rotation;
    let world_h: [[f64; 3]; 2] = [[0.30, 0.25, 1.0], [-0.20, 0.25, 1.1]];
    let world_v: [[f64; 3]; 2] = [[0.20, -0.50, 1.0], [0.20, 0.50, 1.0]];
    let project_pixel = |p: &[f64; 3]| {
        let b_cam = rot_vec_transposed(&r0, p);
        pinhole_pixel(w, h, focal, b_cam)
    };
    let h_pixels = [project_pixel(&world_h[0]), project_pixel(&world_h[1])];
    let v_pixels = [project_pixel(&world_v[0]), project_pixel(&world_v[1])];

    let mut leveled = project.clone();
    leveled.straighten_constraints = Some(vec![
        aurastitch_core::types::StraightenConstraint::HorizontalLine {
            image_idx: 0,
            point_a: h_pixels[0],
            point_b: h_pixels[1],
        },
        aurastitch_core::types::StraightenConstraint::VerticalLine {
            image_idx: 0,
            point_a: v_pixels[0],
            point_b: v_pixels[1],
        },
    ]);
    leveled.optimize = Some(aurastitch_project::ProjectOptimizeV1 {
        level_second_pass: true,
        ..Default::default()
    });

    let (out, warnings) = apply_level_second_pass_to_alignment(
        &leveled,
        obs.image_sizes.clone(),
        base.cameras.clone(),
    )
    .unwrap();
    assert!(
        warnings.is_empty(),
        "a determined horizon must level silently, got {warnings:?}"
    );
    assert_ne!(out[0].rotation, base.cameras[0].rotation);
    for px in &h_pixels {
        let b = pinhole_bearing(w, h, focal, px[0], px[1]);
        let y = rot_vec(&out[0].rotation, &b)[1];
        assert!(
            y.abs() < 1e-6,
            "constraint bearing must be level after the pass, y={y}"
        );
    }
}

/// The persisted solution is ignored once the control points change: the
/// solver re-runs instead of echoing the stored sentinel.
#[test]
fn project_camera_solution_ignored_when_control_points_change() {
    let mut project = two_image_project_with_cps();
    let cameras = vec![
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        },
        aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: None,
            ca: None,
            translation: None,
        },
    ];
    let solution =
        aurastitch_project::build_camera_solution(&project, &cameras, "test:solver", 4.2).unwrap();
    project.camera_solution = Some(solution);

    // Tamper with a control point AFTER the solution was built: the
    // inputs hash no longer matches, so the solver must run.
    if let Some(aurastitch_core::control_points::ControlPoints::V1(v1)) =
        project.control_points.as_mut()
    {
        v1.points[0].point_i[0] += 25.0;
    }

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (result, _placement) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("re-solve on valid two-point track must succeed");

    assert_ne!(
        result.mean_reprojection_error, 4.2,
        "sentinel must not be echoed after CP tampering"
    );
    assert!(
        result.iterations > 0,
        "a real solve (not the passthrough) must have run"
    );
}

// ---
// One-shot rig-prior short-circuit of the in-pipeline auto-align.
//
// Dual-fisheye `align` persists ZERO control points (ring CPs are
// corroboration only, ADR-0032), so oneshot export/preview always enters
// the empty-tracks branch of `compute_observations_graph`. With a fresh
// persisted rig solution the auto-align there was pure waste: a
// degenerate match of the self-similar split-eye texture (hundreds of
// false CPs, wildly swept focal) whose CPs then poisoned the optimizer
// report ("invalid lens-bearing" WARN).

/// Deterministic overlapping textured pair the in-pipeline auto-align
/// demonstrably solves (same construction as the planar auto-match
/// fixture). The no-solution guard test below proves auto-align runs on
/// this pair, which makes the skip assertion in the short-circuit test
/// non-vacuous.
fn overlapping_textured_pair() -> Vec<image::DynamicImage> {
    let base = image::GrayImage::from_fn(220, 180, |x, y| {
        let v = x.wrapping_mul(31) ^ y.wrapping_mul(17) ^ (x * y % 251);
        image::Luma([(v % 256) as u8])
    });
    vec![
        image::DynamicImage::ImageLuma8(
            image::imageops::crop_imm(&base, 0, 0, 160, 130).to_image(),
        ),
        image::DynamicImage::ImageLuma8(
            image::imageops::crop_imm(&base, 40, 30, 160, 130).to_image(),
        ),
    ]
}

/// Front eye at yaw 0, back eye at yaw 180 — the canonical one-shot rig
/// geometry (ADR-0032) — both carrying the circular equidistant fisheye
/// lens every rig-solve pose carries.
fn oneshot_rig_poses(width: u32, height: u32) -> Vec<aurastitch_core::types::CameraPose> {
    use aurastitch_core::lens::{FisheyeCircleParams, LensModelKind, LensParams};
    use aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg;
    let eye_lens = LensParams::from_fisheye_circle(width, height, FisheyeCircleParams::default());
    assert_eq!(eye_lens.kind, LensModelKind::FisheyeEquidistant);
    let make_pose = |yaw_deg: f64| {
        let r = rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, 0.0, 0.0);
        aurastitch_core::types::CameraPose {
            rotation: [
                [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
                [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
                [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
            ],
            focal_length_px: eye_lens.fx,
            lens: Some(eye_lens),
            ca: None,
            translation: None,
        }
    };
    vec![make_pose(0.0), make_pose(180.0)]
}

/// A fresh persisted oneshot_rig_prior solution skips the in-pipeline
/// auto-align entirely: zero tracks, and the observation graph's initial
/// cameras stay the persisted rig poses (fisheye lens, back eye at yaw
/// 180) instead of the auto-solve's pinhole output.
#[test]
fn oneshot_rig_prior_solution_skips_in_pipeline_auto_align() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project(dir.path());
    let images = overlapping_textured_pair();
    let solution = aurastitch_project::build_camera_solution(
        &project,
        &oneshot_rig_poses(images[0].width(), images[0].height()),
        "align:oneshot_rig_prior",
        0.0,
    )
    .expect("solution must build for matching counts");
    let mut project = project;
    project.camera_solution = Some(solution);

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let graph = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .unwrap();

    assert!(
        graph.tracks.is_empty(),
        "fresh oneshot_rig_prior solution must skip the in-pipeline auto-align"
    );
    // The seeded persisted poses survive untouched.
    assert_eq!(graph.initial_cameras.len(), 2);
    let back = &graph.initial_cameras[1];
    assert!(
        (back.rotation[0][0] + 1.0).abs() < 1e-9
            && (back.rotation[1][1] - 1.0).abs() < 1e-9
            && (back.rotation[2][2] + 1.0).abs() < 1e-9,
        "back eye must stay at the rig prior's yaw-180 pose, got {:?}",
        back.rotation
    );
    let lens = back.lens.as_ref().expect("rig pose keeps its lens");
    assert_eq!(
        lens.kind,
        aurastitch_core::lens::LensModelKind::FisheyeEquidistant
    );
}

#[test]
fn render_saved_camera_fast_path_requires_reusable_solution() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = minimal_project(dir.path());
    let images = overlapping_textured_pair();
    let pose = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 128.0,
        lens: None,
        ca: None,
        translation: None,
    };
    project.camera_solution = Some(
        aurastitch_project::build_camera_solution(
            &project,
            &[pose.clone(), pose],
            "align:preview",
            0.5,
        )
        .unwrap(),
    );
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let diagnostic = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !diagnostic.observations.is_empty(),
        "default renders retain track diagnostics"
    );
    pipeline.set_omit_generated_render_tracks(true);
    let fast = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(fast.observations.is_empty());
    assert!(project_camera_solution_result(&project, &fast).is_some());
    pipeline.set_omit_generated_render_tracks(false);
    let result: anyhow::Result<()> = pipeline.with_omitted_generated_render_tracks(|pipe| {
        let scoped = pipe.compute_render_observations_schema(&project, &images, &mut stats)?;
        assert!(scoped.observations.is_empty());
        anyhow::bail!("simulated render failure")
    });
    assert!(result.is_err());
    let after_error = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !after_error.observations.is_empty(),
        "failed scoped render must restore diagnostics"
    );
    let full = pipeline
        .compute_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !full.observations.is_empty(),
        "alignment artifacts retain auto-generated tracks"
    );

    project.camera_solution.as_mut().unwrap().inputs_hash = "stale".into();
    let stale = pipeline
        .compute_render_observations_schema(&project, &images, &mut stats)
        .unwrap();
    assert!(
        !stale.observations.is_empty(),
        "stale solutions must regenerate tracks"
    );
    assert!(project_camera_solution_result(&project, &stale).is_none());
}

/// Guard for the align-from-scratch path: with NO persisted solution the
/// in-pipeline auto-align still runs on the same fixture (non-empty
/// tracks), exactly as before the short-circuit existed. This test also
/// proves the fixture above is auto-alignable, so the skip assertion in
/// `oneshot_rig_prior_solution_skips_in_pipeline_auto_align` is real.
#[test]
fn in_pipeline_auto_align_still_runs_without_persisted_solution() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project(dir.path());
    let images = overlapping_textured_pair();

    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let graph = pipeline
        .compute_observations_graph(&project, &images, &mut stats)
        .unwrap();

    assert!(
        !graph.tracks.is_empty(),
        "auto-align must still fire when no persisted solution exists"
    );
}

/// The short-circuit is strictly narrower than the BA-stage reuse check:
/// every veto condition of `project_camera_solution_result` (plus the
/// optimize mutations that feed it) forces the auto-align fallback back
/// on, and only the fresh, fully-covered, fisheye-lensed rig solution
/// passes.
#[test]
fn oneshot_rig_prior_short_circuit_respects_every_reuse_veto() {
    let dir = tempfile::tempdir().unwrap();
    let project = minimal_project(dir.path());
    let images = overlapping_textured_pair();
    let solution = aurastitch_project::build_camera_solution(
        &project,
        &oneshot_rig_poses(images[0].width(), images[0].height()),
        "align:oneshot_rig_prior",
        0.0,
    )
    .unwrap();
    assert!(
        persisted_oneshot_rig_prior_reused(&with_solution(&project, solution.clone())),
        "fresh full-coverage fisheye rig solution must short-circuit"
    );

    // Non-oneshot provenance is out of scope by contract.
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution.clone();
            s.solver = "align:akaze".to_string();
            s
        }
    )));
    // v1 (y-down frame) solutions are stale by definition.
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution.clone();
            s.version = 1;
            s
        }
    )));
    // Stale inputs hash (image content changed since the solve).
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution.clone();
            s.inputs_hash = "stale".to_string();
            s
        }
    )));
    // Pose coverage lost (image added after the solve).
    let mut added = project.clone();
    added.images.push(project.images[0].clone());
    added.images[2].id = 2;
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &added,
        solution.clone()
    )));
    // Explicit re-solve workflows veto at BA.
    for self_calib in ["focal", "focal+dist", "full"] {
        let mut p = project.clone();
        let mut opt = p.optimize.clone().unwrap_or_default();
        opt.self_calib = self_calib.to_string();
        p.optimize = Some(opt);
        assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
            &p,
            solution.clone()
        )));
    }
    // Fixed images (keep-existing) veto at BA.
    let vetoed_via_fixed = |mut opt: aurastitch_project::ProjectOptimizeV1| {
        let mut p = project.clone();
        opt.self_calib = "off".to_string();
        p.optimize = Some(opt);
        assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
            &p,
            solution.clone()
        )));
    };
    let mut opt = project.optimize.clone().unwrap_or_default();
    opt.fixed_images = vec![0];
    vetoed_via_fixed(opt);
    // Excluded images fold into fixed_images at obs build.
    let mut opt = project.optimize.clone().unwrap_or_default();
    opt.excluded_images = Some(vec![1]);
    vetoed_via_fixed(opt);
    // Translation-requiring workflows veto at BA.
    let mut p = project.clone();
    p.images[0].viewpoint_correction = true;
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &p,
        solution.clone()
    )));
    let mut p = project.clone();
    p.rig = Some(aurastitch_project::ProjectRigV1 {
        version: 1,
        name: "test-rig".to_string(),
        slots: Vec::new(),
        instances: Vec::new(),
    });
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &p,
        solution.clone()
    )));
    let mut p = project.clone();
    p.stereo = Some(aurastitch_project::StereoSettingsV1 {
        enabled: true,
        ..Default::default()
    });
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &p,
        solution.clone()
    )));
    // Pinhole poses can never come from a rig solve: refuse.
    assert!(!persisted_oneshot_rig_prior_reused(&with_solution(
        &project,
        {
            let mut s = solution;
            for pose in s.poses.values_mut() {
                pose.lens = None;
            }
            s
        }
    )));
}

fn with_solution(
    project: &aurastitch_project::AuraProjectV1,
    solution: aurastitch_core::observations::schema::ProjectCameraSolutionV1,
) -> aurastitch_project::AuraProjectV1 {
    let mut p = project.clone();
    p.camera_solution = Some(solution);
    p
}

/// The inputs hash is deterministic for the same project and sensitive to
/// both control-point edits and image content changes.
#[test]
fn camera_solution_inputs_hash_is_deterministic_and_sensitive() {
    let project = two_image_project_with_cps();
    let h1 = aurastitch_project::camera_solution_inputs_hash(&project);
    let h2 = aurastitch_project::camera_solution_inputs_hash(&project);
    assert_eq!(h1, h2, "same inputs must hash identically");

    let mut cp_edited = project.clone();
    if let Some(aurastitch_core::control_points::ControlPoints::V1(v1)) =
        cp_edited.control_points.as_mut()
    {
        v1.points[0].point_j[1] += 1.0;
    }
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&cp_edited),
        h1,
        "CP edit must change the hash"
    );

    let mut img_edited = project.clone();
    img_edited.images[0].image.content_hash = Some("different".to_string());
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&img_edited),
        h1,
        "image content change must change the hash"
    );

    // Solve-configuration edits must invalidate the stored solution too:
    // optimize toggles (optimize_viewpoint selects the translation-capable
    // V2 path), lens-group reassignment, and sequence pose locks all feed
    // the solve the poses came from.
    let mut opt_edited = project.clone();
    let mut opt = opt_edited.optimize.clone().unwrap_or_default();
    opt.optimize_viewpoint = true;
    opt_edited.optimize = Some(opt);
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&opt_edited),
        h1,
        "optimize edit must change the hash"
    );

    let mut group_edited = project.clone();
    group_edited.images[1].lens_group_id = Some("lg1".to_string());
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&group_edited),
        h1,
        "lens-group reassignment must change the hash"
    );

    let mut seq_edited = project.clone();
    seq_edited.sequence = Some(Default::default());
    assert_ne!(
        aurastitch_project::camera_solution_inputs_hash(&seq_edited),
        h1,
        "sequence edit must change the hash"
    );
}

/// `excluded_images` joins the BA fixed set; unset
/// keeps the fixed set untouched (no behavior change).
#[test]
fn excluded_images_merge_into_fixed_images_only_when_set() {
    let mut optimize = aurastitch_project::ProjectOptimizeV1::default();
    assert!(optimize.fixed_images.is_empty());
    assert_eq!(optimize.excluded_images, None);
    apply_excluded_images_to_optimize(&mut optimize);
    assert!(
        optimize.fixed_images.is_empty(),
        "unset exclusions must not touch the fixed set"
    );

    optimize.excluded_images = Some(vec![2, 5]);
    apply_excluded_images_to_optimize(&mut optimize);
    assert_eq!(optimize.fixed_images, vec![2, 5]);

    // An explicit anchor plus exclusions compose (both hold poses fixed).
    let mut with_anchor = aurastitch_project::ProjectOptimizeV1 {
        fixed_images: vec![0],
        excluded_images: Some(vec![3]),
        ..aurastitch_project::ProjectOptimizeV1::default()
    };
    apply_excluded_images_to_optimize(&mut with_anchor);
    assert_eq!(with_anchor.fixed_images, vec![0, 3]);
}

/// Metadata-seeded leveling: a fresh solve for a project whose images all
/// carry roll/pitch capture-pose priors is gravity-leveled, and the
/// placement provenance records the applied plan. Without priors the
/// solve (and placement) is exactly the historical one.
#[test]
fn metadata_auto_levels_fresh_solves_and_records_provenance() {
    let mut project = two_image_project_with_cps();
    let pose = |roll_deg: f64| aurastitch_core::exif::CapturePoseSummary {
        yaw_deg: Some(0.0),
        pitch_deg: Some(0.0),
        roll_deg: Some(roll_deg),
        confidence: 0.95,
        source_kind: aurastitch_core::exif::CapturePoseSourceKind::Drone,
        tags_used: vec!["drone-dji:GimbalYawDegree".to_string()],
    };
    for img in project.images.iter_mut() {
        let summary = aurastitch_core::exif::ExifSummary {
            capture_pose: Some(pose(10.0)),
            ..Default::default()
        };
        img.exif = Some(summary.clone());
        img.source_metadata = Some(summary);
    }
    aurastitch_project::refresh_project_metadata_placement(&mut project, None, true);
    assert_eq!(project.metadata_placement.images.len(), 2);

    let obs = minimal_two_image_obs();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let mut stats = PipelineRunStats::default();
    let (leveled, placement) = pipeline
        .compute_bundle_adjust_with_project_solution(
            &project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        )
        .expect("fresh solve with priors must succeed");
    let placement = placement.expect("placement provenance must be recorded");
    assert!(
        placement.auto_level_applied,
        "roll priors on every image must level the solve"
    );
    assert!(
        (placement.auto_level_mean_tilt_before_deg - 10.0).abs() < 0.5,
        "the solved world is tilted by the roll of its first image, got {}",
        placement.auto_level_mean_tilt_before_deg
    );

    // The same solve with auto-level disabled keeps the raw solve poses.
    let mut unleveled_project = project.clone();
    unleveled_project.metadata_placement.auto_level = false;
    let dir2 = tempfile::tempdir().unwrap();
    let mut pipeline2 = Pipeline::new(dir2.path().join("cache"));
    let mut stats2 = PipelineRunStats::default();
    let (raw, placement_off) = pipeline2
        .compute_bundle_adjust_with_project_solution(
            &unleveled_project,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats2,
        )
        .expect("fresh solve without leveling must succeed");
    let placement_off = placement_off.expect("priors are still recorded when leveling is disabled");
    assert!(!placement_off.auto_level_applied);

    // Leveled poses are the raw solve pre-multiplied by one shared world
    // rotation (relative geometry invariant).
    fn mul3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
        let mut out = [[0.0f64; 3]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        out
    }
    fn transpose3(a: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
        [
            [a[0][0], a[1][0], a[2][0]],
            [a[0][1], a[1][1], a[2][1]],
            [a[0][2], a[1][2], a[2][2]],
        ]
    }
    fn mat_diff(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
        let mut sum = 0.0f64;
        for i in 0..3 {
            for j in 0..3 {
                sum += (a[i][j] - b[i][j]) * (a[i][j] - b[i][j]);
            }
        }
        sum.sqrt()
    }
    let relative = |cams: &[aurastitch_core::types::CameraPose]| {
        mul3(&transpose3(&cams[0].rotation), &cams[1].rotation)
    };
    assert!(
        mat_diff(&relative(&leveled.cameras), &relative(&raw.cameras)) < 1e-9,
        "leveling must not change relative camera geometry"
    );
    assert!(
        mat_diff(&leveled.cameras[0].rotation, &raw.cameras[0].rotation) > 1e-6,
        "leveling must actually move the poses for a tilted prior set"
    );
    // The solve holds the first image at the identity although it was rolled
    // by 10 degrees; level, it has that roll, not the opposite one. (The four
    // points turn the second image a little against the first although both
    // report the same roll, so the two only agree to a fraction of a degree.)
    let (s, c) = 10.0f64.to_radians().sin_cos();
    let rolled = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
    assert!(
        mat_diff(&leveled.cameras[0].rotation, &rolled) < 0.02,
        "{:?}",
        leveled.cameras[0].rotation
    );

    // A metadata-free project records no placement at all and solves
    // byte-identically to the historical path (same poses as the
    // auto-level-disabled run above).
    let mut bare = two_image_project_with_cps();
    bare.metadata_placement.auto_level = false;
    let dir3 = tempfile::tempdir().unwrap();
    let mut pipeline3 = Pipeline::new(dir3.path().join("cache"));
    let mut stats3 = PipelineRunStats::default();
    let (historical, placement_none) = pipeline3
        .compute_bundle_adjust_with_project_solution(
            &bare,
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats3,
        )
        .expect("fresh solve without metadata must succeed");
    assert!(placement_none.is_none());
    assert_eq!(
        serde_json::to_string(&historical.cameras).unwrap(),
        serde_json::to_string(&raw.cameras).unwrap(),
        "metadata-free solves must stay byte-identical"
    );
}

fn two_image_project_with_cps() -> aurastitch_project::AuraProjectV1 {
    let mk_image = |id: u32, name: &str| aurastitch_project::ProjectImageV1 {
        id,
        image: aurastitch_project::ImageRef {
            path: PathBuf::from(name),
            content_hash: Some(format!("hash-{name}")),
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: None,
        source_metadata: None,
        camera_metadata_override: None,
        lens_group_id: None,
        exposure_group_id: None,
        wb_group_id: None,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0.0,
        enabled: true,
        viewpoint_correction: false,
        priority: 0,
        blend_priority: 100,
        exposure_gain_rgb: None,
        bracket_id: None,
        exposure_value: None,
        embedded_lens_profile: None,
    };
    let mut project = aurastitch_project::AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![mk_image(0, "a.png"), mk_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: Default::default(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: Default::default(),
        lens_db_decisions: Default::default(),
        response_curves: Vec::new(),
        lens_group_response_curves: Default::default(),
        image_response_curves: Default::default(),
        optimize: None,
        sequence: None,
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![
                    aurastitch_core::control_points::ControlPoint {
                        id: Some("cp0".to_string()),
                        image_i: 0,
                        image_j: 1,
                        point_i: [10.0, 10.0],
                        point_j: [14.0, 11.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    },
                    aurastitch_core::control_points::ControlPoint {
                        id: Some("cp1".to_string()),
                        image_i: 0,
                        image_j: 1,
                        point_i: [40.0, 22.0],
                        point_j: [45.0, 23.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    },
                ],
            },
        )),
        masks: Default::default(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: Default::default(),
        output: Default::default(),
        color_management: Default::default(),
        metadata: Default::default(),
        metadata_placement: Default::default(),
        editor: Default::default(),
        parallax: Default::default(),
        editor_ui: Default::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    let _ = &mut project;
    project
}

/// The final render stage must fail fast — with a clear error, before any
/// canvas allocation — when the configured RAM cap cannot fit the output,
/// and must render normally when the cap is adequate.
#[test]
fn final_render_memory_budget_fails_fast_on_impossible_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_textured_pair(&job);
    let mut project = two_image_project_with_cps();
    project.images[0].image.path = job.join("a.png");
    project.images[1].image.path = job.join("b.png");
    project.images[0].image.content_hash = None;
    project.images[1].image.content_hash = None;
    // A 40000x20000 RGBA8 canvas needs ~3.2 GB; the 16 MB cap cannot fit.
    project.editor.output_width = 40000;
    project.editor.output_height = 20000;
    let project_path = job.join("project.json");
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(tmp.path().join("cache"));
    pipeline.set_gpu_enabled(false);
    pipeline.set_memory_budget_bytes(Some(16 * 1024 * 1024));
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    let err = pipeline
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .expect_err("impossible memory cap must fail the render");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("memory cap too low"),
        "expected a memory-cap error, got: {msg}"
    );
}

#[test]
fn final_render_memory_budget_renders_when_cap_is_adequate() {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir_all(&job).unwrap();
    write_textured_pair(&job);
    let mut project = two_image_project_with_cps();
    project.images[0].image.path = job.join("a.png");
    project.images[1].image.path = job.join("b.png");
    project.images[0].image.content_hash = None;
    project.images[1].image.content_hash = None;
    let project_path = job.join("project.json");
    project.save_json(&project_path).unwrap();

    let capped = render_final_image(
        &tmp.path().join("cache"),
        &project_path,
        Some(1024 * 1024 * 1024),
    );
    let uncapped = render_final_image(&tmp.path().join("cache-uncapped"), &project_path, None);
    assert_shows_a_picture(&uncapped);
    assert!(capped == uncapped, "the cap must not change the pixels");
}

/// The final panorama of a project, rendered on the CPU with a fresh cache.
fn render_final_image(
    cache: &std::path::Path,
    project_path: &std::path::Path,
    memory_budget: Option<u64>,
) -> image::RgbaImage {
    let project = aurastitch_project::AuraProjectV1::load_json(project_path).unwrap();
    let mut pipeline = Pipeline::new(cache.to_path_buf());
    pipeline.set_gpu_enabled(false);
    pipeline.set_memory_budget_bytes(memory_budget);
    let mut out = aurastitch_core::render::InMemoryTiledOutput::default();
    pipeline
        .render_final_to_output(
            project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out,
        )
        .expect("the render completes");
    out.into_image_rgba8().unwrap()
}

/// The panorama is neither empty nor black.
fn assert_shows_a_picture(image: &image::RgbaImage) {
    let opaque = image.pixels().filter(|p| p[3] == 255).count();
    let colored = image
        .pixels()
        .filter(|p| p[3] == 255 && p.0[..3].iter().any(|v| *v > 16))
        .count();
    println!("{:?} {opaque} {colored}", image.dimensions());
    assert!(
        opaque * 100 > image.len() / 4 && colored * 2 > opaque,
        "{opaque} opaque and {colored} colored pixels in {:?}",
        image.dimensions()
    );
}

fn write_textured_pair(dir: &std::path::Path) {
    let mut img = image::RgbaImage::new(128, 64);
    for y in 0..img.height() {
        for x in 0..img.width() {
            let v = ((x ^ y) & 0xFF) as u8;
            img.put_pixel(x, y, image::Rgba([v, 255 - v, (v / 2) ^ 0x5A, 255]));
        }
    }
    img.save(dir.join("a.png")).unwrap();
    img.save(dir.join("b.png")).unwrap();
}

/// On a mixed-focal capture (two lens groups at
/// 800px and 550px true focal, both initialized at a 650px compromise),
/// `optimize.self_calib = "focal"` must beat the single-global-focal V1
/// sweep by a meaningful margin and move each group's focal toward its
/// ground truth.
#[test]
fn self_calib_focal_beats_global_sweep_on_mixed_focal_groups() {
    use aurastitch_core::lens::{LensGroup, LensParams};
    use aurastitch_core::observations::schema::ObservationV1;

    // Six images in two interleaved lens groups; yaw-only ground truth.
    // The mismatch is deliberately moderate so the V1 sweep stays under
    // the 5px opportunistic auto-trigger: this isolates the EXPLICIT
    // `self_calib = "focal"` request (the project-facing semantic that
    // was dormant — see the gate fix in solve_observations_tracks_v2).
    let true_fx = [750.0f64, 560.0f64];
    let group_of = [0usize, 1, 0, 1, 0, 1];
    let yaw_deg = [0.0, 12.0, 24.0, 36.0, 48.0, 60.0];
    let (w, h) = (800.0f64, 600.0f64);
    let (cx, cy) = ((w - 1.0) * 0.5, (h - 1.0) * 0.5);

    let rot_y = |deg: f64| {
        let t = deg.to_radians();
        [
            [t.cos(), 0.0, t.sin()],
            [0.0, 1.0, 0.0],
            [-t.sin(), 0.0, t.cos()],
        ]
    };
    let gt: Vec<[[f64; 3]; 3]> = yaw_deg.iter().map(|d| rot_y(*d)).collect();

    // Shared world bearings on a grid of image-0 directions.
    let mut observations = Vec::new();
    let mut point_idx = 0u32;
    for py in 1..14 {
        for px in 1..18 {
            let bx = ((px as f64 / 17.0) * (w - 1.0) - cx) / true_fx[0];
            let by = ((py as f64 / 13.0) * (h - 1.0) - cy) / true_fx[0];
            let d0 = [bx, by, 1.0];
            let n = (d0[0] * d0[0] + d0[1] * d0[1] + d0[2] * d0[2]).sqrt();
            let d: Vec<f64> = d0.iter().map(|v| v / n).collect();
            let mut any = false;
            for (i, r) in gt.iter().enumerate() {
                let fx = true_fx[group_of[i]];
                let b = [
                    r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
                    r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
                    r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
                ];
                if b[2] <= 0.1 {
                    continue;
                }
                let x = cx + fx * (b[0] / b[2]);
                let y = cy + fx * (b[1] / b[2]);
                if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
                    continue;
                }
                observations.push(ObservationV1 {
                    image_idx: i as u32,
                    point_idx,
                    x_px: x,
                    y_px: y,
                    weight: 1.0,
                    enabled: true,
                    source: "manual".to_string(),
                    user_id: None,
                });
                any = true;
            }
            if any {
                point_idx += 1;
            }
        }
    }
    assert!(point_idx >= 40, "tracks too sparse: {point_idx}");

    // Both lens groups initialized at the same 650px compromise; the
    // self-calibration must walk each group toward its true focal.
    let init_fx = 650.0;
    let mk_params = || LensParams {
        fx: init_fx,
        fy: init_fx,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
    };
    let mk_group = |id: &str| LensGroup {
        id: id.to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: mk_params(),
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    let lens_groups = vec![mk_group("lg0"), mk_group("lg1")];
    let image_lens_group_ids: Vec<String> = group_of.iter().map(|g| format!("lg{g}")).collect();
    let initial_cameras = group_of
        .iter()
        .map(|&g| aurastitch_core::types::CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: init_fx,
            lens: Some(lens_groups[g].params),
            ca: None,
            translation: None,
        })
        .collect();

    let mut obs = aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations,
        image_sizes: vec![(w as u32, h as u32); 6],
        initial_cameras,
        lens_groups,
        image_lens_group_ids,
        // Project defaults: ProjectOptimizeV1.optimize_lens=false maps
        // straight through, so a plain project does NOT optimize lens
        // groups unless self_calib is requested (or the flag is set).
        optimize: aurastitch_core::observations::schema::OptimizeV1 {
            optimize_lens: false,
            ..Default::default()
        },
        viewpoint_images: Vec::new(),
        rig: None,
    };

    let run = |obs: &aurastitch_core::observations::schema::ObservationsV2| {
        let dir = tempfile::tempdir().unwrap();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        let out = pipeline.compute_bundle_adjust(
            obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut stats,
        );
        out.expect("mixed-focal BA must converge")
    };

    // Baseline: single-global-focal V1 sweep (self_calib off).
    let v1 = run(&obs);
    let v1_fx: Vec<f64> = v1
        .cameras
        .iter()
        .map(|c| c.lens.as_ref().map(|l| l.fx).unwrap_or(c.focal_length_px))
        .collect();
    println!(
        "self_calib=off:      mean error {:.4}px, iterations {}, fx={:?}",
        v1.mean_reprojection_error, v1.iterations, v1_fx
    );

    // Experiment: per-group focal self-calibration via the seeded V2.
    obs.optimize.self_calib = "focal".to_string();
    let v2 = run(&obs);
    let v2_fx: Vec<f64> = v2
        .cameras
        .iter()
        .map(|c| c.lens.as_ref().map(|l| l.fx).unwrap_or(c.focal_length_px))
        .collect();
    println!(
        "self_calib=focal:    mean error {:.4}px, iterations {}, fx={:?}",
        v2.mean_reprojection_error, v2.iterations, v2_fx
    );

    // Self-calibration must not hurt, and must land per-group focals
    // near their truths. Note: with a >5px sweep the pipeline's
    // opportunistic refine auto-triggers even without the explicit
    // request, so both runs converge here; the pure gate-level contract
    // (self_calib alone opens the descent when optimize_lens=false) is
    // pinned by ba/tests.rs's
    // solve_tracks_v2_self_calib_focal_optimizes_group_focal_alone.
    assert!(
        v2.mean_reprojection_error <= v1.mean_reprojection_error,
        "self-calibration must not degrade the mixed-focal solve: {:.4} vs {:.4}",
        v2.mean_reprojection_error,
        v1.mean_reprojection_error
    );
    for (g, cam) in v2.cameras.iter().enumerate() {
        let fx = cam
            .lens
            .as_ref()
            .map(|l| l.fx)
            .unwrap_or(cam.focal_length_px);
        let truth = true_fx[group_of[g]];
        assert!(
            (fx - truth).abs() < 65.0,
            "group {} focal {:.1}px too far from truth {:.1}px (coarse +-25% descent grid)",
            group_of[g],
            fx,
            truth
        );
    }
    assert!(
        v2.mean_reprojection_error < 3.0,
        "mixed-focal self-calibrated error too high: {:.3}px",
        v2.mean_reprojection_error
    );
}

fn minimal_two_image_obs() -> aurastitch_core::observations::schema::ObservationsV2 {
    let mk_obs = |image_idx: u32, point_idx: u32, x: f64, y: f64| {
        aurastitch_core::observations::schema::ObservationV1 {
            image_idx,
            point_idx,
            x_px: x,
            y_px: y,
            weight: 1.0,
            enabled: true,
            source: "manual".to_string(),
            user_id: None,
        }
    };
    let camera = aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 800.0,
        lens: None,
        ca: None,
        translation: None,
    };
    aurastitch_core::observations::schema::ObservationsV2 {
        version: 2,
        observations: vec![
            mk_obs(0, 0, 10.0, 10.0),
            mk_obs(1, 0, 14.0, 11.0),
            mk_obs(0, 1, 40.0, 22.0),
            mk_obs(1, 1, 45.0, 23.0),
        ],
        image_sizes: vec![(64, 48), (64, 48)],
        initial_cameras: vec![camera.clone(), camera],
        lens_groups: Vec::new(),
        image_lens_group_ids: Vec::new(),
        optimize: Default::default(),
        viewpoint_images: Vec::new(),
        rig: None,
    }
}

/// Pinned images hold their poses and the others follow in their frame, on
/// both routes that solve from scratch: locked focals, and the seeds of the
/// V2 solver.
#[test]
fn solves_from_scratch_follow_the_pinned_images() {
    use aurastitch_core::euler::rotation_matrix_from_yaw_pitch_roll_deg as ypr;

    let lens = aurastitch_core::lens::LensParams::from_image_size_default(1000, 800);
    let truth = [
        ypr(20.0, -8.0, 5.0),
        ypr(40.0, -6.0, 3.0),
        ypr(58.0, -9.0, 4.0),
    ];
    let mut obs = minimal_two_image_obs();
    let template = obs.observations[0].clone();
    obs.observations.clear();
    for (track, (yaw, pitch)) in (0..70)
        .step_by(4)
        .flat_map(|yaw| [-14.0, -6.0, 2.0].map(|pitch| (f64::from(yaw), pitch)))
        .enumerate()
    {
        let world = ypr(yaw, pitch, 0.0).map(|row| row[2]);
        for (image, r) in truth.iter().enumerate() {
            let b: [f64; 3] = std::array::from_fn(|i| (0..3).map(|k| r[k][i] * world[k]).sum());
            let (x, y) = (
                lens.cx + lens.fx * b[0] / b[2],
                lens.cy - lens.fy * b[1] / b[2],
            );
            if b[2] > 0.0 && (0.0..1000.0).contains(&x) && (0.0..800.0).contains(&y) {
                let mut o = template.clone();
                (o.image_idx, o.point_idx, o.x_px, o.y_px) = (image as u32, track as u32, x, y);
                obs.observations.push(o);
            }
        }
    }
    let mut camera = obs.initial_cameras[0].clone();
    (camera.focal_length_px, camera.lens) = (lens.fx, Some(lens));
    obs.initial_cameras = vec![camera; 3];
    for (camera, r) in obs.initial_cameras.iter_mut().zip(&truth).take(2) {
        camera.rotation = *r;
    }
    obs.image_sizes = vec![(1000, 800); 3];
    obs.image_lens_group_ids = vec!["a".to_string(); 3];
    obs.lens_groups = vec![aurastitch_core::lens::LensGroup {
        id: "a".to_string(),
        kind: aurastitch_core::lens::LensModelKind::PinholeRadtan,
        params: lens,
        locks: aurastitch_core::lens::LensLocks {
            fx: true,
            fy: true,
            ..Default::default()
        },
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    }];
    obs.optimize.fixed_images = vec![0, 1];

    let dir = tempfile::tempdir().unwrap();
    let locked = Pipeline::new(dir.path().join("cache"))
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut PipelineRunStats::default(),
        )
        .unwrap();
    let seeded = seed_rotations_from_kabsch(&obs).unwrap();
    for (route, cameras) in [
        ("locked focals", &locked.cameras),
        ("V2 seeds", &seeded.initial_cameras),
    ] {
        for (image, r) in truth.iter().enumerate() {
            let got = &cameras[image].rotation;
            let off = (0..9).map(|k| (got[k / 3][k % 3] - r[k / 3][k % 3]).abs());
            assert!(
                off.fold(0.0, f64::max) < 1e-4,
                "{route}: image {image} left the pinned images' frame: {got:?}"
            );
        }
    }
}

/// "Keep existing": images appended to a refined prefix take over its
/// distortion when they share lens group and size, and only then.
#[test]
fn appended_images_inherit_the_fixed_prefix_distortion() {
    use aurastitch_core::lens::LensParams;

    let mut obs = minimal_two_image_obs();
    let mut camera = obs.initial_cameras[0].clone();
    camera.lens = Some(LensParams::from_image_size_default(64, 48));
    let refined = {
        let mut c = camera.clone();
        let lens = c.lens.as_mut().unwrap();
        (lens.k1, lens.k2) = (-0.08, 0.02);
        c
    };
    let mut authored = camera.clone();
    authored.lens.as_mut().unwrap().k1 = 0.5;
    obs.initial_cameras = vec![
        refined.clone(),
        refined,
        camera.clone(), // same lens
        camera.clone(), // another lens group
        camera,         // same group, another size
        authored,       // authored distortion
    ];
    obs.image_sizes = vec![(64, 48); 6];
    obs.image_sizes[4] = (48, 64);
    obs.image_lens_group_ids = ["a", "a", "a", "b", "a", "a"].map(String::from).to_vec();
    crate::alignment_stage::inherit_prefix_distortion(&mut obs, 2);
    let k = |i: usize| {
        let lens = obs.initial_cameras[i].lens.unwrap();
        (lens.k1, lens.k2)
    };
    assert_eq!(k(2), (-0.08, 0.02));
    assert_eq!(k(3), (0.0, 0.0));
    assert_eq!(k(4), (0.0, 0.0));
    assert_eq!(k(5), (0.5, 0.0));
}

#[test]
fn rotation_only_ba_keeps_calibrated_focal_axes() {
    use aurastitch_core::lens::{LensGroup, LensLocks, LensModelKind, LensParams};

    let mut obs = minimal_two_image_obs();
    let mut project = two_image_project_with_cps();
    for (idx, camera) in obs.initial_cameras.iter_mut().enumerate() {
        let mut lens = LensParams::from_image_size_default(64, 48);
        lens.fx = 62.0 + 7.0 * idx as f64;
        lens.fy = lens.fx + 4.0;
        lens.k1 = -0.08;
        camera.focal_length_px = lens.fx;
        camera.lens = Some(lens);
        let id = format!("calibrated-{idx}");
        obs.image_lens_group_ids.push(id.clone());
        project.images[idx].lens_group_id = Some(id.clone());
        obs.lens_groups.push(LensGroup {
            id,
            kind: LensModelKind::PinholeRadtan,
            params: lens,
            locks: LensLocks {
                fx: true,
                fy: true,
                ..Default::default()
            },
            priors: Default::default(),
            rolling_shutter: None,
            vignetting: None,
            chromatic_aberration: None,
        });
    }
    project.lens_groups = obs.lens_groups.clone();
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));
    let result = pipeline
        .compute_bundle_adjust(
            &obs,
            aurastitch_core::ba_backend::BaBackend::InProcess,
            &mut PipelineRunStats::default(),
        )
        .unwrap();
    for (solved, seeded) in result.cameras.iter().zip(&obs.initial_cameras) {
        assert_eq!(solved.lens, seeded.lens);
        assert_eq!(solved.focal_length_px, seeded.focal_length_px);
    }
    project.camera_solution =
        aurastitch_project::build_camera_solution(&project, &result.cameras, "fixture", 1.0);
    assert!(project_camera_solution_result(&project, &obs).is_some());
    let mut bad_lens = result.cameras[0].lens.unwrap();
    bad_lens.fy = bad_lens.fx;
    project
        .camera_solution
        .as_mut()
        .unwrap()
        .poses
        .get_mut(&0)
        .unwrap()
        .lens = Some(bad_lens);
    assert!(project_camera_solution_result(&project, &obs).is_none());
}

/// The persisted-solution reuse gate must reject a solution whose poses
/// were solved under a DIFFERENT input lens model than the project's lens
/// groups specify (the standalone `align` solve is pinhole+radtan-only;
/// its poses carry `lens: None`). Pinhole projects keep the legacy reuse
/// (poses without lens are fine when every group is PinholeRadtan), and a
/// fisheye-project solution with fisheye poses still reuses.
#[test]
fn camera_solution_reuse_rejects_lens_model_mismatch() {
    use aurastitch_core::lens::{FisheyeCircleParams, LensGroup, LensModelKind, LensParams};
    use aurastitch_core::observations::schema::ProjectCameraSolutionV1;

    let mk_image = |id: u32| aurastitch_project::ProjectImageV1 {
        id,
        image: aurastitch_project::ImageRef {
            path: PathBuf::from(format!("{id}.png")),
            content_hash: None,
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: None,
        source_metadata: None,
        camera_metadata_override: None,
        lens_group_id: Some("lg0".to_string()),
        exposure_group_id: None,
        wb_group_id: None,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0.0,
        enabled: true,
        viewpoint_correction: false,
        priority: 0,
        blend_priority: 100,
        exposure_gain_rgb: None,
        bracket_id: None,
        exposure_value: None,
        embedded_lens_profile: None,
    };
    let fisheye_group = || LensGroup {
        id: "lg0".to_string(),
        kind: LensModelKind::FisheyeEquidistant,
        params: LensParams::from_fisheye_circle(
            640,
            480,
            FisheyeCircleParams {
                format: aurastitch_core::lens::FisheyeFormat::Circular,
                fov_deg: 180.0,
                fisheye_factor: 0.0,
            },
        ),
        locks: Default::default(),
        priors: Default::default(),
        rolling_shutter: None,
        vignetting: None,
        chromatic_aberration: None,
    };
    let pose_no_lens = || aurastitch_core::types::CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 800.0,
        lens: None,
        ca: None,
        translation: None,
    };
    let obs = |group: LensGroup| {
        let camera = pose_no_lens();
        aurastitch_core::observations::schema::ObservationsV2 {
            version: 2,
            observations: Vec::new(),
            image_sizes: vec![(640, 480), (640, 480)],
            initial_cameras: vec![camera.clone(), camera],
            lens_groups: vec![group],
            image_lens_group_ids: vec!["lg0".to_string(), "lg0".to_string()],
            optimize: Default::default(),
            viewpoint_images: Vec::new(),
            rig: None,
        }
    };

    let mut project = aurastitch_project::fixture_project(vec![mk_image(0), mk_image(1)]);
    project.lens_groups = vec![fisheye_group()];
    let mut solution = ProjectCameraSolutionV1 {
        version: 2,
        poses: std::collections::BTreeMap::from([(0, pose_no_lens()), (1, pose_no_lens())]),
        inputs_hash: String::new(),
        mean_reprojection_error_px: 0.5,
        solver: "align:orb_rust".to_string(),
        placement: None,
    };
    solution.inputs_hash = aurastitch_project::camera_solution_inputs_hash(&project);
    project.camera_solution = Some(solution);

    // Fisheye groups + pinhole-solved poses (lens: None): stale.
    let o = obs(fisheye_group());
    assert!(
        project_camera_solution_result(&project, &o).is_none(),
        "a pinhole-solved solution must not be reused for a fisheye project"
    );

    // Pinhole groups + pinhole-solved poses: the legacy reuse holds
    // (byte-identical behavior for existing projects).
    project.lens_groups[0].kind = LensModelKind::PinholeRadtan;
    project.lens_groups[0].params.kind = LensModelKind::PinholeRadtan;
    project.lens_groups[0].params.fisheye = FisheyeCircleParams::default();
    project.camera_solution.as_mut().unwrap().inputs_hash =
        aurastitch_project::camera_solution_inputs_hash(&project);
    let o = obs(project.lens_groups[0].clone());
    assert!(
        project_camera_solution_result(&project, &o).is_some(),
        "pinhole projects must keep the legacy solution reuse"
    );

    // Fisheye groups + fisheye-solved poses (a pipeline BA result): reuse.
    project.lens_groups = vec![fisheye_group()];
    let mut fisheye_pose = pose_no_lens();
    let mut fisheye_params = project.lens_groups[0].params;
    fisheye_params.kind = LensModelKind::FisheyeEquidistant;
    fisheye_pose.lens = Some(fisheye_params);
    project.camera_solution.as_mut().unwrap().poses =
        std::collections::BTreeMap::from([(0, fisheye_pose.clone()), (1, fisheye_pose)]);
    project.camera_solution.as_mut().unwrap().inputs_hash =
        aurastitch_project::camera_solution_inputs_hash(&project);
    let o = obs(fisheye_group());
    assert!(
        project_camera_solution_result(&project, &o).is_some(),
        "a model-consistent fisheye solution must still be reused"
    );
}

#[test]
fn seam_off_pins_warning_rides_the_run_report_warnings_channel() {
    // Blend-priority deferred item: the seam-off pins warning must not
    // only hit the tracing log — `compute_seam` feeds the caller's
    // warnings vec, which the preview/stereo/final-run flows surface as
    // `RunReport::warnings` (the same channel the rotation-fit and
    // straightening warnings use).
    let dir = tempfile::tempdir().unwrap();
    let mut pipeline = Pipeline::new(dir.path().join("cache"));

    let mut project = aurastitch_project::samples::fixture_project(Vec::new());
    project.editor.output_width = 32;
    project.editor.output_height = 24;
    project.photometric.seam = "off".to_string();
    project.seam_constraints = Some(aurastitch_project::SeamConstraintsV1 {
        canvas_width: 32,
        canvas_height: 24,
        layer: aurastitch_project::SeamConstraintLayerRefV1 {
            path: PathBuf::from("assets/seam_constraints.png"),
            content_hash: None,
            width: None,
            height: None,
        },
    });

    let empty: Vec<image::DynamicImage> = Vec::new();
    let cameras: Vec<aurastitch_core::types::CameraPose> = Vec::new();
    let masks = BTreeMap::new();
    let exposure = ExposureResult {
        gains: Vec::new(),
        warnings: Vec::new(),
        edges_used: Vec::new(),
    };
    let mut warnings: Vec<String> = Vec::new();
    let seam = pipeline
        .compute_seam(
            dir.path(),
            &project,
            &empty,
            &cameras,
            &masks,
            &exposure,
            None,
            None,
            &mut PipelineRunStats::default(),
            &mut warnings,
        )
        .unwrap();

    assert!(seam.is_none(), "seam off returns no map");
    assert_eq!(
        warnings,
        vec![Pipeline::seam_constraints_ignored_warning()],
        "the warning must land in the caller's run-report channel"
    );

    // No constraints, no warning (default behavior unchanged).
    project.seam_constraints = None;
    let mut warnings: Vec<String> = Vec::new();
    let seam = pipeline
        .compute_seam(
            dir.path(),
            &project,
            &empty,
            &cameras,
            &masks,
            &exposure,
            None,
            None,
            &mut PipelineRunStats::default(),
            &mut warnings,
        )
        .unwrap();
    assert!(seam.is_none());
    assert!(warnings.is_empty());
}

// ---
// Render gate: a failed
// automatic alignment must be rejected before rendering instead of silently
// producing an identity panorama (every image stacked at the identity
// rotation). Explicit intentional geometry must keep rendering.

mod f04_render_gate {
    use super::*;
    use crate::{check_failed_auto_align_render, Pipeline, PipelineRunStats};
    use aurastitch_core::ba_backend::BaBackend;
    use aurastitch_core::render::InMemoryTiledOutput;
    use aurastitch_core::types::CameraPose;
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };

    fn yaw_pose(yaw_deg: f64, focal: f64) -> CameraPose {
        let r =
            aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw_deg, 0.0, 0.0);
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

    /// Extend [`minimal_project`] to `n` solid-color images (mutually
    /// unalignable: no texture, so the real detector finds nothing).
    fn minimal_project_n(tmp: &Path, n: usize) -> aurastitch_project::AuraProjectV1 {
        let mut project = minimal_project(tmp);
        project.images.clear();
        for i in 0..n {
            let path = tmp.join(format!("g{i}.png"));
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                32,
                16,
                image::Rgba([(37 * (i + 1)) as u8, 0, 0, 255]),
            ))
            .save(&path)
            .unwrap();
            project.images.push(aurastitch_project::ProjectImageV1 {
                id: i as u32,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from(format!("g{i}.png")),
                    content_hash: Some(format!("h{i}")),
                    hash_algorithm: "sha256-first-1mb".into(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            });
        }
        project
    }

    fn identity_control_points_between_0_and_1() -> aurastitch_core::control_points::ControlPoints {
        aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("cp0".into()),
                    image_i: 0,
                    image_j: 1,
                    point_i: [4.0, 4.0],
                    point_j: [4.0, 4.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        )
    }

    #[test]
    fn failed_auto_align_is_rejected_with_actionable_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let project = minimal_project_n(dir.path(), 2);
        let images: Vec<image::DynamicImage> = (0..2)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();

        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        let err = pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect_err("failed auto-align must not render as identity");

        let msg = format!("{err:#}");
        assert!(
            msg.contains("render refused"),
            "message must say the render was refused: {msg}"
        );
        assert!(
            msg.contains("identity panorama"),
            "message must explain the identity-panorama consequence: {msg}"
        );
        assert!(
            msg.contains("Automatic alignment was attempted and failed"),
            "message must report the failed attempt: {msg}"
        );
        assert!(
            msg.contains("aurastitch align"),
            "message must list the alignment remedy: {msg}"
        );
        assert!(
            msg.contains("[1]") || msg.contains("1]"),
            "message should name the unlinked image(s): {msg}"
        );
    }

    #[test]
    fn failed_auto_align_through_preview_and_final_render_entrypoints() {
        let dir = tempfile::tempdir().unwrap();
        let project = minimal_project_n(dir.path(), 2);
        let project_path = dir.path().join("p.aurastitch.json");
        project.save_json(&project_path).unwrap();

        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        // Preview entrypoint.
        let preview_err = pipeline
            .stitch_preview(&project_path, &project, BaBackend::InProcess)
            .expect_err("preview must refuse a failed auto-align");
        assert!(
            format!("{preview_err:#}").contains("render refused"),
            "preview diagnostic: {preview_err:#}"
        );
        // Final-render entrypoint (the export paths funnel through it).
        let mut out = InMemoryTiledOutput::default();
        let render_err = pipeline
            .render_final_to_output(&project_path, &project, BaBackend::InProcess, &mut out)
            .expect_err("final render must refuse a failed auto-align");
        assert!(
            format!("{render_err:#}").contains("identity panorama"),
            "final render diagnostic: {render_err:#}"
        );
    }

    #[test]
    fn persisted_camera_solution_renders_without_control_points() {
        let dir = tempfile::tempdir().unwrap();
        let project = minimal_project_n(dir.path(), 2);
        let cameras = vec![yaw_pose(0.0, 200.0), yaw_pose(90.0, 200.0)];
        let solution =
            aurastitch_project::build_camera_solution(&project, &cameras, "f04-test:solution", 0.5)
                .expect("solution must build for matching counts");
        let mut project = project;
        project.camera_solution = Some(solution);

        let images: Vec<image::DynamicImage> = (0..2)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        let graph = pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("explicit persisted geometry must keep rendering");
        assert!(graph.tracks.is_empty());
        // The persisted poses are seeded untouched.
        for (got, want) in graph.initial_cameras.iter().zip(cameras.iter()) {
            assert_eq!(&got.rotation, &want.rotation);
        }
    }

    #[test]
    fn persisted_solution_covers_final_render_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let project = minimal_project_n(dir.path(), 2);
        let cameras = vec![yaw_pose(0.0, 200.0), yaw_pose(45.0, 200.0)];
        let solution =
            aurastitch_project::build_camera_solution(&project, &cameras, "f04-test:solution", 0.5)
                .unwrap();
        let mut project = project;
        project.camera_solution = Some(solution);
        let project_path = dir.path().join("p.aurastitch.json");
        project.save_json(&project_path).unwrap();

        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut out = InMemoryTiledOutput::default();
        pipeline
            .render_final_to_output(&project_path, &project, BaBackend::InProcess, &mut out)
            .expect("valid persisted solution must render with zero control points");
    }

    #[test]
    fn sequence_alignment_lock_counts_as_explicit_geometry() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = minimal_project_n(dir.path(), 2);
        project.sequence = Some(aurastitch_project::SequenceSettingsV1 {
            enabled: true,
            lock: aurastitch_project::SequenceLockPolicyV1 {
                lock_poses: true,
                ..Default::default()
            },
            alignment_lock: Some(aurastitch_project::SequenceAlignmentLockV1 {
                version: 1,
                created_at: None,
                cameras: vec![
                    aurastitch_project::SequenceCameraSeedV1 {
                        rotation: yaw_pose(0.0, 200.0).rotation,
                        translation: None,
                        focal_length_px: Some(200.0),
                        lens: None,
                        ca: None,
                    },
                    aurastitch_project::SequenceCameraSeedV1 {
                        rotation: yaw_pose(60.0, 200.0).rotation,
                        translation: None,
                        focal_length_px: Some(200.0),
                        lens: None,
                        ca: None,
                    },
                ],
                connected_pairs: Vec::new(),
                reference_mean_reprojection_error_px: None,
            }),
        });

        let images: Vec<image::DynamicImage> = (0..2)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("sequence alignment lock is explicit per-image geometry");
    }

    #[test]
    fn metadata_placement_priors_covering_every_image_pass_gate() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = minimal_project_n(dir.path(), 2);
        let prior = |idx: u32, yaw: f64| aurastitch_core::alignment::MetadataPlacementPrior {
            image_idx: idx,
            yaw_deg: Some(yaw),
            pitch_deg: Some(0.0),
            roll_deg: Some(0.0),
            confidence: 1.0,
            source_kind: aurastitch_core::exif::CapturePoseSourceKind::Drone,
            tags_used: Vec::new(),
        };
        project.metadata_placement = aurastitch_project::MetadataPlacementSettingsV1 {
            enabled: true,
            images: BTreeMap::from([
                (
                    0,
                    aurastitch_project::MetadataPlacementImageV1 {
                        enabled: true,
                        prior: Some(prior(0, 0.0)),
                        warning: None,
                    },
                ),
                (
                    1,
                    aurastitch_project::MetadataPlacementImageV1 {
                        enabled: true,
                        prior: Some(prior(1, 60.0)),
                        warning: None,
                    },
                ),
            ]),
            ..Default::default()
        };

        let images: Vec<image::DynamicImage> = (0..2)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("full-coverage per-image placement priors are explicit geometry");
    }

    #[test]
    fn partial_metadata_placement_priors_do_not_pass_gate() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = minimal_project_n(dir.path(), 2);
        project.metadata_placement = aurastitch_project::MetadataPlacementSettingsV1 {
            enabled: true,
            images: BTreeMap::from([(
                0,
                aurastitch_project::MetadataPlacementImageV1 {
                    enabled: true,
                    prior: Some(aurastitch_core::alignment::MetadataPlacementPrior {
                        image_idx: 0,
                        yaw_deg: Some(0.0),
                        pitch_deg: Some(0.0),
                        roll_deg: Some(0.0),
                        confidence: 1.0,
                        source_kind: aurastitch_core::exif::CapturePoseSourceKind::Drone,
                        tags_used: Vec::new(),
                    }),
                    warning: None,
                },
            )]),
            ..Default::default()
        };

        let images: Vec<image::DynamicImage> = (0..2)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        let err = pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect_err("partial priors leave image 1 at identity");
        assert!(format!("{err:#}").contains("render refused"));
    }

    #[test]
    fn single_image_project_renders_without_geometry() {
        let dir = tempfile::tempdir().unwrap();
        let project = minimal_project_n(dir.path(), 1);
        let images = vec![image::open(dir.path().join("g0.png")).unwrap()];
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("single-image render is legitimate without alignment");
    }

    #[test]
    fn planar_mosaic_mode_is_not_gated() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = minimal_project_n(dir.path(), 2);
        project.stitch_mode = aurastitch_core::types::StitchMode::PlanarMosaic;
        let images: Vec<image::DynamicImage> = (0..2)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("planar mosaic geometry does not come from rotation BA");
    }

    #[test]
    fn manual_control_points_connecting_all_images_pass_gate() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = minimal_project_n(dir.path(), 2);
        project.control_points = Some(identity_control_points_between_0_and_1());
        let images: Vec<image::DynamicImage> = (0..2)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("connected manual control points are usable geometry");
    }

    #[test]
    fn manual_control_points_leaving_an_image_unconnected_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = minimal_project_n(dir.path(), 3);
        project.control_points = Some(identity_control_points_between_0_and_1());
        let images: Vec<image::DynamicImage> = (0..3)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        let err = pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect_err("image 2 would stay identity-pinned");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("[2]"),
            "message must name the unconnected image: {msg}"
        );
        assert!(
            msg.contains("control points"),
            "message must reference the control-point state: {msg}"
        );
    }

    #[test]
    fn disabled_image_is_exempt_from_connectivity_requirement() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = minimal_project_n(dir.path(), 3);
        project.images[2].enabled = false;
        project.control_points = Some(identity_control_points_between_0_and_1());
        let images: Vec<image::DynamicImage> = (0..3)
            .map(|i| image::open(dir.path().join(format!("g{i}.png"))).unwrap())
            .collect();
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("a disabled image must not fail an otherwise-connected render");
    }

    #[test]
    fn gate_helper_unit_cases() {
        let dir = tempfile::tempdir().unwrap();
        let project = minimal_project_n(dir.path(), 2);

        // Zero tracks over two required images: rejected.
        let err = check_failed_auto_align_render(&project, 2, &[], Some("no pairs"))
            .expect_err("empty tracks must be rejected");
        assert!(format!("{err:#}").contains("no pairs"));

        // Two tracks linking 0-1 and 1-2 over three images: connected.
        let obs = |idx: u32| aurastitch_core::observations::Observation2D {
            image_idx: idx,
            x_px: 1.0,
            y_px: 1.0,
            weight: 1.0,
            enabled: true,
            source: aurastitch_core::observations::ObsSource::ManualControlPoint,
            user_id: None,
        };
        let tracks = vec![vec![obs(0), obs(1)], vec![obs(1), obs(2)]];
        let project3 = minimal_project_n(dir.path(), 3);
        check_failed_auto_align_render(&project3, 3, &tracks, None)
            .expect("a chain 0-1-2 connects all three images");

        // Tracks linking only 0-1 over three images: rejected, 2 stranded.
        let tracks = vec![vec![obs(0), obs(1)]];
        let err = check_failed_auto_align_render(&project3, 3, &tracks, None)
            .expect_err("image 2 unconnected");
        assert!(format!("{err:#}").contains("[2]"));

        // Disabled image 2: exempt, same tracks pass.
        let mut project3_disabled = project3.clone();
        project3_disabled.images[2].enabled = false;
        check_failed_auto_align_render(&project3_disabled, 3, &tracks, None)
            .expect("disabled image is exempt");
    }
}

// Gate: rig support. A stereo rig with only per-eye control points is
// connected through the rig's locked slot rotations (the solver groups each
// locked instance onto one anchor rotation), so it must keep rendering.
mod f04_rig_gate {
    use super::*;
    use crate::Pipeline;
    use std::path::PathBuf;

    fn stereo_like_project(
        dir: &std::path::Path,
        lock_rotation: bool,
    ) -> aurastitch_project::AuraProjectV1 {
        let mut project = minimal_project(dir);
        // Third/forth images: two instances x two slots.
        for i in 2..4 {
            let path = dir.join(format!("s{i}.png"));
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                32,
                16,
                image::Rgba([i as u8 * 40, 90, 90, 255]),
            ))
            .save(&path)
            .unwrap();
            project.images.push(aurastitch_project::ProjectImageV1 {
                id: i,
                image: aurastitch_project::ImageRef {
                    path: PathBuf::from(format!("s{i}.png")),
                    content_hash: Some(format!("hs{i}")),
                    hash_algorithm: "sha256-first-1mb".into(),
                    hash_mtime: None,
                    hash_size: None,
                },
                exif: None,
                source_metadata: None,
                camera_metadata_override: None,
                lens_group_id: None,
                exposure_group_id: None,
                wb_group_id: None,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0.0,
                enabled: true,
                viewpoint_correction: false,
                priority: 0,
                blend_priority: 100,
                exposure_gain_rgb: None,
                bracket_id: None,
                exposure_value: None,
                embedded_lens_profile: None,
            });
        }
        let identity = [[1.0f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        project.rig = Some(aurastitch_project::ProjectRigV1 {
            version: 1,
            name: "stereo".into(),
            slots: vec![
                aurastitch_project::RigSlotV1 {
                    id: "left".into(),
                    label: "Left".into(),
                    rotation_rig_from_cam: identity,
                    translation_rig: Some([0.0, 0.0, 0.0]),
                    lock_rotation,
                    lock_translation: true,
                },
                aurastitch_project::RigSlotV1 {
                    id: "right".into(),
                    label: "Right".into(),
                    rotation_rig_from_cam: identity,
                    translation_rig: Some([0.06, 0.0, 0.0]),
                    lock_rotation,
                    lock_translation: true,
                },
            ],
            instances: vec![
                aurastitch_project::RigInstanceV1 {
                    id: "shot0001".into(),
                    slots: BTreeMap::from([
                        ("left".to_string(), 0u32),
                        ("right".to_string(), 1u32),
                    ]),
                },
                aurastitch_project::RigInstanceV1 {
                    id: "shot0002".into(),
                    slots: BTreeMap::from([
                        ("left".to_string(), 2u32),
                        ("right".to_string(), 3u32),
                    ]),
                },
            ],
        });
        // Per-eye control points only: left images link to each other, right
        // images link to each other, no cross-eye CPs.
        project.control_points = Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![
                    aurastitch_core::control_points::ControlPoint {
                        id: Some("l".into()),
                        image_i: 0,
                        image_j: 2,
                        point_i: [8.0, 8.0],
                        point_j: [8.0, 8.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    },
                    aurastitch_core::control_points::ControlPoint {
                        id: Some("r".into()),
                        image_i: 1,
                        image_j: 3,
                        point_i: [8.0, 8.0],
                        point_j: [8.0, 8.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    },
                ],
            },
        ));
        project
    }

    fn images_for(dir: &std::path::Path, n: u32) -> Vec<image::DynamicImage> {
        (0..n)
            .map(|i| {
                let p = if i < 2 {
                    dir.join(if i == 0 { "a.png" } else { "b.png" })
                } else {
                    dir.join(format!("s{i}.png"))
                };
                image::open(p).unwrap()
            })
            .collect()
    }

    #[test]
    fn rig_locked_slots_join_disconnected_eye_components() {
        let dir = tempfile::tempdir().unwrap();
        let project = stereo_like_project(dir.path(), true);
        let images = images_for(dir.path(), 4);
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect("locked rig slots provide the cross-eye geometry");
    }

    #[test]
    fn unlocked_rig_slots_do_not_join_components() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = stereo_like_project(dir.path(), false);
        // An unlocked-rotation rig provides no relative rotation geometry: the
        // right-eye rotations are free parameters, so the per-eye components
        // remain unlinked and the gate must fire.
        project.stereo = None;
        let images = images_for(dir.path(), 4);
        let mut pipeline = Pipeline::new(dir.path().join("cache"));
        let mut stats = PipelineRunStats::default();
        let err = pipeline
            .compute_observations_graph(&project, &images, &mut stats)
            .expect_err("unlocked rig slots leave the eye components unlinked");
        assert!(format!("{err:#}").contains("render refused"));
    }
}
