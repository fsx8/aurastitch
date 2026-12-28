//! per-image Blend Priority: a relative overlap-share weight for the crossfade
//! blend, consulted ONLY while optimum seam finding is disabled. With 150 and
//! 100, more of the first image is used.
//!
//! The tests pin: (a) the share-factor helper contract, (b) default /
//! all-neutral renders stay byte-identical to the pre-field behavior,
//! (c) 150 vs 100 gives the first image the larger overlap share (exact
//! 60/40 split at symmetric feather weights), (d) exposure-fusion scores
//! still multiply the priority-weighted crossfade, and (e) the seam-off
//! crossfade is a different composite from the seam-on ownership blend.

use aurastitch_core::final_render_quality::{
    render_quality_to_output, BlendMode, MaskBehavior, QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_core::seam::{SeamMap, SeamParams};
use aurastitch_core::{
    panorama::EditorState,
    types::{CameraPose, Projection},
};
use image::{DynamicImage, Rgba, RgbaImage};
use std::collections::BTreeMap;

fn cam_yaw(yaw_deg: f64, focal: f64) -> CameraPose {
    let yaw = yaw_deg.to_radians();
    let (s, c) = yaw.sin_cos();
    let r = nalgebra::Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c);
    CameraPose {
        rotation: [
            [r[(0, 0)], r[(0, 1)], r[(0, 2)]],
            [r[(1, 0)], r[(1, 1)], r[(1, 2)]],
            [r[(2, 0)], r[(2, 1)], r[(2, 2)]],
        ],
        focal_length_px: focal,
        lens: None,
        ca: None,
        translation: None,
    }
}

/// Two identical solid-color cameras (full-canvas symmetric overlap: the
/// feather weights are exactly equal per pixel, so the crossfade share is
/// the pure priority ratio), red = image 0, green = image 1.
fn overlap_setup() -> (Vec<DynamicImage>, Vec<CameraPose>, EditorState) {
    let w = 64u32;
    let h = 32u32;
    let images = vec![
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 0, 0, 255]))),
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([0, 255, 0, 255]))),
    ];
    let cameras = vec![cam_yaw(0.0, 100.0), cam_yaw(0.0, 100.0)];
    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: w,
        output_height: h,
        ..Default::default()
    };
    (images, cameras, editor)
}

#[allow(clippy::too_many_arguments)]
fn params(
    editor: &EditorState,
    seam: SeamEnable,
    blend_priorities: Option<Vec<u32>>,
    exposure_fusion: bool,
) -> QualityRenderParams {
    QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 32,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_level: false,
        seam_params: SeamParams::default(),
        priorities: Some(vec![0, 0]),
        blend_priorities,
        // Feather + radius 0: the blend is the exact weighted average of the
        // raw (priority-scaled) feather weights — no softening, no pyramid —
        // so the share math in the assertions is exact.
        blend: BlendMode::Feather,
        multiband_levels: None,
        feather_radius: 0,
        exposure_fusion,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
        // Linear output encoding: output bytes are the linear blend values
        // scaled by 255 (round), keeping the share assertions exact.
        color_policy: aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            "linear-srgb",
            "srgb",
        ),
        view_transform: aurastitch_core::color::ViewTransform::None,
        localwarp: None,
        hole_fill: aurastitch_core::fill::HoleFillParams::default(),
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    }
}

fn render(
    images: &[DynamicImage],
    cameras: &[CameraPose],
    editor: &EditorState,
    params: &QualityRenderParams,
    seam: Option<&SeamMap>,
) -> RgbaImage {
    let mut out = InMemoryTiledOutput::default();
    render_quality_to_output(
        images,
        cameras,
        editor,
        &BTreeMap::new(),
        params,
        &mut out,
        None,
        seam,
        None,
    )
    .unwrap();
    out.into_image_rgba8().unwrap()
}

/// The render encodes through the output profile's sRGB transfer; expected
/// bytes are computed through the same function so the share assertions pin
/// the linear blend value, not an encoding constant.
fn enc(linear: f64) -> u8 {
    aurastitch_core::color::transfer::linear_f32_to_srgb_u8(linear as f32)
}

#[test]
fn blend_priority_factors_contract() {
    // Absent / empty / all-neutral → None: no multiply happens anywhere and
    // the render path stays byte-identical.
    assert_eq!(QualityRenderParams::blend_priority_factors(None), None);
    assert_eq!(
        QualityRenderParams::blend_priority_factors(Some(&[])),
        None::<Vec<f32>>
    );
    assert_eq!(
        QualityRenderParams::blend_priority_factors(Some(&[100, 100, 100])),
        None::<Vec<f32>>
    );
    // 150 vs 100 → factors 1.5 and 1.0.
    assert_eq!(
        QualityRenderParams::blend_priority_factors(Some(&[150, 100])),
        Some(vec![1.5, 1.0])
    );
    // 0 is legal (the image yields its overlap share entirely).
    assert_eq!(
        QualityRenderParams::blend_priority_factors(Some(&[0, 100])),
        Some(vec![0.0, 1.0])
    );
}

#[test]
fn seam_off_crossfade_default_and_all_neutral_are_byte_identical() {
    let (images, cameras, editor) = overlap_setup();

    let legacy = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, None, false),
        None,
    );
    let all_neutral = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, Some(vec![100, 100]), false),
        None,
    );
    // Sanity: the symmetric overlap crossfades 50/50 (share bytes go through
    // the output profile's sRGB transfer, hence enc(0.5)).
    let px = legacy.get_pixel(32, 16).0;
    assert_eq!(
        legacy.into_raw(),
        all_neutral.into_raw(),
        "all-neutral Blend Priority must reproduce the legacy no-priority crossfade byte-identically"
    );
    assert_eq!(px[0], enc(0.5), "50/50 share: linear 0.5 of red");
    assert_eq!(px[1], enc(0.5), "50/50 share: linear 0.5 of green");
    assert_eq!(px[3], 255);
}

#[test]
fn seam_off_priority_150_vs_100_gives_first_image_larger_share() {
    let (images, cameras, editor) = overlap_setup();

    let baseline = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, None, false),
        None,
    );
    let first = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, Some(vec![150, 100]), false),
        None,
    );
    let second = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, Some(vec![100, 150]), false),
        None,
    );

    assert_ne!(
        first.get_pixel(32, 16).0,
        baseline.get_pixel(32, 16).0,
        "priority 150 vs 100 must change the crossfade shares"
    );

    // At the symmetric overlap the weights cancel exactly: share0 = 1.5/2.5 =
    // 0.6 of red and 1/2.5 = 0.4 of green (more of the first image is used).
    let fp = first.get_pixel(32, 16).0;
    assert_eq!(fp[0], enc(0.6), "red share with 150 vs 100 (linear 0.6)");
    assert_eq!(fp[1], enc(0.4), "green share with 150 vs 100 (linear 0.4)");
    // Mirrored priorities swap the shares exactly.
    let sp = second.get_pixel(32, 16).0;
    assert_eq!(sp[0], enc(0.4));
    assert_eq!(sp[1], enc(0.6));

    // Direction check against the baseline at the same pixel (50/50):
    // raising image 0's priority raises its channel, lowers the other's.
    let bp = baseline.get_pixel(32, 16).0;
    assert!(fp[0] > bp[0] && fp[1] < bp[1]);
    assert!(sp[1] > bp[1] && sp[0] < bp[0]);
}

#[test]
fn seam_off_fusion_score_still_multiplies_the_priority_crossfade() {
    let (images, cameras, editor) = overlap_setup();

    // Fusion on: the exposure-fusion score still multiplies the (priority-
    // scaled) crossfade weights, so a priority difference remains visible,
    // and all-neutral priorities stay byte-identical to the legacy fusion
    // render.
    let legacy_fusion = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, None, true),
        None,
    );
    let neutral_fusion = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, Some(vec![100, 100]), true),
        None,
    );
    let neutral_px = *legacy_fusion.get_pixel(32, 16);
    assert_eq!(
        legacy_fusion.into_raw(),
        neutral_fusion.into_raw(),
        "all-neutral priorities must not perturb the fusion render"
    );
    let first_fusion = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, Some(vec![150, 100]), true),
        None,
    );
    // The priority factor survives the fusion weighting at the symmetric
    // overlap pixel: image 0's share rises vs the neutral 50/50 render (the
    // exact byte depends on the constant per-image score ratio; direction
    // and mirror are the pinned contract).
    let fp = first_fusion.get_pixel(32, 16).0;
    assert!(fp[0] > neutral_px[0], "fusion: red share rises with 150");
    assert!(fp[1] < neutral_px[1], "fusion: green share falls with 150");
    let second_fusion = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, Some(vec![100, 150]), true),
        None,
    );
    let sp = second_fusion.get_pixel(32, 16).0;
    assert!(sp[1] > neutral_px[1]);
    assert!(sp[0] < neutral_px[0]);
}

#[test]
fn seam_off_crossfade_differs_from_seam_on_ownership_blend() {
    // The "Find optimum seams" toggle is the real gate: with it on, per-image
    // ownership weights (seam transition) replace the plain crossfade — a
    // different composite even for identical inputs.
    let (images, cameras, editor) = overlap_setup();

    let seam_off = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::Off, Some(vec![150, 100]), false),
        None,
    );
    // An explicit seam label map (vertical split at mid-canvas) so the
    // seam ownership weights — not the degenerate no-map feather fallback —
    // drive the seam-on composite.
    let w = 64u32;
    let h = 32u32;
    let mut labels = vec![u16::MAX; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            labels[(y * w + x) as usize] = u16::from(x >= w / 2);
        }
    }
    let seam_map = SeamMap::LabelMap {
        width: w,
        height: h,
        labels,
    };
    let seam_on = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::On, Some(vec![150, 100]), false),
        Some(&seam_map),
    );
    // Blend Priority is inert while seam finding is on: the seam-on composite
    // does not change when only the priorities differ.
    let seam_on_mirrored = render(
        &images,
        &cameras,
        &editor,
        &params(&editor, SeamEnable::On, Some(vec![100, 150]), false),
        Some(&seam_map),
    );
    for (x, y) in [(32u32, 16u32), (8, 8), (55, 25)] {
        assert_eq!(
            seam_on_mirrored.get_pixel(x, y).0,
            seam_on.get_pixel(x, y).0,
            "Blend Priority must be ignored while seam finding drives ownership (sample {x},{y})"
        );
    }
    assert_ne!(
        seam_off.get_pixel(32, 16).0,
        seam_on.get_pixel(32, 16).0,
        "seam finding on/off must produce different composites"
    );
    // Both composites cover the canvas (opaque center pixel).
    assert_eq!(seam_on.get_pixel(32, 16).0[3], 255);
    assert_eq!(seam_off.get_pixel(32, 16).0[3], 255);
}
