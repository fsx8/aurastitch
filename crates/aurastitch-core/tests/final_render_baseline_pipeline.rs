use aurastitch_core::control_points::{ControlPoint2D, ControlPoints, ControlPointsV2, ImageRef};
use aurastitch_core::panorama::EditorState;
use aurastitch_core::types::{FeatureDetector, Projection, StitchParams};
use aurastitch_core::{
    ba_backend::BaBackend,
    final_render_baseline::{render_baseline_panorama, BaselineRenderParams},
};

#[test]
fn baseline_final_render_control_points_change_cameras() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");

    let img_a = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([255, 0, 0, 255]),
    ));
    let img_b = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([0, 255, 0, 255]),
    ));
    img_a.save(&a).unwrap();
    img_b.save(&b).unwrap();

    let base_params = StitchParams {
        feature_detector: FeatureDetector::Akaze,
        confidence_threshold: 0.8,
        projection: Projection::Spherical,
        blend_strength: 5.0,
        force: true,
        allow_fisheye: false,
        fisheye_output_fov_deg: None,
        preview_max_dimension: None,
        control_points: None,
        exposure_comp: Default::default(),
        white_balance: Default::default(),
        per_image_white_balance: Default::default(),
        vignetting: Default::default(),
        exposure_group_ids: Default::default(),
        white_balance_group_ids: Default::default(),
        vignette_group_ids: Default::default(),
        hdr_workflow: Default::default(),
        tonemap: Default::default(),
        raw_preprocess: Default::default(),
        viewpoint_plane_axis: "z".to_string(),
    };

    let baseline = BaselineRenderParams {
        ba_backend: BaBackend::InProcess,
        editor: EditorState {
            output_width: 101,
            output_height: 51,
            projection: Projection::Spherical,
            ..EditorState::default()
        },
        masks: std::collections::BTreeMap::new(),
        patches: Vec::new(),
        tile_size: 32,
    };

    let out_no_cp = render_baseline_panorama(
        &[a.clone(), b.clone()],
        base_params.clone(),
        baseline.clone(),
    )
    .unwrap();
    assert_eq!(out_no_cp.cameras.len(), 2);

    let cps = ControlPoints::V2(ControlPointsV2 {
        version: 2,
        points: vec![
            ControlPoint2D {
                id: "p0".to_string(),
                image: ImageRef::Index(0),
                x: 32.0,
                y: 16.0,
                linked_to: Some("p1".to_string()),
                enabled: Some(true),
                weight: Some(3.0),
            },
            ControlPoint2D {
                id: "p1".to_string(),
                image: ImageRef::Index(1),
                x: 33.0,
                y: 16.0,
                linked_to: None,
                enabled: Some(true),
                weight: Some(3.0),
            },
            ControlPoint2D {
                id: "p2".to_string(),
                image: ImageRef::Index(0),
                x: 10.0,
                y: 8.0,
                linked_to: Some("p3".to_string()),
                enabled: Some(true),
                weight: Some(3.0),
            },
            ControlPoint2D {
                id: "p3".to_string(),
                image: ImageRef::Index(1),
                x: 12.0,
                y: 9.0,
                linked_to: None,
                enabled: Some(true),
                weight: Some(3.0),
            },
        ],
    });

    let mut params_cp = base_params;
    params_cp.control_points = Some(cps);

    let out_cp = render_baseline_panorama(&[a, b], params_cp, baseline).unwrap();
    assert_eq!(out_cp.cameras.len(), 2);

    // Control points should measurably change at least one camera matrix element.
    assert_ne!(out_no_cp.cameras[1].rotation, out_cp.cameras[1].rotation);
}

#[test]
fn baseline_final_render_resolves_image_id_strings() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");

    let img_a = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([255, 0, 0, 255]),
    ));
    let img_b = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        32,
        image::Rgba([0, 255, 0, 255]),
    ));
    img_a.save(&a).unwrap();
    img_b.save(&b).unwrap();

    let mut params = StitchParams {
        feature_detector: FeatureDetector::Akaze,
        confidence_threshold: 0.8,
        projection: Projection::Spherical,
        blend_strength: 5.0,
        force: true,
        allow_fisheye: false,
        fisheye_output_fov_deg: None,
        preview_max_dimension: None,
        control_points: None,
        exposure_comp: Default::default(),
        white_balance: Default::default(),
        per_image_white_balance: Default::default(),
        vignetting: Default::default(),
        exposure_group_ids: Default::default(),
        white_balance_group_ids: Default::default(),
        vignette_group_ids: Default::default(),
        hdr_workflow: Default::default(),
        tonemap: Default::default(),
        raw_preprocess: Default::default(),
        viewpoint_plane_axis: "z".to_string(),
    };

    // Use string image IDs matching basenames; baseline final render should resolve these.
    let cps = ControlPoints::V2(ControlPointsV2 {
        version: 2,
        points: vec![
            ControlPoint2D {
                id: "p0".to_string(),
                image: ImageRef::Id("a.png".to_string()),
                x: 32.0,
                y: 16.0,
                linked_to: Some("p1".to_string()),
                enabled: Some(true),
                weight: Some(3.0),
            },
            ControlPoint2D {
                id: "p1".to_string(),
                image: ImageRef::Id("b.png".to_string()),
                x: 33.0,
                y: 16.0,
                linked_to: None,
                enabled: Some(true),
                weight: Some(3.0),
            },
            ControlPoint2D {
                id: "p2".to_string(),
                image: ImageRef::Id("a.png".to_string()),
                x: 10.0,
                y: 8.0,
                linked_to: Some("p3".to_string()),
                enabled: Some(true),
                weight: Some(3.0),
            },
            ControlPoint2D {
                id: "p3".to_string(),
                image: ImageRef::Id("b.png".to_string()),
                x: 12.0,
                y: 9.0,
                linked_to: None,
                enabled: Some(true),
                weight: Some(3.0),
            },
        ],
    });
    params.control_points = Some(cps);

    let out = render_baseline_panorama(
        &[a, b],
        params,
        BaselineRenderParams {
            ba_backend: BaBackend::InProcess,
            editor: EditorState {
                output_width: 101,
                output_height: 51,
                projection: Projection::Spherical,
                ..EditorState::default()
            },
            masks: std::collections::BTreeMap::new(),
            patches: Vec::new(),
            tile_size: 16,
        },
    )
    .unwrap();
    assert_eq!(out.cameras.len(), 2);
}
