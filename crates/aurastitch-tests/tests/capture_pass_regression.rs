use aurastitch_core::{
    ba_backend::BaBackend,
    control_points::{ControlPoint, ControlPoints, ControlPointsV1},
    exif::ExifSummary,
    observations::schema::ProjectCameraSolutionV1,
    seam::SeamMap,
    types::{CameraPose, Projection},
};
use aurastitch_project::{
    camera_solution_inputs_hash, refresh_image_hash_identities, AuraProjectV1,
};
use image::{Rgba, RgbaImage};

// Four synthetic photographs: a dark foreground spans two overlapping
// exposures in the first pass and touches their top coverage edge. The
// second pass sees background in those positions.
#[test]
fn automatic_seam_keeps_a_foreground_spanning_two_exposures() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let images = (0..4)
        .map(|id| serde_json::json!({"id": id, "image": {"path": format!("{id}.png")}}))
        .collect::<Vec<_>>();
    let mut project: AuraProjectV1 = serde_json::from_value(serde_json::json!({
        "version": 1, "images": images
    }))?;
    for (image, second) in project.images.iter_mut().zip([0, 2, 17, 19]) {
        let i = image.id;
        RgbaImage::from_fn(256, 256, |x, y| {
            let covered = i >= 2 || (y >= 40 && (i != 0 || x < 153) && (i != 1 || x >= 104));
            let body = (72..185).contains(&x) && (82..135).contains(&y);
            let protrusion = (76..180).contains(&x) && (40..62).contains(&y);
            let connector = (108..116).contains(&x) && (62..82).contains(&y);
            let foreground = i < 2 && (body || protrusion || connector);
            let gray = if foreground { 22 } else { 190 };
            Rgba([gray, gray, gray, if covered { 255 } else { 0 }])
        })
        .save(dir.path().join(&image.image.path))?;
        image.exif = Some(ExifSummary {
            capture_time: Some(format!("2025-01-01T00:00:{second:02}Z")),
            ..Default::default()
        });
    }
    let points = [(0, 1, 24), (1, 2, 6), (2, 3, 24)]
        .into_iter()
        .flat_map(|(i, j, n)| {
            (0..n).map(move |p| {
                let xy = [
                    110.0 + 4.0 * f64::from(p % 6),
                    155.0 + 8.0 * f64::from(p / 6),
                ];
                ControlPoint {
                    id: None,
                    image_i: i,
                    image_j: j,
                    point_i: xy,
                    point_j: xy,
                    enabled: None,
                    weight: None,
                }
            })
        })
        .collect();
    project.control_points = Some(ControlPoints::V1(ControlPointsV1 { version: 1, points }));
    project.editor.projection = Projection::Rectilinear;
    project.editor.output_width = 256;
    project.editor.output_height = 256;
    project.editor.rectilinear_hfov_deg = Some(90.0);
    project.photometric.deghost = "auto".to_string();
    project.photometric.exposure_comp = "off".to_string();
    project.photometric.seam = "on".to_string();
    project.photometric.seam_mode = "graphcut".to_string();
    project.photometric.ghost_res = 0.5;
    let path = dir.path().join("project.json");
    refresh_image_hash_identities(dir.path(), &mut project);
    let pose = CameraPose {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        focal_length_px: 128.0,
        lens: None,
        translation: None,
        ca: None,
    };
    project.camera_solution = Some(ProjectCameraSolutionV1 {
        version: 1,
        poses: project
            .images
            .iter()
            .map(|image| (image.id, pose.clone()))
            .collect(),
        inputs_hash: camera_solution_inputs_hash(&project),
        mean_reprojection_error_px: 0.0,
        solver: "synthetic fixture".to_string(),
        placement: None,
    });
    let mut pipeline = aurastitch_pipeline::Pipeline::new(dir.path().join("cache"));
    let with_pass = pipeline.compute_final_artifacts(&path, &project, BaBackend::InProcess)?;
    let Some(SeamMap::LabelMap { width, labels, .. }) = with_pass.seam else {
        panic!("expected a graph-cut label map");
    };
    for (x, expected) in [(88, 0), (168, 1)] {
        assert_eq!(labels[(108 * width + x) as usize], expected);
    }
    // A handoff through the area of agreement below the clipped protrusion
    // keeps the latter out of the composite while preserving the body.
    assert!(matches!(labels[(55 * width + 140) as usize], 2 | 3));

    // The same camera geometry and cache, with consecutive timestamps, must
    // fall back to the single-source motion policy without reusing the pass seam.
    for (image, second) in project.images.iter_mut().zip([0, 2, 4, 6]) {
        image.exif.as_mut().unwrap().capture_time = Some(format!("2025-01-01T00:00:{second:02}Z"));
    }
    let continuous = pipeline.compute_final_artifacts(&path, &project, BaBackend::InProcess)?;
    let Some(SeamMap::LabelMap {
        labels: fallback, ..
    }) = continuous.seam
    else {
        panic!("expected a graph-cut label map");
    };
    assert_ne!(labels, fallback);
    assert!(fallback[(108 * width + 88) as usize] >= 2);
    assert!(fallback[(108 * width + 168) as usize] >= 2);
    Ok(())
}

/// The preset seam isolates the effect of blending two passes that see
/// the same part of a thin silhouette against different skies.
#[test]
fn exposure_mismatched_silhouette_stays_visible_at_the_seam() -> anyhow::Result<()> {
    use aurastitch_core::{
        blend::score::{FusionAlgorithm, WELL_EXPOSED_SIGMA},
        color::{ColorPolicy, ViewTransform},
        dither::DitherMode,
        final_render_quality::{
            render_quality_to_output, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable,
            SeamMode,
        },
        hdr::ToneMapApplicationMode,
        panorama::EditorState,
        render::InMemoryTiledOutput,
    };
    use image::{DynamicImage, ImageBuffer};

    const SIZE: u32 = 128;
    let first = ImageBuffer::from_fn(SIZE, SIZE, |x, _| {
        let level = if (52..=57).contains(&x) { 0.04 } else { 0.9 };
        Rgba([level, level, level, 1.0])
    });
    let later = ImageBuffer::from_pixel(SIZE, SIZE, Rgba([0.08, 0.08, 0.08, 1.0]));
    let images = [
        DynamicImage::ImageRgba32F(first),
        DynamicImage::ImageRgba32F(later),
    ];
    let camera = CameraPose {
        rotation: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        focal_length_px: 63.5,
        lens: None,
        translation: None,
        ca: None,
    };
    let cameras = [camera.clone(), camera];
    let seam = SeamMap::LabelMap {
        width: SIZE,
        height: SIZE,
        labels: (0..SIZE * SIZE)
            .map(|p| u16::from(p % SIZE >= 64))
            .collect(),
    };
    let render_with_view = |images: &[DynamicImage],
                            blend,
                            tile_size,
                            view_transform|
     -> anyhow::Result<RgbaImage> {
        let params = QualityRenderParams {
            render_threads:
                aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
            ba_backend: BaBackend::Noop,
            editor: EditorState {
                projection: Projection::Rectilinear,
                output_width: SIZE,
                output_height: SIZE,
                rectilinear_hfov_deg: Some(90.0),
                ..Default::default()
            },
            masks: Default::default(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            seam: SeamEnable::On,
            seam_mode: SeamMode::GraphCut,
            seam_align: false,
            seam_level: false,
            seam_params: Default::default(),
            priorities: None,
            blend_priorities: None,
            blend,
            multiband_levels: Some(5),
            feather_radius: 0,
            exposure_fusion: false,
            exposure_fusion_sigma: WELL_EXPOSED_SIGMA,
            exposure_fusion_algorithm: FusionAlgorithm::Default,
            exposure_fusion_single: false,
            zero_overlap: false,
            color_policy: ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform,
            localwarp: None,
            hole_fill: Default::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".into(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: ToneMapApplicationMode::Full,
            dither: DitherMode::Off,
        };
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            images,
            &cameras,
            &params.editor,
            &params.masks,
            &params,
            &mut out,
            None,
            Some(&seam),
            None,
        )?;
        Ok(out.into_image_rgba8()?)
    };
    let render = |images: &[DynamicImage], blend, tile_size| {
        render_with_view(images, blend, tile_size, ViewTransform::None)
    };

    let unchecked = render(&images, BlendMode::Multiband, 48)?;
    let guarded = render(&images, BlendMode::MultibandShadowLimit, 48)?;
    let shadow = |image: &RgbaImage| (53..=56).all(|x| image.get_pixel(x, 64)[0] < 5);
    assert!(shadow(&unchecked));
    for x in 53..=56 {
        let pixel = guarded.get_pixel(x, 64);
        assert!(
            (35..=42).contains(&pixel[0]),
            "silhouette pixel {x}: {pixel:?}"
        );
    }
    assert!(unchecked
        .pixels()
        .zip(guarded.pixels())
        .all(|(a, b)| a[3] == b[3]));
    assert_eq!(unchecked.get_pixel(92, 64), guarded.get_pixel(92, 64));

    // A second fixture puts a twig beside the incoming plate's upper
    // coverage edge. The connected foreground and the clear sky above it
    // stay coherent when the render is split into different work tiles.
    let first = ImageBuffer::from_fn(SIZE, SIZE, |_, y| {
        let level = if y < 94 { 0.46 } else { 0.085 };
        Rgba([level, level, level, 1.0])
    });
    let later = ImageBuffer::from_fn(SIZE, SIZE, |x, y| {
        let twig = (61..=62).contains(&x) && (44..=79).contains(&y);
        let level = if twig || y >= 94 { 0.085 } else { 0.78 };
        let alpha = f32::from(x >= 58 && y >= 40);
        Rgba([level, level, level, alpha])
    });
    let images = [
        DynamicImage::ImageRgba32F(first),
        DynamicImage::ImageRgba32F(later),
    ];
    let tiled = render(&images, BlendMode::MultibandShadowLimit, 48)?;
    let unpartitioned = render(&images, BlendMode::MultibandShadowLimit, SIZE)?;
    let unchecked = render(&images, BlendMode::Multiband, 48)?;
    assert_eq!(tiled, unpartitioned);
    assert!(tiled
        .pixels()
        .zip(unchecked.pixels())
        .all(|(a, b)| a[3] == b[3]));
    for y in [45, 64] {
        let twig = tiled.get_pixel(61, y)[0];
        let sky = tiled.get_pixel(59, y)[0];
        assert!(
            sky.saturating_sub(twig) > 10,
            "twig at row {y}: {twig}, sky: {sky}"
        );
    }
    assert_eq!(tiled.get_pixel(61, 116), unchecked.get_pixel(61, 116));
    let coarse_tiled = render(&images, BlendMode::MultibandCoarseFeather, 48)?;
    let coarse_full = render(&images, BlendMode::MultibandCoarseFeather, SIZE)?;
    assert_eq!(coarse_tiled, coarse_full);
    assert!(coarse_tiled
        .pixels()
        .zip(unchecked.pixels())
        .all(|(a, b)| a[3] == b[3]));

    let rolloff = |tile_size| {
        render_with_view(
            &images,
            BlendMode::MultibandShadowLimit,
            tile_size,
            ViewTransform::RawSdrHighlightRolloff,
        )
    };
    let backlit = rolloff(48)?;
    assert_eq!(backlit, rolloff(SIZE)?);
    let pointwise = |x, y| {
        let pixel = tiled.get_pixel(x, y).0;
        let rgb = [pixel[0], pixel[1], pixel[2]].map(aurastitch_core::color::srgb_u8_to_linear_f32);
        ColorPolicy::with_strings("linear-srgb", "srgb", "srgb")
            .encode_linear_rgb_to_u8(ViewTransform::RawSdrHighlightRolloff.apply_linear_rgb(rgb))[0]
    };
    // ADR-0046: the capture-pass blend no longer restores detail that only
    // the non-owning plate carries, so the twig reaches the rolloff view at
    // the blended (lighter) level, where the silhouette guard leaves it to
    // the pointwise transform. It stays darker than the sky beside it.
    assert!(backlit.get_pixel(61, 64)[0].abs_diff(pointwise(61, 64)) <= 1);
    assert!(backlit.get_pixel(61, 64)[0] + 4 < backlit.get_pixel(59, 64)[0]);
    assert!(backlit.get_pixel(61, 116)[0].abs_diff(pointwise(61, 116)) <= 1);
    assert!(backlit.get_pixel(59, 64)[0].abs_diff(pointwise(59, 64)) <= 1);
    assert!(tiled
        .pixels()
        .zip(backlit.pixels())
        .all(|(a, b)| a[3] == b[3]));
    Ok(())
}
