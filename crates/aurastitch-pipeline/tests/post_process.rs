use aurastitch_core::hdr::{HdrWorkflow, ToneMapParams};
use aurastitch_pipeline::Pipeline;
use aurastitch_project::{AuraProjectV1, ImageRef, ProjectImageV1};
use image::{Rgba, RgbaImage};
use std::{collections::BTreeMap, path::PathBuf};

#[test]
fn true_hdr_preview_changes_preview_only_and_reports_export_post_process() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let proj_dir = dir.path().join("proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let project_path = proj_dir.join("p.json");

    let a = proj_dir.join("a.png");
    let b = proj_dir.join("b.png");
    let c = proj_dir.join("c.png");

    RgbaImage::from_pixel(32, 16, Rgba([255, 128, 64, 255]))
        .save(&a)
        .unwrap();
    RgbaImage::from_pixel(32, 16, Rgba([255, 240, 220, 255]))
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
            project_image(0, "a.png", Some("b1"), Some(0.25)),
            project_image(1, "b.png", Some("b1"), Some(1.0)),
            project_image(2, "c.png", None, None),
        ],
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
        // Render gate: the bracket members are solid colors (deliberately
        // unalignable), so the fixture carries explicit manual geometry — one
        // identity control point linking the bracket group (via member 0) to
        // image 2. The bracket merge remaps it onto the merged image list, so
        // the merged two-image project stays connected. `Noop` BA keeps the
        // cameras at the identity initial pose, so rendered pixels are
        // unchanged from the pre-gate fixture.
        control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
            aurastitch_core::control_points::ControlPointsV1 {
                version: 1,
                points: vec![aurastitch_core::control_points::ControlPoint {
                    id: Some("cp-post-process".to_string()),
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
            tonemap: ToneMapParams {
                exposure: 1.25,
                contrast: 2.0,
                saturation: 0.45,
                gamma: 2.2,
                ..Default::default()
            },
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

    let mut mask_vals = vec![0u8; 32 * 16 * 3];
    for p in mask_vals.as_chunks_mut::<3>().0 {
        p[0] = 255;
    }
    let mask_img = aurastitch_core::render::MaskImage::new(32, 16, mask_vals).unwrap();
    project.masks.insert(
        2,
        aurastitch_project::write_mask_asset_png(&proj_dir, 2, "hc", &mask_img).unwrap(),
    );
    project.save_json(&project_path).unwrap();

    let mut display_project = project.clone();
    display_project.editor_ui.post_process.preview_mode =
        aurastitch_project::EditorPreviewModeV1::DisplayReferred;
    let mut hdr_preview_project = project.clone();
    hdr_preview_project.editor_ui.post_process.preview_mode =
        aurastitch_project::EditorPreviewModeV1::TrueHdr;

    let mut preview_pipeline = Pipeline::new(cache.clone());
    let display_preview = preview_pipeline
        .stitch_preview(
            &project_path,
            &display_project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    let hdr_preview = preview_pipeline
        .stitch_preview(
            &project_path,
            &hdr_preview_project,
            aurastitch_core::ba_backend::BaBackend::Noop,
        )
        .unwrap();
    assert!(!display_preview.preview_png.is_empty());
    assert!(!hdr_preview.preview_png.is_empty());

    let mut display_out = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_, _, _, _, _, display_report) = preview_pipeline
        .render_final_to_output(
            &project_path,
            &display_project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut display_out,
        )
        .unwrap();
    let mut hdr_out = aurastitch_core::render::InMemoryTiledOutput::default();
    let (_, _, _, _, _, hdr_report) = preview_pipeline
        .render_final_to_output(
            &project_path,
            &hdr_preview_project,
            aurastitch_core::ba_backend::BaBackend::Noop,
            &mut hdr_out,
        )
        .unwrap();

    assert_eq!(
        display_out.into_image_rgba8().unwrap().into_raw(),
        hdr_out.into_image_rgba8().unwrap().into_raw()
    );

    let post = display_report.post_process.expect("post-process report");
    assert_eq!(post.hdr_workflow, "merge_to_hdr");
    assert_eq!(post.hdr_exposure_ev, Some(1.25));
    assert_eq!(post.tone_curve_strength, Some(2.0));
    assert_eq!(post.saturation, Some(0.45));
    assert_eq!(hdr_report.post_process.unwrap().hdr_exposure_ev, Some(1.25));
}

fn project_image(
    id: u32,
    name: &str,
    bracket_id: Option<&str>,
    exposure_value: Option<f32>,
) -> ProjectImageV1 {
    ProjectImageV1 {
        id,
        image: ImageRef {
            path: PathBuf::from(name),
            content_hash: Some(format!("h{id}")),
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
        priority: if id == 2 { -10 } else { 0 },
        blend_priority: 100,
        exposure_gain_rgb: None,
        bracket_id: bracket_id.map(str::to_string),
        exposure_value,
        embedded_lens_profile: None,
        unplaced: None,
    }
}
