use aurastitch_core::final_render_quality::{
    render_quality_to_output, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_core::types::{CameraPose, Projection};
use image::{DynamicImage, RgbaImage};
use std::collections::BTreeMap;

#[test]
fn test_renderer_respects_translation() {
    // Two identical images.
    let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
        100,
        100,
        image::Rgba([255, 0, 0, 255]),
    ));
    let images = vec![img.clone(), img.clone()];

    // Camera 0 at origin.
    let cam0 = CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: Some([0.0, 0.0, 0.0]),
    };

    // Camera 1 translated by 0.1 units to the right.
    // We look at Z=1 plane.
    let cam1 = CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 100.0,
        lens: None,
        ca: None,
        translation: Some([0.1, 0.0, 0.0]),
    };

    let cameras = vec![cam0, cam1];

    let params = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: aurastitch_core::panorama::EditorState {
            output_width: 200,
            output_height: 100,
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

    let result = out.into_image_rgba8().unwrap();

    let mut out2 = InMemoryTiledOutput::default();
    let mut cameras2 = cameras.clone();
    // Change translation of camera 1.
    cameras2[1].translation = Some([0.2, 0.0, 0.0]);
    render_quality_to_output(
        &images,
        &cameras2,
        &params.editor,
        &params.masks,
        &params,
        &mut out2,
        None,
        None,
        None,
    )
    .unwrap();
    let result2 = out2.into_image_rgba8().unwrap();

    assert_ne!(
        result, result2,
        "Output should be different if translation was respected!"
    );
}
