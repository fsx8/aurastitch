use aurastitch_core::final_render_quality::{
    render_quality_to_output, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_core::types::{CameraPose, Projection};
use image::{DynamicImage, RgbaImage};
use std::collections::BTreeMap;

/// Renders one black picture with a white column in its center, taken `t` to
/// the right of the viewpoint, and returns where the column lands (canvas x).
fn column_after_moving_the_camera(t: f64) -> f64 {
    let images = [DynamicImage::ImageRgba8(RgbaImage::from_fn(
        101,
        101,
        |x, _| {
            let v = if x.abs_diff(50) <= 1 { 255 } else { 0 };
            image::Rgba([v, v, v, 255])
        },
    ))];
    let cameras = [CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: Some([t, 0.0, 0.0]),
    }];
    let params = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: aurastitch_core::panorama::EditorState {
            output_width: 720,
            output_height: 360,
            projection: Projection::Spherical,
            ..Default::default()
        },
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 256,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: Default::default(),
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
        hole_fill: Default::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    };

    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &params.editor,
        &params.masks,
        &params,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
    let pano = out.into_image_rgba8().unwrap();
    let (mut sum, mut weight) = (0.0, 0.0);
    for x in 0..pano.width() {
        let v = f64::from(pano.get_pixel(x, pano.height() / 2)[0]);
        sum += v * f64::from(x);
        weight += v;
    }
    assert!(weight > 0.0, "the column is not on the canvas");
    sum / weight
}

/// The viewpoint plane is at distance one, so a point straight ahead of a
/// camera moved by `t` lies at the angle `atan(t)` from the viewpoint.
#[test]
fn a_moved_camera_shifts_its_picture_by_the_parallax_of_the_plane() {
    let px_per_rad = 719.0 / std::f64::consts::TAU;
    for t in [-0.2, 0.0, 0.1, 0.2f64] {
        let expected = 359.5 + t.atan() * px_per_rad;
        let got = column_after_moving_the_camera(t);
        assert!(
            (got - expected).abs() < 0.3,
            "camera at {t}: column at {got:.2}, expected {expected:.2}"
        );
    }
}
