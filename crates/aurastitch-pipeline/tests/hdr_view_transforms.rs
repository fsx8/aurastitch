use aurastitch_core::hdr::{HdrWorkflow, ToneMapParams};
use aurastitch_pipeline::Pipeline;
use aurastitch_project::{AuraProjectV1, ImageRef, ProjectImageV1};
use image::{Rgba, RgbaImage};
use std::{collections::BTreeMap, path::PathBuf};

#[test]
fn tonemap_affects_sdr_preview_but_not_hdr_exports() {
    let _ = tracing_subscriber::fmt::try_init();

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project_path = proj_dir.join("p.json");

    // Two bracket members that will be merged to HDR radiance.
    let a = proj_dir.join("a.png");
    let b = proj_dir.join("b.png");
    // A third image is required so the panorama pipeline still has >= 2 images after merging.
    let c = proj_dir.join("c.png");

    RgbaImage::from_pixel(32, 16, Rgba([255, 255, 255, 255]))
        .save(&a)
        .unwrap();
    RgbaImage::from_pixel(32, 16, Rgba([255, 255, 255, 255]))
        .save(&b)
        .unwrap();
    RgbaImage::from_pixel(32, 16, Rgba([0, 0, 0, 255]))
        .save(&c)
        .unwrap();

    let mut project = AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: Default::default(),
        planar: Default::default(),
        images: vec![
            ProjectImageV1 {
                id: 0,
                image: ImageRef {
                    path: PathBuf::from("a.png"),
                    content_hash: Some("ha".to_string()),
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
                bracket_id: Some("b1".to_string()),
                exposure_value: Some(0.25),
                embedded_lens_profile: None,
                unplaced: None,
            },
            ProjectImageV1 {
                id: 1,
                image: ImageRef {
                    path: PathBuf::from("b.png"),
                    content_hash: Some("hb".to_string()),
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
                bracket_id: Some("b1".to_string()),
                exposure_value: Some(1.0),
                embedded_lens_profile: None,
                unplaced: None,
            },
            ProjectImageV1 {
                id: 2,
                image: ImageRef {
                    path: PathBuf::from("c.png"),
                    content_hash: Some("hc".to_string()),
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
                priority: -10,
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
        // Render gate: the bracket members are solid colors (deliberately
        // unalignable), so this fixture carries explicit manual geometry — one
        // identity control point linking the bracket group (via member 0) to
        // image 2. The bracket merge remaps control points onto the merged
        // image list (a 0<->1 point would be dropped as intra-bracket), so the
        // merged two-image project stays connected and renders. `Noop` BA keeps
        // the cameras at the identity initial pose, so the rendered pixels are
        // unchanged from the pre-gate fixture.
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("cp-hdr-view".to_string()),
                    image_i: 0,
                    image_j: 2,
                    point_i: [16.0, 8.0],
                    point_j: [16.0, 8.0],
                    enabled: Some(true),
                    weight: Some(1.0),
                }],
            },
        )),
        masks: BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1 {
            exposure_comp: "off".to_string(),
            seam: "off".to_string(),
            hdr_workflow: HdrWorkflow::MergeToHdr,
            tonemap: ToneMapParams::default(),
            ..Default::default()
        },
        output: aurastitch_project::OutputSettingsV1::default(),
        color_management: aurastitch_project::ColorManagementSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState {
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

    // Exclude image 2 completely so output pixels come from the merged HDR bracket.
    let mut mask_vals = vec![0u8; 32 * 16 * 3];
    for p in mask_vals.as_chunks_mut::<3>().0 {
        p[0] = 255; // R=exclude
        p[1] = 0;
        p[2] = 0;
    }
    let mask_img = aurastitch_core::render::MaskImage::new(32, 16, mask_vals).unwrap();
    project.masks.insert(
        2,
        aurastitch_project::write_mask_asset_png(&proj_dir, 2, "hc", &mask_img).unwrap(),
    );
    project.save_json(&project_path).unwrap();

    let mut pipeline = Pipeline::new(cache);

    // HDR float export path must remain scene-linear (no tone mapping baked).
    let mut out_f32 = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
    let _ = pipeline
        .render_final_to_output_rgb_f32(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out_f32,
        )
        .unwrap();
    let (_w, _h, rgb_f32) = out_f32.into_rgb_f32().unwrap();
    let max_f32 = rgb_f32.iter().copied().fold(0.0f32, |a, b| a.max(b));
    assert!(
        max_f32 > 1.2,
        "expected HDR export to retain >1.0 scene-linear values; max={max_f32}"
    );

    // SDR render path should apply tone mapping as a view transform.
    let mut out_sdr = aurastitch_core::render::InMemoryTiledOutput::default();
    let _ = pipeline
        .render_final_to_output(
            &project_path,
            &project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut out_sdr,
        )
        .unwrap();
    let img = out_sdr.into_image_rgba8().unwrap();
    let raw = img.into_raw();
    let max_rgb_u8 = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| px[0].max(px[1]).max(px[2]))
        .max()
        .unwrap_or(0);
    assert!(
        max_rgb_u8 < 255,
        "expected SDR output to be tone-mapped (not clamped to 255); max_rgb_u8={max_rgb_u8}"
    );
}
