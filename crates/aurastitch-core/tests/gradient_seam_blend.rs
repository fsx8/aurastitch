//! End-to-end coverage for the opt-in gradient-domain seam corrector
//! (`BlendMode::GradientSeam`):
//! the in-memory RGBA8 render path must measurably cancel the composite's
//! seam discontinuity, the RGB16 path must reject the mode, and partial /
//! resume tile subsets must be rejected (the correction is a global solve).

use aurastitch_core::final_render_quality::{
    render_quality_to_output, render_quality_to_output_ordered_tiles_with_cancel,
    render_quality_to_output_rgb16, render_quality_to_output_rgb_f32, BlendMode, MaskBehavior,
    QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_core::{
    panorama::EditorState,
    seam::SeamMap,
    types::{CameraPose, Projection},
};
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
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

/// Two flat images of differing brightness covering the whole canvas
/// (identical poses) plus a HAND-CONSTRUCTED vertical seam map at x=32.
/// The composite is then exactly the hard-cut: image 0's level left of the
/// seam, image 1's brighter level right of it, and the corrector must
/// cancel that step. Constructing the label map keeps the test hermetic —
/// the optimum finder's data term is deliberately geometric (interior
/// support), so synthetic content cannot force a deterministic split.
fn setup() -> (Vec<DynamicImage>, Vec<CameraPose>, EditorState, SeamMap) {
    let w = 64u32;
    let h = 32u32;
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([200, 100, 50, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 130, 70, 255])));
    let images = vec![img0, img1];
    let cameras = vec![cam_yaw(0.0, 50.0), cam_yaw(0.0, 50.0)];
    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: w,
        output_height: h,
        ..Default::default()
    };
    let mut labels = vec![0u16; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if x >= w / 2 {
                labels[(y * w + x) as usize] = 1;
            }
        }
    }
    let seam = SeamMap::LabelMap {
        width: w,
        height: h,
        labels,
    };
    (images, cameras, editor, seam)
}

fn quality_params(editor: &EditorState, blend: BlendMode) -> QualityRenderParams {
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
        seam: SeamEnable::On,
        seam_mode: SeamMode::GraphCut,
        seam_align: false,
        seam_level: false,
        seam_params: Default::default(),
        priorities: Some(vec![0, 0]),
        blend_priorities: None,
        blend,
        multiband_levels: None,
        feather_radius: 0,
        exposure_fusion: false,
        exposure_fusion_sigma: aurastitch_core::blend::score::WELL_EXPOSED_SIGMA,
        exposure_fusion_algorithm: aurastitch_core::blend::score::FusionAlgorithm::Default,
        exposure_fusion_single: false,
        zero_overlap: false,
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

/// Total red transition across the seam's boundary column (sum of
/// |ΔR| over a horizontal run crossing the label boundary): the composite's
/// 8px ownership crossfade spreads the hard step, so the per-pixel max is
/// not the meaningful quantity — the integrated transition is.
fn seam_band_transition(img: &DynamicImage, seam: &SeamMap, w: u32, h: u32) -> f32 {
    // Find the boundary column from the seam map at mid height.
    let y = h / 2;
    let mut xb = None;
    for x in 1..w - 1 {
        let a = seam.label_at(x, y);
        let b = seam.label_at(x + 1, y);
        if a != b && a != u16::MAX && b != u16::MAX {
            xb = Some(x + 1);
            break;
        }
    }
    let Some(xb) = xb else {
        return 0.0;
    };
    let x0 = xb.saturating_sub(10).max(1);
    let x1 = (xb + 10).min(w - 1);
    let mut total = 0.0f32;
    for yy in [y.saturating_sub(2), y, (y + 2).min(h - 1)] {
        for x in x0..x1 {
            let pa = img.get_pixel(x, yy).0;
            let pb = img.get_pixel(x + 1, yy).0;
            // Only opaque pixels: the coverage margin's 0-RGB edge is not a
            // seam quantity.
            if pa[3] == 0 || pb[3] == 0 {
                continue;
            }
            total += (f32::from(pa[0]) - f32::from(pb[0])).abs();
        }
    }
    total
}

#[test]
fn gradient_seam_render_cancels_the_seam_step() {
    let (images, cameras, editor, seam) = setup();

    // Baseline: the same hard-cut composite WITHOUT the corrector.
    let mut base = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &quality_params(&editor, BlendMode::Feather),
        &mut base,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let base_img = DynamicImage::ImageRgba8(base.into_image_rgba8().unwrap());
    let base_transition = seam_band_transition(&base_img, &seam, 64, 32);
    assert!(
        base_transition > 40.0,
        "baseline composite should carry the full brightness transition, got {base_transition}"
    );

    // The gradient-seam mode must measurably cancel it.
    let mut corrected = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &quality_params(&editor, BlendMode::GradientSeam),
        &mut corrected,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let corrected_img = DynamicImage::ImageRgba8(corrected.into_image_rgba8().unwrap());
    let grad_transition = seam_band_transition(&corrected_img, &seam, 64, 32);
    {
        for yy in [14u32, 16, 18] {
            let mut row = String::new();
            for x in 20..44 {
                let p = corrected_img.get_pixel(x, yy).0;
                row.push_str(&format!("{} ", p[0]));
            }
            eprintln!("grad row y={yy}: {}", row);
        }
        for yy in [14u32, 16, 18] {
            let mut row = String::new();
            for x in 20..44 {
                let p = base_img.get_pixel(x, yy).0;
                row.push_str(&format!("{} ", p[0]));
            }
            eprintln!("base row y={yy}: {}", row);
        }
    }
    assert!(
        grad_transition < base_transition * 0.5,
        "gradient correction left transition {grad_transition} vs baseline {base_transition}"
    );
}

#[test]
fn gradient_seam_render_rejects_rgb16_and_partial_tile_sets() {
    let (images, cameras, editor, seam) = setup();
    let params = quality_params(&editor, BlendMode::GradientSeam);

    // RGB16 path: clear rejection.
    let mut out16 = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
    let err = render_quality_to_output_rgb16(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &params,
        &mut out16,
        None,
        Some(&seam),
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("RGBA8"), "unexpected error: {err}");

    // RGB-f32 path (HDR exports): must reject like RGB16. It used to fold
    // GradientSeam to a plain feather composite — an HDR export silently
    // disagreed with the 8-bit path's corrected result.
    let mut outf = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
    let err = render_quality_to_output_rgb_f32(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &params,
        &mut outf,
        None,
        Some(&seam),
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("RGBA8"), "unexpected error: {err}");

    // Partial tile set (resume/ROI semantics): the global solve cannot run.
    let mut out = InMemoryTiledOutput::default();
    let err = render_quality_to_output_ordered_tiles_with_cancel(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &params,
        &mut out,
        None,
        Some(&seam),
        None,
        &[aurastitch_core::final_render_quality::RenderTileId { tx: 0, ty: 0 }],
        None,
        true,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("full in-memory render path"),
        "unexpected error: {err}"
    );
}

/// Owner-miss fallback (pure-ownership sampling holes): a hand-built
/// seam map that names image 0 as the owner over columns its warp cannot
/// sample (beyond its footprint edge and behind its camera plane). Under the
/// pure hard cut those pixels previously rendered BLACK (out-of-bounds
/// sampler) or fully TRANSPARENT (failed projection) because no other image
/// carried weight; the ownership fallback must promote the covering
/// neighbor's valid sample instead — every pixel with any coverage gets real
/// color, deterministically.
#[test]
fn gradient_seam_owner_miss_falls_back_to_covering_neighbor() {
    let w = 64u32;
    let h = 32u32;
    // Spherical canvas: lon(x) = (x/64 - 0.5) * 360deg.
    // cam0 (yaw 0, focal 15) sees |lon| <= atan(31.5/15) ~ 64.5deg -> x <= 43.5;
    // columns 44.. are out of frustum (sx beyond the right edge) and from
    // lon >= 90deg (x >= 48) behind the camera plane entirely.
    // cam1 (yaw 120, focal 12) sees lon in [50.9, 189.1]deg -> x >= 41.
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([200, 100, 50, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 130, 70, 255])));
    let images = vec![img0, img1];
    let cameras = vec![cam_yaw(0.0, 15.0), cam_yaw(120.0, 12.0)];
    let editor = EditorState {
        projection: Projection::Spherical,
        output_width: w,
        output_height: h,
        ..Default::default()
    };
    let mut labels = vec![0u16; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if x >= 52 {
                labels[(y * w + x) as usize] = 1;
            }
        }
    }
    let seam = SeamMap::LabelMap {
        width: w,
        height: h,
        labels,
    };

    let render = || {
        let mut out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &editor,
            &BTreeMap::new(),
            &quality_params(&editor, BlendMode::GradientSeam),
            &mut out,
            None,
            Some(&seam),
            None,
        )
        .unwrap();
        out.into_image_rgba8().unwrap()
    };
    let img = render();
    let img2 = render();
    assert_eq!(
        img.as_raw(),
        img2.as_raw(),
        "owner-miss fallback renders must be deterministic"
    );

    // The miss band x in [44, 52): seam label 0 (owner image 0) whose sample
    // is invalid everywhere there. Before the fallback these pixels rendered
    // black (44..48, out-of-bounds sample) or fully transparent (48..52,
    // failed projection). Every one of them must now carry image 1's color
    // (the only covering neighbor) at full opacity. Rows are restricted to
    // the donor's vertical frustum (cam1 at focal 12 covers |lat| <= 52deg,
    // i.e. y in ~[7, 24]); the pole rows and the canvas fringes are uncovered
    // by BOTH cameras and legitimately stay transparent (12..=19 keeps a
    // safe margin inside the donor's frustum at the band's worst column).
    for y in 12..=19 {
        for x in 44..52 {
            let p = img.get_pixel(x, y).0;
            assert_eq!(p[3], 255, "transparent owner-miss pixel at ({x},{y})");
            assert!(
                p[0].min(p[1].min(p[2])) > 40,
                "black owner-miss pixel at ({x},{y}): {p:?}"
            );
        }
    }
    // The band shows the donor's (image 1's) color: image 1 is the gauge
    // (largest staged area), so its pixels carry zero correction and its
    // flat content passes through the pipeline unchanged.
    let mid = img.get_pixel(48, h / 2).0;
    let donor_ref = img.get_pixel(56, h / 2).0;
    assert_eq!(
        mid[0..3],
        donor_ref[0..3],
        "fallback band must show the donor's flat color: {mid:?} vs {donor_ref:?}"
    );
}

/// `zero_overlap` + `blend = gradient`: zero-overlap folds the composite to
/// the same hard cut the gradient mode needs, so the combination must keep
/// running the correction field. It used to fold GradientSeam away first
/// (Feather/0 with no post-pass), silently reducing the mode to a bare cut.
#[test]
fn gradient_seam_still_corrects_under_zero_overlap() {
    let (images, cameras, editor, seam) = setup();

    let mut base = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &quality_params(&editor, BlendMode::Feather),
        &mut base,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let base_img = DynamicImage::ImageRgba8(base.into_image_rgba8().unwrap());
    let base_transition = seam_band_transition(&base_img, &seam, 64, 32);
    assert!(base_transition > 40.0);

    let mut params = quality_params(&editor, BlendMode::GradientSeam);
    params.zero_overlap = true;
    let mut corrected = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &editor,
        &BTreeMap::new(),
        &params,
        &mut corrected,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let corrected_img = DynamicImage::ImageRgba8(corrected.into_image_rgba8().unwrap());
    let grad_transition = seam_band_transition(&corrected_img, &seam, 64, 32);
    assert!(
        grad_transition < base_transition * 0.5,
        "zero_overlap + gradient left transition {grad_transition} vs baseline {base_transition} \
         (the correction field did not run)"
    );
}
