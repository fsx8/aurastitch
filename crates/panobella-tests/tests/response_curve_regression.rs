use std::collections::BTreeMap;
use std::path::PathBuf;

use image::{Rgb, RgbImage};
use panobella_core::color::InputDecodePolicy;
use panobella_core::hdr::ResponseCurveAssetV1;
use panobella_project::{ImageRef, PanobellaProjectV1, PhotometricSettingsV1, ProjectImageV1};

fn project_image(id: u32, rel: &str) -> ProjectImageV1 {
    ProjectImageV1 {
        id,
        image: ImageRef {
            path: PathBuf::from(rel),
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
        bracket_id: Some("bracket-0".to_string()),
        exposure_value: None,
        embedded_lens_profile: None,
        unplaced: None,
    }
}

fn make_project() -> PanobellaProjectV1 {
    PanobellaProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![project_image(0, "a.png"), project_image(1, "b.png")],
        lens_groups: Vec::new(),
        lens_group_camera_overrides: BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: BTreeMap::new(),
        lens_db_decisions: BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: BTreeMap::new(),
        image_response_curves: BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: PhotometricSettingsV1::default(),
        output: panobella_project::OutputSettingsV1::default(),
        color_management: panobella_project::ColorManagementSettingsV1::default(),
        metadata: panobella_project::ProjectMetadataV1::default(),
        metadata_placement: panobella_project::MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: panobella_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

#[test]
fn response_curve_estimation_regression_tracks_metrics_and_camera_key() {
    let tmp = tempfile::tempdir().unwrap();
    let mut img_a = RgbImage::new(16, 16);
    let mut img_b = RgbImage::new(16, 16);
    for y in 0..16 {
        for x in 0..16 {
            let base = (y * 16 + x) as u8;
            img_a.put_pixel(x, y, Rgb([base / 2, base / 2, base / 2]));
            img_b.put_pixel(x, y, Rgb([base, base, base]));
        }
    }
    img_a.save(tmp.path().join("a.png")).unwrap();
    img_b.save(tmp.path().join("b.png")).unwrap();

    let mut project = make_project();
    project.images[0].exposure_value = Some(1.0);
    project.images[1].exposure_value = Some(2.0);
    project.images[0].exif = Some(panobella_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Sony".to_string()),
        model_name: Some("A7C".to_string()),
        ..Default::default()
    });
    project.images[1].exif = Some(panobella_core::exif::ExifSummary {
        has_exif: true,
        make_name: Some("Sony".to_string()),
        model_name: Some("A7C".to_string()),
        ..Default::default()
    });

    let estimate = project
        .estimate_response_curve_for_bracket_id(
            tmp.path(),
            "bracket-0",
            Some("dataset://m20-e1"),
            "0.1.0",
        )
        .unwrap();

    assert_eq!(
        estimate.asset.camera_model_key.as_deref(),
        Some("sony::a7c")
    );
    assert!(estimate.asset.id.starts_with("response-curve::sony::a7c::"));
    assert_eq!(estimate.metrics.sample_count, 256);
    assert!(
        estimate.metrics.coverage > 0.45,
        "metrics={:?}",
        estimate.metrics
    );
    assert!(estimate.metrics.residual_p95 >= estimate.metrics.residual_mean);
}

#[test]
fn response_curve_decode_regression_changes_single_image_pixels() {
    let mut curve = ResponseCurveAssetV1::identity("curve-1", "Curve 1");
    if let panobella_core::hdr::ResponseCurveChannelsV1::Mono { samples } = &mut curve.channels {
        for (idx, sample) in samples.iter_mut().enumerate() {
            let t = idx as f32 / 255.0;
            *sample = t.powf(1.6);
        }
        samples[0] = 0.0;
        samples[255] = 1.0;
    }
    curve.refresh_content_hash();

    let img = image::DynamicImage::ImageRgb8(RgbImage::from_pixel(1, 1, Rgb([128, 128, 128])));
    let decoded = panobella_core::hdr::decode_image_with_response_curve(
        &img,
        InputDecodePolicy::AssumeSRGB,
        &curve,
    )
    .to_rgb32f();
    let px = decoded.get_pixel(0, 0).0;
    assert!(px[0] < 0.5, "pixel={px:?}");
    assert!((px[0] - px[1]).abs() < 1e-6);
    assert!((px[1] - px[2]).abs() < 1e-6);
}
