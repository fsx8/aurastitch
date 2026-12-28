//! Preview, final render and their run reports.

use super::*;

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
