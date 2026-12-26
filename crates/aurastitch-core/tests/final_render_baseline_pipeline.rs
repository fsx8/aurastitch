use aurastitch_core::control_points::{ControlPoint2D, ControlPoints, ControlPointsV2, ImageRef};
use aurastitch_core::panorama::EditorState;
use aurastitch_core::types::{FeatureDetector, Projection, StitchParams};
use aurastitch_core::{
    ba_backend::BaBackend,
    final_render_baseline::{render_baseline_panorama, BaselineRenderParams},
    StitchOutput,
};
use std::path::PathBuf;

/// A red and a green 64x32 frame.
fn write_pair(dir: &std::path::Path) -> [PathBuf; 2] {
    [("a.png", [255, 0, 0, 255]), ("b.png", [0, 255, 0, 255])].map(|(name, color)| {
        let path = dir.join(name);
        image::RgbaImage::from_pixel(64, 32, image::Rgba(color))
            .save(&path)
            .unwrap();
        path
    })
}

/// Two ties between the frames, with the first named `a` and the second `b`.
fn control_points(a: ImageRef, b: ImageRef) -> ControlPoints {
    let point =
        |id: &str, image: &ImageRef, x: f64, y: f64, linked_to: Option<&str>| ControlPoint2D {
            id: id.to_string(),
            image: image.clone(),
            x,
            y,
            linked_to: linked_to.map(str::to_string),
            enabled: Some(true),
            weight: Some(3.0),
        };
    ControlPoints::V2(ControlPointsV2 {
        version: 2,
        points: vec![
            point("p0", &a, 32.0, 16.0, Some("p1")),
            point("p1", &b, 33.0, 16.0, None),
            point("p2", &a, 10.0, 8.0, Some("p3")),
            point("p3", &b, 12.0, 9.0, None),
        ],
    })
}

fn render(inputs: &[PathBuf], control_points: Option<ControlPoints>) -> StitchOutput {
    let params = StitchParams {
        feature_detector: FeatureDetector::Akaze,
        confidence_threshold: 0.8,
        projection: Projection::Spherical,
        blend_strength: 5.0,
        force: true,
        allow_fisheye: false,
        fisheye_output_fov_deg: None,
        preview_max_dimension: None,
        control_points,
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
    let out = render_baseline_panorama(inputs, params, baseline).unwrap();

    // Both frames sit around the center of the canvas, and only there.
    assert_eq!(out.cameras.len(), 2);
    let pano = out.preview_image.to_rgba8();
    assert_eq!(pano.dimensions(), (101, 51));
    let center = pano.get_pixel(50, 25).0;
    assert!(
        center[3] == 255 && center[0].max(center[1]) > 100 && center[2] == 0,
        "center pixel {center:?}"
    );
    assert_eq!(pano.get_pixel(0, 25).0[3], 0, "nothing was shot backwards");
    out
}

#[test]
fn baseline_final_render_control_points_change_cameras() {
    let dir = tempfile::tempdir().unwrap();
    let inputs = write_pair(dir.path());

    let free = render(&inputs, None);
    let tied = render(
        &inputs,
        Some(control_points(ImageRef::Index(0), ImageRef::Index(1))),
    );
    // Control points should measurably change at least one camera matrix element.
    assert_ne!(free.cameras[1].rotation, tied.cameras[1].rotation);
}

/// Control points may name their images by file name; they must tie the same
/// frames as by index. A name that is not resolved would leave the cameras of
/// a render without control points.
#[test]
fn baseline_final_render_resolves_image_id_strings() {
    let dir = tempfile::tempdir().unwrap();
    let inputs = write_pair(dir.path());

    let by_index = render(
        &inputs,
        Some(control_points(ImageRef::Index(0), ImageRef::Index(1))),
    );
    let by_name = render(
        &inputs,
        Some(control_points(
            ImageRef::Id("a.png".to_string()),
            ImageRef::Id("b.png".to_string()),
        )),
    );
    for (a, b) in by_index.cameras.iter().zip(&by_name.cameras) {
        assert_eq!(a.rotation, b.rotation);
        assert_eq!(a.focal_length_px, b.focal_length_px);
    }
    assert_ne!(
        render(&inputs, None).cameras[1].rotation,
        by_name.cameras[1].rotation
    );
}
