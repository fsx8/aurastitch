//! What the cache keys cover and which stages an edit recomputes.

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
    assert_eq!(RENDER_PREVIEW_V1, "render:preview-v59");
    assert_eq!(
        RENDER_TILE_COMPATIBILITY,
        "render-tiles:alpha-fill-deghost-v80"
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
                unplaced: None,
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
                unplaced: None,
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
        image_map: None,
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
