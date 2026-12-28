//! Alpha oracle: renderer-level
//! pins for the documented PARTIAL-source-alpha GPU warp gap.
//!
//! The kernel-level measurement lives in `aurastitch-gpu`
//! (`gpu_warp_partial_alpha_ramp_tint_confined_to_support`): on a smooth
//! partial-alpha ramp with garbage RGB under the transparent region, the
//! GPU's straight-RGB hardware filter differs from the CPU un-premultiplied
//! reference sampler ONLY within the 1-texel bilinear support of a
//! sub-opaque texel (measured worst-case 0.55 linear at the worst phase;
//! alpha-weighted visible contribution <= 0.003 linear), while fully-opaque
//! supports keep the 1e-3 parity bar and alpha parity holds everywhere.
//!
//! These tests pin the RENDER-level consequences of that measured gap:
//!   1. fully-opaque sources actually USE the GPU warp on eligible cases,
//!      the parity gate runs and stays clean, and the output matches the CPU
//!      render within the established u8 gate (max byte diff <= 1);
//!   2. partial-alpha sources are rejected BEFORE GPU warp: the known
//!      interpolation mismatch must not depend on whether a sparse parity
//!      probe happens to hit an edge. The reason is recorded and CPU output
//!      remains byte-identical to `--gpu off` with no transparent RGB leak;
//!   3. tiled vs untiled CPU output of the same oracle scene is identical
//!      (the warp stage is per-output-pixel, independent of the tile grid).
//!
//! Preview and final share this exact warp surface: both the headless
//! preview scheduler and the final render call
//! `final_render_quality::render_quality_to_output*` (the pipeline crate
//! wraps the same entry point for both profiles), so the kernel-level skirt
//! bound applies to both.

#[cfg(feature = "gpu")]
mod oracle {
    use aurastitch_core::ba_backend::BaBackend;
    use aurastitch_core::color::ColorPolicy;
    use aurastitch_core::final_render_quality::{
        render_quality_to_output, render_quality_to_output_with_diagnostics, BlendMode,
        MaskBehavior, QualityRenderDiagnostics, QualityRenderParams, SeamEnable, SeamMode,
    };
    use aurastitch_core::hdr::ToneMapApplicationMode;
    use aurastitch_core::render::InMemoryTiledOutput;
    use aurastitch_core::types::{CameraPose, Projection};
    use image::{DynamicImage, Rgba, RgbaImage};
    use std::collections::BTreeMap;

    fn cam_yaw_deg(yaw_deg: f64, focal_px: f64) -> CameraPose {
        let yaw = yaw_deg.to_radians();
        let (s, c) = yaw.sin_cos();
        let r = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
        CameraPose {
            rotation: r,
            focal_length_px: focal_px,
            lens: None,
            ca: None,
            translation: None,
        }
    }

    fn params(
        editor: aurastitch_core::panorama::EditorState,
        gpu: bool,
        tile: u32,
    ) -> QualityRenderParams {
        QualityRenderParams {
            render_threads: aurastitch_core::final_render_quality::default_render_threads(),
            ba_backend: BaBackend::Noop,
            editor,
            masks: BTreeMap::new(),
            mask_behavior: MaskBehavior::Transparent,
            tile_size: tile,
            gpu,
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
            color_policy: ColorPolicy::with_strings("linear-srgb", "srgb", "srgb"),
            view_transform: aurastitch_core::color::ViewTransform::None,
            localwarp: None,
            hole_fill: Default::default(),
            vignetting: None,
            viewpoint_plane_axis: "z".to_string(),
            parallax: Default::default(),
            patches: Vec::new(),
            tonemap: None,
            tonemap_mode: ToneMapApplicationMode::Full,
            dither: aurastitch_core::dither::DitherMode::Off,
        }
    }

    fn editor(w: u32, h: u32) -> aurastitch_core::panorama::EditorState {
        aurastitch_core::panorama::EditorState {
            projection: Projection::Spherical,
            output_width: w,
            output_height: h,
            ..Default::default()
        }
    }

    /// Deterministic colored content: horizontal stripes distinguish the two
    /// sources so any cross-image contamination is visible.
    fn opaque_source(w: u32, h: u32, hue: u8) -> DynamicImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let stripe = ((y / 8) % 2) as u8;
                img.put_pixel(
                    x,
                    y,
                    Rgba([hue, (40u8 + stripe * 60), (200u8 - stripe * 80), 255]),
                );
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    /// The alpha-ramp oracle source: content-colored stripes with a smooth
    /// alpha ramp on the right half (opaque plateau -> linear ramp -> 0) and
    /// garbage magenta stored under the alpha-0 region — the realistic
    /// straight-PNG edge case that the CPU un-premultiply neutralizes.
    fn ramp_source(w: u32, h: u32) -> DynamicImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let alpha: u8 = if x < w / 2 {
                    255
                } else if x < w * 3 / 4 {
                    (255u32 * (w * 3 / 4 - x) / (w / 4)) as u8
                } else {
                    0
                };
                let (r, g, b) = if alpha == 0 {
                    (255u8, 0u8, 255u8) // garbage magenta under transparency
                } else {
                    (40u8, 180u8, 60u8)
                };
                img.put_pixel(x, y, Rgba([r, g, b, alpha]));
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    /// The hostile partial-alpha oracle: 2-texel alternating opaque /
    /// transparent columns (garbage magenta under alpha 0). Every bilinear
    /// support straddles an alpha-0 texel, so EVERY sampled source position
    /// is a tinted skirt pixel — the GPU straight-RGB filter diverges from
    /// the CPU un-premultiplied reference everywhere on this source, which
    /// makes the warp parity gate trip deterministically and pins the
    /// deliberate CPU-fallback telemetry with real execution.
    fn striped_alpha_source(w: u32, h: u32) -> DynamicImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let alpha: u8 = if x % 2 == 0 { 255 } else { 0 };
                let (r, g, b) = if alpha == 0 {
                    (255u8, 0u8, 255u8)
                } else {
                    (40u8, 180u8, 60u8)
                };
                img.put_pixel(x, y, Rgba([r, g, b, alpha]));
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    fn byte_diff_stats(a: &[u8], b: &[u8]) -> (u8, f64) {
        let mut max = 0u8;
        let mut sum = 0u64;
        let mut n = 0u64;
        for (x, y) in a.iter().zip(b.iter()) {
            let d = x.abs_diff(*y);
            max = max.max(d);
            sum += d as u64;
            n += 1;
        }
        let mean = if n == 0 { 0.0 } else { sum as f64 / n as f64 };
        (max, mean)
    }

    fn render(
        images: &[DynamicImage],
        cameras: &[CameraPose],
        p: &QualityRenderParams,
        diag: Option<&mut QualityRenderDiagnostics>,
    ) -> RgbaImage {
        let mut out = InMemoryTiledOutput::default();
        match diag {
            Some(d) => {
                render_quality_to_output_with_diagnostics(
                    images, cameras, &p.editor, &p.masks, p, &mut out, None, None, None, d, None,
                )
                .unwrap();
            }
            None => {
                render_quality_to_output(
                    images, cameras, &p.editor, &p.masks, p, &mut out, None, None, None,
                )
                .unwrap();
            }
        }
        out.into_image_rgba8().unwrap()
    }

    fn cpu_params(p: &QualityRenderParams) -> QualityRenderParams {
        let mut c = p.clone();
        c.gpu = false;
        c
    }

    /// (1) Fully-opaque sources: the GPU warp is actually used on this
    /// eligible case, the parity gate runs and stays clean, and the output
    /// matches the CPU render within the established u8 gate.
    #[test]
    fn gpu_warp_used_and_parity_clean_on_fully_opaque_oracle() {
        let (sw, sh) = (256u32, 256u32);
        let images = vec![opaque_source(sw, sh, 200), opaque_source(sw, sh, 60)];
        let cameras = vec![cam_yaw_deg(-8.0, 45.0), cam_yaw_deg(8.0, 45.0)];
        // Single work tile: the parity probe's 16 points cover the whole
        // canvas, so the clean-parity assertion is non-vacuous (points land
        // on covered pixels and compare real samples).
        let p = params(editor(48, 24), true, 64);

        let mut diag = QualityRenderDiagnostics::default();
        let gpu_img = render(&images, &cameras, &p, Some(&mut diag));
        let warp = diag
            .gpu_warp
            .as_ref()
            .expect("gpu_warp diagnostics must be recorded when gpu=prefer");
        assert!(
            warp.requested && warp.supported && warp.enabled,
            "gpu warp stage not even eligible: {warp:?}"
        );
        eprintln!(
            "opaque oracle path: used={} fallback={:?} parity={:?}",
            warp.used,
            warp.fallback_reason,
            warp.parity
                .as_ref()
                .map(|q| (q.checked, q.tripped, q.max_abs))
        );
        assert!(
            warp.used,
            "GPU warp must actually run on fully-opaque sources; fallback={:?}",
            warp.fallback_reason
        );
        assert_eq!(
            warp.fallback_reason, None,
            "no fallback may be recorded on the opaque oracle"
        );
        let parity = warp
            .parity
            .as_ref()
            .expect("parity gate must run (on by default)");
        assert!(parity.checked, "parity gate must have been checked");
        assert!(
            !parity.tripped,
            "parity gate must stay clean on opaque sources: {parity:?}"
        );
        assert!(parity.samples > 0, "parity probe must sample real points");
        assert!(
            parity.max_abs <= parity.tolerance_max_abs,
            "parity max_abs {}: {parity:?}",
            parity.max_abs
        );

        let cpu_img = render(&images, &cameras, &cpu_params(&p), None);
        let (max_diff, mean_diff) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());
        assert!(
            max_diff <= 1,
            "opaque oracle GPU/CPU byte drift {max_diff} (mean {mean_diff})"
        );
        // Anti-vacuous: the oracle scene must actually produce content (the
        // two cameras overlap the canvas), not an empty render that would
        // make every assertion above trivially pass.
        let total = gpu_img.pixels().count();
        let opaque = gpu_img.pixels().filter(|p| p.0[3] > 0).count();

        assert!(
            opaque > total / 4,
            "oracle render too empty: {opaque}/{total}"
        );
    }

    /// Partial alpha deliberately takes CPU warp before sampling. Neither
    /// probe placement nor tile ordering may admit a mismatching GPU tile.
    #[test]
    fn partial_alpha_ramp_falls_back_deliberately_with_correct_output() {
        let (sw, sh) = (256u32, 256u32);
        let images = vec![ramp_source(sw, sh), opaque_source(sw, sh, 60)];
        let cameras = vec![cam_yaw_deg(-8.0, 45.0), cam_yaw_deg(8.0, 45.0)];
        let p = params(editor(384, 192), true, 64);

        let mut diag = QualityRenderDiagnostics::default();
        let gpu_img = render(&images, &cameras, &p, Some(&mut diag));
        let warp = diag
            .gpu_warp
            .as_ref()
            .expect("gpu_warp diagnostics must be recorded when gpu=prefer");

        let cpu_img = render(&images, &cameras, &cpu_params(&p), None);
        let (max_diff, _) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());

        eprintln!(
            "ramp oracle path: used={} fallback={:?} parity={:?} byte_diff={max_diff}",
            warp.used,
            warp.fallback_reason,
            warp.parity
                .as_ref()
                .map(|p| (p.checked, p.tripped, p.max_abs))
        );
        assert!(!warp.used, "non-opaque sources must use CPU warp");
        assert!(
            warp.parity.is_none(),
            "preflight rejection precedes GPU sampling"
        );
        assert!(
            warp.fallback_reason
                .as_deref()
                .is_some_and(|r| r.contains("source alpha")),
            "fallback must identify the unsupported source coverage: {warp:?}"
        );
        assert_eq!(max_diff, 0, "CPU fallback must match --gpu off exactly");

        // Correctness either way: the alpha-0 garbage region must contribute
        // NOTHING (exact on CPU and GPU): count pixels
        // dominated by the garbage magenta.
        let magenta = cpu_img
            .pixels()
            .filter(|p| p.0[0] > 200 && p.0[2] > 200 && p.0[1] < 60)
            .count();
        assert_eq!(magenta, 0, "garbage magenta contaminated the CPU render");
        let magenta_gpu = gpu_img
            .pixels()
            .filter(|p| p.0[0] > 200 && p.0[2] > 200 && p.0[1] < 60)
            .count();
        assert_eq!(
            magenta_gpu, 0,
            "garbage magenta contaminated the GPU render"
        );
    }

    /// The hostile striped fixture follows the same preflight fallback,
    /// preserving the full pixel and no-garbage assertions below.
    #[test]
    fn hostile_partial_alpha_is_rejected_before_gpu_warp() {
        let (sw, sh) = (256u32, 256u32);
        let images = vec![striped_alpha_source(sw, sh), opaque_source(sw, sh, 60)];
        let cameras = vec![cam_yaw_deg(-8.0, 45.0), cam_yaw_deg(8.0, 45.0)];
        // Single work tile (48x24 canvas inside a 64-px tile): the parity
        // probe's 16 points cover the WHOLE canvas, so points landing on the
        // striped source's projection are guaranteed tinted skirt pixels —
        // the multi-tile geometry's first tile sits at the empty left edge
        // of the 360-degree canvas where the probe compares nothing.
        let p = params(editor(48, 24), true, 64);

        let mut diag = QualityRenderDiagnostics::default();
        let gpu_img = render(&images, &cameras, &p, Some(&mut diag));
        let warp = diag
            .gpu_warp
            .as_ref()
            .expect("gpu_warp diagnostics must be recorded when gpu=prefer");
        eprintln!(
            "hostile ramp path: used={} fallback={:?} parity={:?}",
            warp.used,
            warp.fallback_reason,
            warp.parity
                .as_ref()
                .map(|q| (q.checked, q.tripped, q.max_abs))
        );

        assert!(!warp.used, "non-opaque sources must use CPU warp");
        assert!(
            warp.parity.is_none(),
            "preflight rejection precedes GPU sampling"
        );
        assert!(
            warp.fallback_reason
                .as_deref()
                .is_some_and(|r| r.contains("source alpha")),
            "fallback must identify the unsupported source coverage: {warp:?}"
        );

        // No GPU warp tile may leak into the composite.
        let cpu_img = render(&images, &cameras, &cpu_params(&p), None);
        let (max_diff, _) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());
        assert_eq!(
            max_diff, 0,
            "after source-alpha fallback the render must be byte-identical to --gpu off"
        );
        let magenta = gpu_img
            .pixels()
            .filter(|q| q.0[0] > 200 && q.0[2] > 200 && q.0[1] < 60)
            .count();
        assert_eq!(magenta, 0, "garbage magenta contaminated the render");
    }

    #[test]
    fn coarse_seam_coverage_survives_tiles_and_gpu() {
        use aurastitch_core::seam::{
            optimum::OptimumSeamFinder, SeamContext, SeamFinder, SeamParams,
        };
        let images = vec![ramp_source(256, 256), opaque_source(256, 256, 60)];
        let cameras = vec![cam_yaw_deg(-8.0, 45.0), cam_yaw_deg(8.0, 45.0)];
        let mut p = params(editor(128, 64), false, 32);
        p.seam = SeamEnable::On;
        p.seam_mode = SeamMode::GraphCut;
        p.seam_params = SeamParams {
            precision_log2: -3,
            levels: 1,
            ..Default::default()
        };
        let ctx = SeamContext {
            images: &images,
            cameras: &cameras,
            editor: &p.editor,
            viewpoint_plane_axis: "z",
            parallax: None,
            masks: &p.masks,
            gains: &[],
            priorities: None,
            seam_params: Some(p.seam_params),
            localwarp: None,
            deghost: None,
            input_decode: p.color_policy.input_decode,
            constraints: None,
        };
        let seam = OptimumSeamFinder.compute_seam(&ctx).unwrap();
        let mut repaired_pixels = 0;
        for y in 0..64 {
            for x in 0..128 {
                if seam.label_at(x, y) != seam.label_at((x / 8) * 8, (y / 8) * 8) {
                    repaired_pixels += 1;
                }
            }
        }
        assert!(
            repaired_pixels > 0,
            "fixture must exercise full-resolution repair"
        );
        let render_with = |params: &QualityRenderParams,
                           seam_map: Option<&aurastitch_core::seam::SeamMap>,
                           diag: Option<&mut QualityRenderDiagnostics>| {
            let mut out = InMemoryTiledOutput::default();
            match diag {
                Some(d) => render_quality_to_output_with_diagnostics(
                    &images,
                    &cameras,
                    &params.editor,
                    &params.masks,
                    params,
                    &mut out,
                    None,
                    seam_map,
                    None,
                    d,
                    None,
                )
                .unwrap(),
                None => render_quality_to_output(
                    &images,
                    &cameras,
                    &params.editor,
                    &params.masks,
                    params,
                    &mut out,
                    None,
                    seam_map,
                    None,
                )
                .unwrap(),
            }
            out.into_image_rgba8().unwrap()
        };
        let mut reference_params = p.clone();
        reference_params.seam = SeamEnable::Off;
        let reference = render_with(&reference_params, None, None);
        let small = render_with(&p, Some(&seam), None);
        let mut large_params = p.clone();
        large_params.tile_size = 4096;
        let large = render_with(&large_params, Some(&seam), None);
        assert_eq!(small, large, "coarse seam output must be tile independent");
        let covered = reference.pixels().filter(|pixel| pixel.0[3] > 0).count();
        assert!(covered > 1000);
        let holes = reference
            .pixels()
            .zip(small.pixels())
            .filter(|(r, a)| r.0[3] > 0 && a.0[3] == 0)
            .count();
        assert_eq!(holes, 0, "eligible reference pixels lost coverage");
        let mut gpu_params = p.clone();
        gpu_params.gpu = true;
        let mut diag = QualityRenderDiagnostics::default();
        let gpu = render_with(&gpu_params, Some(&seam), Some(&mut diag));
        let gpu_holes = reference
            .pixels()
            .zip(gpu.pixels())
            .filter(|(r, a)| r.0[3] > 0 && a.0[3] == 0)
            .count();
        assert_eq!(
            gpu_holes, 0,
            "GPU-prefer lost eligible coverage; diagnostics: {:?}",
            diag.gpu_warp
        );
        eprintln!("GPU warp: {:?}", diag.gpu_warp);
        let mut masked = p.clone();
        // A narrow diagonal exclusion cuts across coarse cells. Green is
        // also set to verify that exclusion takes precedence.
        let mut mask = aurastitch_core::render::MaskImage::new_empty(256, 256);
        for y in 0..256usize {
            for x in 0..256usize {
                if x.abs_diff(80 + y / 4) < 3 {
                    let i = (y * 256 + x) * 3;
                    mask.values[i] = 255;
                    mask.values[i + 1] = 255;
                }
            }
        }
        masked.masks.insert(0, mask);
        let masked_ctx = SeamContext {
            masks: &masked.masks,
            ..ctx.clone()
        };
        let masked_seam = OptimumSeamFinder.compute_seam(&masked_ctx).unwrap();
        let mut masked_reference_params = masked.clone();
        masked_reference_params.seam = SeamEnable::Off;
        let masked_reference = render_with(&masked_reference_params, None, None);
        let masked_result = render_with(&masked, Some(&masked_seam), None);
        let holes = masked_reference
            .pixels()
            .zip(masked_result.pixels())
            .filter(|(r, a)| r.0[3] > 0 && a.0[3] == 0)
            .count();
        assert_eq!(holes, 0, "masked donor boundary lost coverage");

        // Wide outputs use separate render loops. Compare to their own
        // seam-off reference, using bright inputs so zero means no coverage.
        let images16: Vec<_> = images
            .iter()
            .map(|im| DynamicImage::ImageRgba16(im.to_rgba16()))
            .collect();
        let wide_ctx = SeamContext {
            images: &images16,
            ..ctx.clone()
        };
        let seam16 = OptimumSeamFinder.compute_seam(&wide_ctx).unwrap();
        let render16 = |params: &QualityRenderParams,
                        seam_map: Option<&aurastitch_core::seam::SeamMap>| {
            let mut out = aurastitch_core::render::InMemoryTiledOutputRgb16::default();
            aurastitch_core::final_render_quality::render_quality_to_output_rgb16(
                &images16,
                &cameras,
                &params.editor,
                &params.masks,
                params,
                &mut out,
                None,
                seam_map,
                None,
            )
            .unwrap();
            out.into_rgb16().unwrap().2
        };
        let ref16 = render16(&reference_params, None);
        let out16 = render16(&p, Some(&seam16));
        assert_eq!(
            ref16
                .as_chunks::<3>()
                .0
                .iter()
                .zip(out16.as_chunks::<3>().0.iter())
                .filter(|(r, a)| r.iter().any(|&v| v > 0) && a.iter().all(|&v| v == 0))
                .count(),
            0,
            "RGB16 seam render lost coverage"
        );
        let images_f32: Vec<_> = images
            .iter()
            .map(|im| {
                let mut buf = im.to_rgba32f();
                for pixel in buf.pixels_mut() {
                    for c in &mut pixel.0[..3] {
                        *c *= 2.0;
                    }
                }
                DynamicImage::ImageRgba32F(buf)
            })
            .collect();
        let float_ctx = SeamContext {
            images: &images_f32,
            ..ctx.clone()
        };
        let seam_f32 = OptimumSeamFinder.compute_seam(&float_ctx).unwrap();
        let render_f32 =
            |params: &QualityRenderParams, seam_map: Option<&aurastitch_core::seam::SeamMap>| {
                let mut out = aurastitch_core::render::InMemoryTiledOutputRgbF32::default();
                aurastitch_core::final_render_quality::render_quality_to_output_rgb_f32(
                    &images_f32,
                    &cameras,
                    &params.editor,
                    &params.masks,
                    params,
                    &mut out,
                    None,
                    seam_map,
                    None,
                )
                .unwrap();
                out.into_rgb_f32().unwrap().2
            };
        let ref_f32 = render_f32(&reference_params, None);
        let out_f32 = render_f32(&p, Some(&seam_f32));
        assert_eq!(
            ref_f32
                .as_chunks::<3>()
                .0
                .iter()
                .zip(out_f32.as_chunks::<3>().0.iter())
                .filter(|(r, a)| r.iter().any(|&v| v > 0.0) && a.iter().all(|&v| v == 0.0))
                .count(),
            0,
            "float seam render lost coverage"
        );
    }

    /// (3) Tiled vs untiled: the warp stage samples per output pixel, so the
    /// CPU render must be independent of the work-tile grid (byte-identical
    /// at any tile size for the feather blend, whose weights are also
    /// per-pixel).
    #[test]
    fn partial_alpha_ramp_cpu_render_is_tile_size_independent() {
        let (sw, sh) = (256u32, 256u32);
        let images = vec![ramp_source(sw, sh), opaque_source(sw, sh, 60)];
        let cameras = vec![cam_yaw_deg(-8.0, 45.0), cam_yaw_deg(8.0, 45.0)];

        let mut small = params(editor(384, 192), false, 32);
        let mut large = params(editor(384, 192), false, 4096);
        // Feather radius 0: no cross-tile softening spread; the blend is
        // per-pixel so any tile-size dependence is a warp-stage defect.
        small.feather_radius = 0;
        large.feather_radius = 0;

        let a = render(&images, &cameras, &small, None);
        let b = render(&images, &cameras, &large, None);
        let (max_diff, _) = byte_diff_stats(a.as_raw(), b.as_raw());
        assert_eq!(
            max_diff, 0,
            "tile-size dependence in the CPU render of the alpha-ramp oracle"
        );
    }
}
