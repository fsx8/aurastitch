#[cfg(feature = "gpu")]
use aurastitch_core::final_render_quality::render_quality_to_output_rgb16;
use aurastitch_core::final_render_quality::{
    render_quality_to_output, render_quality_to_output_with_diagnostics, BlendMode, MaskBehavior,
    QualityRenderDiagnostics, QualityRenderParams, SeamEnable, SeamMode,
};
use aurastitch_core::render::InMemoryTiledOutput;
use aurastitch_core::types::{CameraPose, Projection};
use image::{DynamicImage, Rgba, RgbaImage};
use std::collections::BTreeMap;
#[cfg(feature = "gpu")]
use std::path::PathBuf;

#[cfg(feature = "gpu")]
use aurastitch_core::patch::{Patch, PatchSource};

#[cfg(feature = "gpu")]
use aurastitch_core::render::InMemoryTiledOutputRgb16;

#[cfg(feature = "gpu")]
use aurastitch_core::seam::SeamMap;

fn cam_yaw_deg(yaw_deg: f64, focal_px: f64) -> CameraPose {
    let yaw = yaw_deg.to_radians();
    let (s, c) = yaw.sin_cos();
    // Rotation about Y axis.
    let r = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
    CameraPose {
        rotation: r,
        focal_length_px: focal_px,
        lens: None,
        ca: None,
        translation: None,
    }
}

#[cfg(feature = "gpu")]
fn seam_half_split(w: u32, h: u32) -> SeamMap {
    let mut labels = vec![0u16; (w as usize) * (h as usize)];
    for y in 0..h {
        for x in 0..w {
            let i = (y as usize) * (w as usize) + (x as usize);
            labels[i] = if x < w / 2 { 0 } else { 1 };
        }
    }
    SeamMap::LabelMap {
        width: w,
        height: h,
        labels,
    }
}

#[cfg(feature = "gpu")]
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

#[cfg(feature = "gpu")]
fn abs_diff_rgba8(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len());
    for i in 0..a.len() {
        let d = a[i].abs_diff(b[i]);
        out.push(d);
    }
    // Make alpha opaque for visualization.
    for i in (3..out.len()).step_by(4) {
        out[i] = 255;
    }
    out
}

#[cfg(feature = "gpu")]
fn artifacts_dir(test_name: &str) -> std::io::Result<PathBuf> {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join("gpu_parity")
        .join(test_name)
        .join(format!("pid{}", std::process::id()));
    std::fs::create_dir_all(&base)?;
    Ok(base)
}

#[cfg(not(feature = "gpu"))]
#[test]
fn gpu_flag_falls_back_safely_without_feature() {
    let w = 64;
    let h = 32;
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 0, 0, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([0, 255, 0, 255])));
    let images = vec![img0, img1];
    let cameras = vec![cam_yaw_deg(-5.0, 50.0), cam_yaw_deg(5.0, 50.0)];

    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: 96,
        output_height: 48,
        ..Default::default()
    };

    let params_gpu_requested = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 32,
        gpu: true,
        gpu_device_id: None,
        vram_cap_bytes: Some(1),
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
        &params_gpu_requested.editor,
        &params_gpu_requested.masks,
        &params_gpu_requested,
        &mut out,
        None,
        None,
        None,
    )
    .unwrap();
}

#[cfg(not(feature = "gpu"))]
#[test]
fn gpu_warp_is_marked_unsupported_when_projection_settings_are_active() {
    let w = 32;
    let h = 16;
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 0, 0, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([0, 255, 0, 255])));
    let images = vec![img0, img1];
    let cameras = vec![cam_yaw_deg(-5.0, 50.0), cam_yaw_deg(5.0, 50.0)];

    let mut editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: 48,
        output_height: 24,
        ..Default::default()
    };
    editor.projection_settings.equirectangular_compression = 0.5;

    let params_gpu_requested = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 16,
        gpu: true,
        gpu_device_id: None,
        vram_cap_bytes: Some(1),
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
    let mut diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        &images,
        &cameras,
        &params_gpu_requested.editor,
        &params_gpu_requested.masks,
        &params_gpu_requested,
        &mut out,
        None,
        None,
        None,
        &mut diag,
        None,
    )
    .unwrap();

    let gpu = diag.gpu_warp.expect("expected gpu_warp diagnostics");
    assert!(gpu.requested);
    assert!(!gpu.supported);
    let reason = gpu.fallback_reason.unwrap_or_default();
    assert!(
        reason.contains("editor view/crop active"),
        "unexpected fallback_reason: {reason}"
    );
}

/// The tile-worker pool must report CPU-blended tiles in the GPU-blend
/// diagnostics exactly as the sequential loop does. The pool only engages
/// when NO GPU stage is active, so this is reachable precisely when the GPU
/// blend was requested but refused while every other stage fell back too —
/// the all-CPU fallback the product promises. Before the fix the pool
/// passed no GPU bundle, so `tiles_cpu` stayed 0 with several workers while
/// the same render reported N with one worker (and lost the evidence that a
/// refused blend's tiles really went to the CPU).
///
/// Deterministic without an adapter: the GPU warp requires a spherical
/// projection, so a RECTILINEAR output makes it unsupported by
/// configuration alone — it never tries to open a device — and the feather
/// blend is a refused arm, so no GPU stage can activate on any machine;
/// `render_threads: 2` then selects the pool.
#[cfg(feature = "gpu")]
#[test]
fn gpu_blend_tiles_cpu_is_reported_by_the_tile_pool() {
    let w = 64;
    let h = 32;
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([255, 0, 0, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba([0, 255, 0, 255])));
    let images = vec![img0, img1];
    let cameras = vec![cam_yaw_deg(-5.0, 50.0), cam_yaw_deg(5.0, 50.0)];

    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Rectilinear,
        output_width: 96,
        output_height: 48,
        rectilinear_hfov_deg: Some(90.0),
        ..Default::default()
    };

    let params = QualityRenderParams {
        render_threads: 2,
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor,
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        // Several tiles, so the pool genuinely dispatches to its workers.
        tile_size: 32,
        gpu: true,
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
        // Hole fill OFF, no tonemap, and Floyd-Steinberg dither: with the
        // warp refused (rectilinear) and the blend refused (feather), this
        // leaves NO GPU pixel stage either — fill, tonemap, dither and the
        // fused encode are all ineligible — so nothing can keep the render on
        // the sequential loop.
        hole_fill: aurastitch_core::fill::HoleFillParams {
            mode: aurastitch_core::fill::HoleFillMode::Off,
            ..Default::default()
        },
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::FloydSteinberg,
    };

    let render = |threads: usize| -> (QualityRenderDiagnostics, Vec<u8>) {
        let mut p = params.clone();
        p.render_threads = threads;
        let mut out = InMemoryTiledOutput::default();
        let mut diag = QualityRenderDiagnostics::default();
        render_quality_to_output_with_diagnostics(
            &images, &cameras, &p.editor, &p.masks, &p, &mut out, None, None, None, &mut diag, None,
        )
        .unwrap();
        let img = out.into_image_rgba8().unwrap();
        (diag, img.into_raw())
    };

    let (seq_diag, seq_pixels) = render(1);
    let (pool_diag, pool_pixels) = render(2);

    // The fixture must really reach the all-CPU fallback on any machine.
    let blend = seq_diag
        .gpu_blend
        .as_ref()
        .expect("gpu_blend diagnostics must be recorded when gpu is requested");
    assert!(blend.requested && !blend.supported && !blend.used);
    assert_eq!(blend.tiles_gpu, 0, "no GPU blend stage may be active");
    let warp = seq_diag
        .gpu_warp
        .as_ref()
        .expect("gpu_warp diagnostics must be recorded when gpu is requested");
    assert!(
        warp.requested && !warp.supported && !warp.used && !warp.enabled,
        "the rectilinear projection must make the warp UNSUPPORTED by config \
         (no GPU stage may exist), on every machine"
    );
    assert!(
        blend.tiles_cpu > 0,
        "the sequential loop counts its CPU tiles"
    );

    // The pool reports the same telemetry and produces the same bytes.
    let pool_blend = pool_diag
        .gpu_blend
        .as_ref()
        .expect("gpu_blend diagnostics must be recorded when gpu is requested");
    assert_eq!(
        pool_blend.tiles_cpu, blend.tiles_cpu,
        "the tile pool must report CPU-blended tiles exactly like the sequential loop"
    );
    assert_eq!(pool_blend.tiles_gpu, 0);
    assert_eq!(pool_pixels, seq_pixels, "tile pool must be byte-identical");
}

#[cfg(feature = "gpu")]
fn has_wgpu_adapter() -> bool {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        // wgpu/egl logs an error if XDG_RUNTIME_DIR is missing; /tmp is fine for tests.
        std::env::set_var("XDG_RUNTIME_DIR", "/tmp");
    }
    let res = pollster::block_on(aurastitch_gpu::wgpu_device::request_device(None));
    res.is_ok()
}

#[cfg(feature = "gpu")]
fn cam_fisheye_yaw_deg(yaw_deg: f64, img_w: u32, img_h: u32) -> CameraPose {
    // Equidistant-fisheye input lens (ADR-0022): 180° circular, principal
    // point centered, plus a non-zero angle-domain radtan polynomial so the
    // GPU kernel's fisheye branch (composition included) is exercised
    // end-to-end against the CPU f64 reference.
    let mut lens = aurastitch_core::lens::LensParams::from_fisheye_circle(
        img_w,
        img_h,
        aurastitch_core::lens::FisheyeCircleParams {
            format: aurastitch_core::lens::FisheyeFormat::Circular,
            fov_deg: 180.0,
            fisheye_factor: 0.0,
        },
    );
    lens.k1 = -0.08;
    lens.k2 = 0.02;
    lens.p1 = 0.001;
    lens.p2 = -0.001;
    let yaw = yaw_deg.to_radians();
    let (s, c) = yaw.sin_cos();
    // Rotation about Y axis.
    let r = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
    CameraPose {
        rotation: r,
        focal_length_px: lens.fx,
        lens: Some(lens),
        ca: None,
        translation: None,
    }
}

#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_matches_cpu_with_seam_blend_and_patches() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu parity test: no wgpu adapter available");
        return;
    }

    let iw = 96;
    let ih = 64;
    let ow = 128;
    let oh = 64;

    // Two inputs with different patterns so warping is exercised. Gradients
    // do not wrap mod 256: since the center-sampling convention fix
    // (ADR-0026 residual removed 2026-10-13) GPU and CPU sample the SAME
    // position, so a wrap discontinuity would no longer amplify the old
    // ≤½-texel offset — but the non-wrapping patterns also keep the ±1
    // byte bar below independent of discontinuity-straddling encode flips.
    // The achieved bar is ±1: kernel-level parity is ≤2.6e-4 in linear
    // (hardware bilinear weight quantization + f32 trig), and the adapter's
    // hardware sRGB texture decode is itself an approximation (measured
    // ~2.5e-3 relative at 32/255 on Metal), which after the u8 re-encode
    // shows up as at most a ±1 boundary flip. (The rgb16 gate below is
    // byte-exact: its `linear` decode path uses Rgba8Unorm, whose hardware
    // decode is exact.)
    let mut a = RgbaImage::new(iw, ih);
    let mut b = RgbaImage::new(iw, ih);
    for y in 0..ih {
        for x in 0..iw {
            a.put_pixel(
                x,
                y,
                Rgba([
                    (x as u8).wrapping_mul(2),
                    (y as u8).wrapping_mul(2),
                    10,
                    255,
                ]),
            );
            b.put_pixel(
                x,
                y,
                Rgba([
                    20,
                    30 + (x as u8).wrapping_mul(2),
                    40 + (y as u8).wrapping_mul(2),
                    255,
                ]),
            );
        }
    }
    let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
    let cameras = vec![cam_yaw_deg(-8.0, 70.0), cam_yaw_deg(8.0, 70.0)];

    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: ow,
        output_height: oh,
        ..Default::default()
    };

    let seam = seam_half_split(ow, oh);

    let patch = Patch {
        id: "p1".to_string(),
        name: "patch".to_string(),
        enabled: true,
        region: aurastitch_core::panorama::CropRect {
            x: ow / 3,
            y: oh / 4,
            width: ow / 4,
            height: oh / 3,
        },
        mask: None,
        source: PatchSource::Image {
            image_id: 1,
            viewpoint_correction: false,
        },
        opacity: 0.85,
        feather: 3.0,
        priority: 0,
    };

    let base = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 64,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_params: Default::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(2),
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
        patches: vec![patch],
        tonemap: None,
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::Off,
    };

    let mut cpu_out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &base.editor,
        &base.masks,
        &base,
        &mut cpu_out,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let cpu_img = cpu_out.into_image_rgba8().unwrap();

    // Force a small-ish VRAM cap to exercise GPU sub-tiling.
    let mut gpu_params = base.clone();
    gpu_params.gpu = true;
    // The GPU blend runs only in a single-worker render (a wider tile pool
    // blends on the CPU, which outruns the serialized device).
    gpu_params.render_threads = 1;
    gpu_params.vram_cap_bytes = Some(17 * 1024 * 1024 + 120 * 1024);
    let mut gpu_out = InMemoryTiledOutput::default();
    let mut gpu_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        &images,
        &cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out,
        None,
        Some(&seam),
        None,
        &mut gpu_diag,
        None,
    )
    .unwrap();
    let gpu_img = gpu_out.into_image_rgba8().unwrap();

    // Anti-vacuous gate for the GPU multiband blend stage (ADR-0027
    // telemetry contract): the blend stage must actually have run on the
    // GPU for every tile (not silently fallen back), with the u8 path and
    // multiband mode this fixture selects.
    let blend = gpu_diag
        .gpu_blend
        .as_ref()
        .expect("gpu_blend diagnostics must be recorded when gpu=prefer");
    assert!(
        blend.requested && blend.supported && blend.enabled && blend.used,
        "gpu blend stage did not run: requested={} supported={} enabled={} used={} fallback={:?}",
        blend.requested,
        blend.supported,
        blend.enabled,
        blend.used,
        blend.fallback_reason
    );
    assert!(
        blend.fallback_reason.is_none(),
        "gpu blend fell back: {:?}",
        blend.fallback_reason
    );
    assert!(
        blend.tiles_gpu > 0 && blend.tiles_cpu == 0,
        "expected all tiles on GPU: tiles_gpu={} tiles_cpu={}",
        blend.tiles_gpu,
        blend.tiles_cpu
    );
    assert_eq!(blend.multiband_levels, Some(2));

    // Run-to-run determinism of the GPU path (warp + blend), byte-identical.
    let mut gpu_out_2 = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out_2,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let gpu_img_2 = gpu_out_2.into_image_rgba8().unwrap();
    assert_eq!(
        gpu_img.as_raw(),
        gpu_img_2.as_raw(),
        "GPU render is not run-to-run deterministic"
    );

    assert_eq!(cpu_img.dimensions(), gpu_img.dimensions());

    let (max, mean) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());

    let keep_artifacts = std::env::var("AURASTITCH_GPU_PARITY_ARTIFACTS")
        .ok()
        .is_some_and(|v| v != "0" && v != "off");
    if keep_artifacts || max > 1 {
        let dir =
            artifacts_dir("gpu_quality_render_matches_cpu_with_seam_blend_and_patches").unwrap();
        let (w, h) = cpu_img.dimensions();
        let cpu_png = dir.join("cpu.png");
        let gpu_png = dir.join("gpu.png");
        let diff_png = dir.join("diff_abs.png");
        let report_json = dir.join("report.json");
        aurastitch_core::export::formats::png::write_rgba8_png(&cpu_png, w, h, cpu_img.as_raw())
            .unwrap();
        aurastitch_core::export::formats::png::write_rgba8_png(&gpu_png, w, h, gpu_img.as_raw())
            .unwrap();
        let diff = abs_diff_rgba8(cpu_img.as_raw(), gpu_img.as_raw());
        aurastitch_core::export::formats::png::write_rgba8_png(&diff_png, w, h, &diff).unwrap();
        let report = serde_json::json!({
            "max_abs_byte": max,
            "mean_abs_byte": mean,
            "cpu_png": cpu_png,
            "gpu_png": gpu_png,
            "diff_png": diff_png,
        });
        std::fs::write(report_json, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }

    // Byte bar (center-sampling convention matched, 2026-10-13): ±1.
    // Kernel-level linear parity is ≤2.6e-4 (hardware bilinear weight
    // quantization + f32 trig); this fixture's `srgb` input decode hits the
    // adapter's approximate hardware sRGB texture decode, which after the
    // u8 re-encode flips at most one encode boundary → ±1 byte. (The rgb16
    // gate is exact: `linear` decode → Rgba8Unorm hardware decode is exact.)
    assert!(max <= 1, "max byte diff {max} > 1 (mean_abs_byte={mean})");

    // Export smoke checks (formats exercised by the CLI).
    let dir =
        artifacts_dir("gpu_quality_render_matches_cpu_with_seam_blend_and_patches_export").unwrap();
    let png_cpu = dir.join("cpu.png");
    let png_gpu = dir.join("gpu.png");
    aurastitch_core::export::formats::png::write_rgba8_png(&png_cpu, ow, oh, cpu_img.as_raw())
        .unwrap();
    aurastitch_core::export::formats::png::write_rgba8_png(&png_gpu, ow, oh, gpu_img.as_raw())
        .unwrap();

    let cpu_png = image::open(&png_cpu).unwrap().to_rgba8().into_raw();
    let gpu_png = image::open(&png_gpu).unwrap().to_rgba8().into_raw();
    let (max_png, mean_png) = byte_diff_stats(&cpu_png, &gpu_png);
    if keep_artifacts || max_png > 1 {
        let diff = abs_diff_rgba8(&cpu_png, &gpu_png);
        let diff_png = dir.join("diff_abs.png");
        let report_json = dir.join("report.json");
        aurastitch_core::export::formats::png::write_rgba8_png(&diff_png, ow, oh, &diff).unwrap();
        let report = serde_json::json!({
            "max_abs_byte": max_png,
            "mean_abs_byte": mean_png,
            "cpu_png": png_cpu,
            "gpu_png": png_gpu,
            "diff_png": diff_png,
        });
        std::fs::write(report_json, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    assert!(
        max_png <= 1,
        "png max diff {max_png} > 1 (mean_abs_byte={mean_png})"
    );
}

/// GPU parity with non-neutral priorities: the per-image Blend Priority factors
/// (`[150, 100]`, factor = priority/100) must render identically through the
/// GPU-warp staging path and the CPU reference on the seam-off path — the only
/// path BP is consulted on (priorities only count while optimum seam finding is
/// disabled). The seam-on missing-map fallback (a documented unreachable
/// divergence) is avoided by construction here: seams are off, so no seam map
/// is even supplied.
///
/// Blend mode is feather because the priority scales the crossfade share;
/// the GPU blend stage does not cover feather (it refuses at params setup),
/// so blending stays the shared CPU reference on both sides and the parity
/// bar is the same warp-driven ±1 documented on the RGBA8 gates above.
#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_blend_priority_seam_off_matches_cpu() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu parity test: no wgpu adapter available");
        return;
    }

    let iw = 96;
    let ih = 64;
    let ow = 128;
    let oh = 64;

    // Same pattern shape as the seam/patches fixture (non-wrapping
    // gradients; see the bar rationale there).
    let mut a = RgbaImage::new(iw, ih);
    let mut b = RgbaImage::new(iw, ih);
    for y in 0..ih {
        for x in 0..iw {
            a.put_pixel(
                x,
                y,
                Rgba([
                    (x as u8).wrapping_mul(2),
                    (y as u8).wrapping_mul(2),
                    10,
                    255,
                ]),
            );
            b.put_pixel(
                x,
                y,
                Rgba([
                    20,
                    30 + (x as u8).wrapping_mul(2),
                    40 + (y as u8).wrapping_mul(2),
                    255,
                ]),
            );
        }
    }
    let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
    let cameras = vec![cam_yaw_deg(-8.0, 70.0), cam_yaw_deg(8.0, 70.0)];

    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: ow,
        output_height: oh,
        ..Default::default()
    };

    let base = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 64,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_params: Default::default(),
        priorities: None,
        blend_priorities: Some(vec![150, 100]),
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

    let mut cpu_out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &base.editor,
        &base.masks,
        &base,
        &mut cpu_out,
        None,
        None,
        None,
    )
    .unwrap();
    let cpu_img = cpu_out.into_image_rgba8().unwrap();

    let mut gpu_params = base.clone();
    gpu_params.gpu = true;
    let mut gpu_out = InMemoryTiledOutput::default();
    let mut gpu_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        &images,
        &cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out,
        None,
        None,
        None,
        &mut gpu_diag,
        None,
    )
    .unwrap();
    let gpu_img = gpu_out.into_image_rgba8().unwrap();

    // Anti-vacuous gate: the GPU warp staging path (which multiplies the
    // priority factor into the tile alpha when seams are off) must actually
    // have run.
    let warp = gpu_diag
        .gpu_warp
        .as_ref()
        .expect("gpu_warp diagnostics must be recorded when gpu=prefer");
    assert!(
        warp.requested && warp.supported && warp.enabled && warp.used,
        "gpu warp stage did not run: requested={} supported={} enabled={} used={} fallback={:?}",
        warp.requested,
        warp.supported,
        warp.enabled,
        warp.used,
        warp.fallback_reason
    );
    assert_eq!(warp.fallback_reason, None);
    // A caller can force seams without supplying a map. CPU feathering is
    // the established fallback; the GPU used to multiply every sample by
    // zero and pass its own equally-empty parity reference.
    let mut forced = gpu_params.clone();
    forced.seam = SeamEnable::On;
    let mut forced_out = InMemoryTiledOutput::default();
    let mut forced_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        &images,
        &cameras,
        &forced.editor,
        &forced.masks,
        &forced,
        &mut forced_out,
        None,
        None,
        None,
        &mut forced_diag,
        None,
    )
    .unwrap();
    assert!(
        forced_diag.gpu_warp.as_ref().unwrap().used,
        "forced seam GPU fallback: {:?}",
        forced_diag.gpu_warp
    );
    let forced_img = forced_out.into_image_rgba8().unwrap();
    assert!(
        forced_img.pixels().any(|p| p.0[3] > 0),
        "missing seam map must not erase coverage"
    );
    let (forced_max, _) = byte_diff_stats(cpu_img.as_raw(), forced_img.as_raw());
    assert!(
        forced_max <= 1,
        "missing-map feather fallback drift: {forced_max}"
    );

    // And the priority factors must have been on: `blend_priorities` is
    // Some([150, 100]) here, which `blend_priority_factors` keeps (non-neutral).
    assert_eq!(
        QualityRenderParams::blend_priority_factors(base.blend_priorities.as_deref()),
        Some(vec![1.5f32, 1.0f32]),
        "fixture must be non-neutral or the gate is vacuous"
    );

    // Anti-vacuous gate on the FEATURE: the same fixture rendered without
    // priorities (factors off) must differ from the [150, 100] render — the
    // factors actually moved pixels.
    let mut neutral_params = base.clone();
    neutral_params.blend_priorities = None;
    let mut neutral_out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &neutral_params.editor,
        &neutral_params.masks,
        &neutral_params,
        &mut neutral_out,
        None,
        None,
        None,
    )
    .unwrap();
    let neutral_img = neutral_out.into_image_rgba8().unwrap();
    assert_ne!(
        cpu_img.as_raw(),
        neutral_img.as_raw(),
        "non-neutral priorities did not change the render; gate would be vacuous"
    );

    // Run-to-run determinism of the GPU path, byte-identical.
    let mut gpu_out_2 = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out_2,
        None,
        None,
        None,
    )
    .unwrap();
    let gpu_img_2 = gpu_out_2.into_image_rgba8().unwrap();
    assert_eq!(
        gpu_img.as_raw(),
        gpu_img_2.as_raw(),
        "GPU render is not run-to-run deterministic"
    );

    assert_eq!(cpu_img.dimensions(), gpu_img.dimensions());
    let (max, mean) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());

    let keep_artifacts = std::env::var("AURASTITCH_GPU_PARITY_ARTIFACTS")
        .ok()
        .is_some_and(|v| v != "0" && v != "off");
    if keep_artifacts || max > 1 {
        let dir = artifacts_dir("gpu_quality_render_blend_priority_seam_off_matches_cpu").unwrap();
        let (w, h) = cpu_img.dimensions();
        let cpu_png = dir.join("cpu.png");
        let gpu_png = dir.join("gpu.png");
        let diff_png = dir.join("diff_abs.png");
        let report_json = dir.join("report.json");
        aurastitch_core::export::formats::png::write_rgba8_png(&cpu_png, w, h, cpu_img.as_raw())
            .unwrap();
        aurastitch_core::export::formats::png::write_rgba8_png(&gpu_png, w, h, gpu_img.as_raw())
            .unwrap();
        let diff = abs_diff_rgba8(cpu_img.as_raw(), gpu_img.as_raw());
        aurastitch_core::export::formats::png::write_rgba8_png(&diff_png, w, h, &diff).unwrap();
        let report = serde_json::json!({
            "max_abs_byte": max,
            "mean_abs_byte": mean,
            "cpu_png": cpu_png,
            "gpu_png": gpu_png,
            "diff_png": diff_png,
        });
        std::fs::write(report_json, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }

    // Documented ±1 u8 bar (same rationale as the seam/patches gate): the
    // priority factor multiplies identically on both sides (CPU reference
    // and GPU staging), so the residual is warp-only — hardware sRGB
    // texture decode approximation + f32 trig after the u8 re-encode.
    assert!(
        max <= 1,
        "blend-priority parity: max byte diff {max} > 1 (mean_abs_byte={mean})"
    );
}

/// Bracketed-pair fusion fixture (different brightness + structure) shared
/// by the fusion GPU-parity tests: the fusion weights, the code-space
/// encode, and the pyramid all carry real signal.
#[cfg(feature = "gpu")]
fn fusion_parity_fixture() -> (
    Vec<DynamicImage>,
    Vec<CameraPose>,
    aurastitch_core::panorama::EditorState,
) {
    let iw = 64;
    let ih = 32;
    let ow = 96;
    let oh = 48;
    let mut a = RgbaImage::new(iw, ih);
    let mut b = RgbaImage::new(iw, ih);
    for y in 0..ih {
        for x in 0..iw {
            let va = 20u8 + ((x as u8).wrapping_mul(3));
            let vb = 180u8.saturating_sub((y as u8).wrapping_mul(2));
            a.put_pixel(x, y, Rgba([va, va, va, 255]));
            b.put_pixel(x, y, Rgba([vb, vb, vb, 255]));
        }
    }
    let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
    let cameras = vec![cam_yaw_deg(-6.0, 60.0), cam_yaw_deg(6.0, 60.0)];
    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: ow,
        output_height: oh,
        ..Default::default()
    };
    (images, cameras, editor)
}

/// Default-recipe fusion params for the GPU-parity fixture (sigma default;
/// fusion-single off; multiband blend mode — the pinned operator replaces
/// the composite anyway).
#[cfg(feature = "gpu")]
fn fusion_parity_params(editor: aurastitch_core::panorama::EditorState) -> QualityRenderParams {
    QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor,
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 32,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::Off,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_params: Default::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(2),
        feather_radius: 0,
        exposure_fusion: true,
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
    }
}

/// The default fusion recipe now renders on the GPU through the pinned-port
/// multi-res fusion kernels (`aurastitch_gpu::fusion_multires` — a faithful
/// port of the pinned 3-band operator, kernel goldens bar 1e-3 linear). The
/// gpu=true fusion render must actually BLEND on the GPU (anti-vacuous
/// telemetry: requested && supported && enabled && used, tiles_gpu > 0,
/// tiles_cpu == 0, no fallback reason, fusion_multires set,
/// multiband_levels None — the fixed 3-band pyramid is not the blend-mode
/// level count) while matching its CPU reference within the documented ±1
/// u8 bar (the GPU warp remains active — its residual is the documented ±1
/// of every other gate here). A second configuration (feather_radius > 0,
/// GPU-eligible per the DEFAULT-ADOPT widening) exercises the device-side
/// weight softening end-to-end.
#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_fusion_multires_matches_cpu_within_1_code() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu parity test: no wgpu adapter available");
        return;
    }

    let (images, cameras, editor) = fusion_parity_fixture();

    for feather_radius in [0u16, 2u16] {
        let mut base = fusion_parity_params(editor.clone());
        base.feather_radius = feather_radius;
        assert!(base.fusion_gpu_parity());

        let mut cpu_out = InMemoryTiledOutput::default();
        render_quality_to_output(
            &images,
            &cameras,
            &base.editor,
            &base.masks,
            &base,
            &mut cpu_out,
            None,
            None,
            None,
        )
        .unwrap();
        let cpu_img = cpu_out.into_image_rgba8().unwrap();

        let mut gpu_params = base.clone();
        gpu_params.gpu = true;
        // Single worker: a wider tile pool blends on the CPU.
        gpu_params.render_threads = 1;
        let mut gpu_diag = QualityRenderDiagnostics::default();
        let mut gpu_out = InMemoryTiledOutput::default();
        render_quality_to_output_with_diagnostics(
            &images,
            &cameras,
            &gpu_params.editor,
            &gpu_params.masks,
            &gpu_params,
            &mut gpu_out,
            None,
            None,
            None,
            &mut gpu_diag,
            None,
        )
        .unwrap();
        let gpu_img = gpu_out.into_image_rgba8().unwrap();

        // Anti-vacuous gate: the blend stage must record that the pinned
        // fusion operator actually ran (not silently fall through to the
        // CPU blend).
        let blend = gpu_diag
            .gpu_blend
            .as_ref()
            .expect("gpu_blend diagnostics must be recorded when gpu=prefer");
        assert!(
            blend.requested && blend.supported && blend.enabled && blend.used,
            "gpu blend stage must run the pinned fusion operator (feather={feather_radius}): \
             requested={} supported={} enabled={} used={} fallback={:?}",
            blend.requested,
            blend.supported,
            blend.enabled,
            blend.used,
            blend.fallback_reason
        );
        assert_eq!(blend.fallback_reason, None, "no fallback expected");
        assert!(
            blend.tiles_gpu > 0 && blend.tiles_cpu == 0,
            "expected all tiles on the GPU (feather={feather_radius}): tiles_gpu={} tiles_cpu={}",
            blend.tiles_gpu,
            blend.tiles_cpu
        );
        assert!(
            blend.fusion_multires,
            "the telemetry must name the pinned fusion operator"
        );
        assert_eq!(
            blend.multiband_levels, None,
            "the fixed 3-band pyramid must not report the blend-mode level count"
        );

        assert_eq!(cpu_img.dimensions(), gpu_img.dimensions());
        let (max, mean) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());
        eprintln!(
            "fusion-multires parity gate (feather={feather_radius}): tiles_gpu={} \
             max_abs_byte={max} mean_abs_byte={mean:.6}",
            blend.tiles_gpu
        );
        assert!(
            max <= 1,
            "fusion-multires parity (feather={feather_radius}): max byte diff {max} > 1 \
             (mean_abs_byte={mean})"
        );
    }
}

/// The exposure-weighted fusion algorithm must still be REFUSED by the GPU
/// blend stage: it has no GPU kernel, and running it through either GPU
/// operator would be a silent CPU/GPU divergence. Anti-vacuous gates: the
/// gpu=true render must record the refusal in the blend telemetry
/// (requested=true, supported=false, recorded reason, every tile blended on
/// the CPU) while still matching its own CPU reference within the
/// documented ±1 u8 bar (the GPU warp remains active — its residual is the
/// documented ±1 of every other gate here). The default recipe's parity is
/// pinned by `gpu_quality_render_fusion_multires_matches_cpu_within_1_code`.
#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_exposure_weighted_fusion_is_refused_and_stays_cpu_correct() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu parity test: no wgpu adapter available");
        return;
    }

    let (images, cameras, editor) = fusion_parity_fixture();
    let mut base = fusion_parity_params(editor);
    base.exposure_fusion_algorithm =
        aurastitch_core::blend::score::FusionAlgorithm::ExposureWeighted;
    assert!(!base.fusion_gpu_parity());

    let mut cpu_out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &base.editor,
        &base.masks,
        &base,
        &mut cpu_out,
        None,
        None,
        None,
    )
    .unwrap();
    let cpu_img = cpu_out.into_image_rgba8().unwrap();

    let mut gpu_params = base.clone();
    gpu_params.gpu = true;
    let mut gpu_diag = QualityRenderDiagnostics::default();
    let mut gpu_out = InMemoryTiledOutput::default();
    render_quality_to_output_with_diagnostics(
        &images,
        &cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out,
        None,
        None,
        None,
        &mut gpu_diag,
        None,
    )
    .unwrap();
    let gpu_img = gpu_out.into_image_rgba8().unwrap();

    // Anti-vacuous gate: the blend stage must record the refusal (not
    // silently fall through) and the tiles must have blended on the CPU.
    let blend = gpu_diag
        .gpu_blend
        .as_ref()
        .expect("gpu_blend diagnostics must be recorded when gpu=prefer");
    assert!(
        blend.requested && !blend.supported && !blend.enabled && !blend.used,
        "gpu blend stage must refuse exposure-weighted fusion: requested={} supported={} \
         enabled={} used={} fallback={:?}",
        blend.requested,
        blend.supported,
        blend.enabled,
        blend.used,
        blend.fallback_reason
    );
    assert!(
        blend
            .fallback_reason
            .as_deref()
            .is_some_and(|r| r.contains("exposure fusion")),
        "expected the recorded fusion refusal reason, got {:?}",
        blend.fallback_reason
    );
    assert!(
        blend.tiles_cpu > 0 && blend.tiles_gpu == 0,
        "expected all tiles on the CPU: tiles_gpu={} tiles_cpu={}",
        blend.tiles_gpu,
        blend.tiles_cpu
    );
    assert!(
        !blend.fusion_multires,
        "the refused arm must not claim the pinned fusion operator"
    );

    // The GPU run never blends on GPU here, so this byte comparison is the
    // GPU warp's residual only (documented ±1 of every gate).
    assert_eq!(cpu_img.dimensions(), gpu_img.dimensions());
    let (max, mean) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());
    eprintln!(
        "exposure-weighted refusal gate: cpu-vs-gpu max_abs_byte={max} mean_abs_byte={mean:.6}"
    );
    assert!(
        max <= 1,
        "exposure-weighted refusal parity: max byte diff {max} > 1 (mean_abs_byte={mean})"
    );
}

#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_rgb16_matches_cpu() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu parity test: no wgpu adapter available");
        return;
    }

    let iw = 64;
    let ih = 32;
    let ow = 96;
    let oh = 48;
    let img0 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(iw, ih, Rgba([10, 20, 30, 255])));
    let img1 = DynamicImage::ImageRgba8(RgbaImage::from_pixel(iw, ih, Rgba([200, 5, 15, 255])));
    let images = vec![img0, img1];
    let cameras = vec![cam_yaw_deg(-6.0, 60.0), cam_yaw_deg(6.0, 60.0)];

    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: ow,
        output_height: oh,
        ..Default::default()
    };
    let seam = seam_half_split(ow, oh);

    let base = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 48,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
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
            "linear",
            "linear",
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

    let mut cpu_out = InMemoryTiledOutputRgb16::default();
    render_quality_to_output_rgb16(
        &images,
        &cameras,
        &base.editor,
        &base.masks,
        &base,
        &mut cpu_out,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let (_w, _h, cpu_rgb16) = cpu_out.into_rgb16().unwrap();

    let mut gpu_params = base.clone();
    gpu_params.gpu = true;
    gpu_params.vram_cap_bytes = Some(17 * 1024 * 1024 + 120 * 1024);
    let mut gpu_out = InMemoryTiledOutputRgb16::default();
    render_quality_to_output_rgb16(
        &images,
        &cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out,
        None,
        Some(&seam),
        None,
    )
    .unwrap();
    let (_w, _h, gpu_rgb16) = gpu_out.into_rgb16().unwrap();

    assert_eq!(cpu_rgb16.len(), gpu_rgb16.len());
    let max = cpu_rgb16
        .iter()
        .zip(gpu_rgb16.iter())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);

    let keep_artifacts = std::env::var("AURASTITCH_GPU_PARITY_ARTIFACTS")
        .ok()
        .is_some_and(|v| v != "0" && v != "off");
    if keep_artifacts || max > 0 {
        let dir = artifacts_dir("gpu_quality_render_rgb16_matches_cpu").unwrap();
        let cpu_bin = dir.join("cpu.rgb16.bin");
        let gpu_bin = dir.join("gpu.rgb16.bin");
        let report_json = dir.join("report.json");

        let cpu_bytes: &[u8] = bytemuck::cast_slice(cpu_rgb16.as_slice());
        let gpu_bytes: &[u8] = bytemuck::cast_slice(gpu_rgb16.as_slice());
        std::fs::write(&cpu_bin, cpu_bytes).unwrap();
        std::fs::write(&gpu_bin, gpu_bytes).unwrap();
        let report = serde_json::json!({
            "max_abs_u16": max,
            "cpu_bin": cpu_bin,
            "gpu_bin": gpu_bin,
            "len_u16": cpu_rgb16.len(),
        });
        std::fs::write(report_json, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }

    // Byte bar (center-sampling convention matched, 2026-10-13): EXACT.
    // This fixture's `linear` input decode uploads Rgba8Unorm (hardware
    // decode exact) and its constant-color tiles make bilinear weight
    // differences invisible, so GPU and CPU produce identical u16 samples.
    assert_eq!(max, 0, "rgb16 diff must be byte-exact (max u16 diff {max})");
}

/// Fisheye golden gate (ADR-0022/0023 follow-up): the GPU quality render must
/// warp equidistant-fisheye sources on the GPU (no whole-render CPU fallback)
/// and stay within the same byte tolerance as the pinhole parity gate.
#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_fisheye_matches_cpu() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu parity test: no wgpu adapter available");
        return;
    }

    let iw = 96;
    let ih = 64;
    let ow = 128;
    let oh = 64;

    // Two inputs with different patterns so warping is exercised. Non-wrapping
    // gradients (see the pinhole gate above): with the center-sampling
    // convention matched, a wrap discontinuity would no longer amplify the
    // removed ≤½-texel offset, but the non-wrapping patterns keep the ±1
    // byte bar independent of discontinuity-straddling encode flips.
    let mut a = RgbaImage::new(iw, ih);
    let mut b = RgbaImage::new(iw, ih);
    for y in 0..ih {
        for x in 0..iw {
            a.put_pixel(
                x,
                y,
                Rgba([
                    (x as u8).wrapping_mul(2),
                    (y as u8).wrapping_mul(2),
                    10,
                    255,
                ]),
            );
            b.put_pixel(
                x,
                y,
                Rgba([
                    20,
                    30 + (x as u8).wrapping_mul(2),
                    40 + (y as u8).wrapping_mul(2),
                    255,
                ]),
            );
        }
    }
    let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
    let cameras = vec![
        cam_fisheye_yaw_deg(-8.0, iw, ih),
        cam_fisheye_yaw_deg(8.0, iw, ih),
    ];

    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: ow,
        output_height: oh,
        ..Default::default()
    };

    let base = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor: editor.clone(),
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 64,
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

    let mut cpu_out = InMemoryTiledOutput::default();
    render_quality_to_output(
        &images,
        &cameras,
        &base.editor,
        &base.masks,
        &base,
        &mut cpu_out,
        None,
        None,
        None,
    )
    .unwrap();
    let cpu_img = cpu_out.into_image_rgba8().unwrap();

    let mut gpu_params = base.clone();
    gpu_params.gpu = true;
    // Force a small-ish VRAM cap to exercise GPU sub-tiling.
    gpu_params.vram_cap_bytes = Some(17 * 1024 * 1024 + 120 * 1024);
    let mut gpu_out = InMemoryTiledOutput::default();
    let mut gpu_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        &images,
        &cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out,
        None,
        None,
        None,
        &mut gpu_diag,
        None,
    )
    .unwrap();
    let gpu_img = gpu_out.into_image_rgba8().unwrap();

    // Telemetry: the GPU path must actually have run — a fisheye source must
    // no longer fall back to the whole-render CPU path (ADR-0022 fallback
    // removal), and the runtime parity gate must have passed.
    let gpu_warp = gpu_diag.gpu_warp.expect("expected gpu_warp diagnostics");
    assert!(gpu_warp.supported, "gpu warp should support fisheye lens");
    assert!(
        gpu_warp.used,
        "gpu warp did not run; fallback_reason={:?}",
        gpu_warp.fallback_reason
    );
    assert_eq!(gpu_warp.fallback_reason, None);
    if let Some(parity) = &gpu_warp.parity {
        assert!(
            !parity.tripped,
            "gpu warp parity gate tripped: max_abs={} mean_abs={}",
            parity.max_abs, parity.mean_abs
        );
    }

    assert_eq!(cpu_img.dimensions(), gpu_img.dimensions());

    // Coverage sanity: the fisheye footprints must actually paint pixels (a
    // broken cull blanking the render must fail here, not "match" an empty
    // CPU render).
    let nonzero = cpu_img
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] != 0)
        .count();
    assert!(
        nonzero > cpu_img.width() as usize * cpu_img.height() as usize / 10,
        "fisheye coverage suspiciously small: {nonzero}"
    );

    let (max, mean) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());

    let keep_artifacts = std::env::var("AURASTITCH_GPU_PARITY_ARTIFACTS")
        .ok()
        .is_some_and(|v| v != "0" && v != "off");
    if keep_artifacts || max > 1 {
        let dir = artifacts_dir("gpu_quality_render_fisheye_matches_cpu").unwrap();
        let cpu_png = dir.join("cpu.png");
        let gpu_png = dir.join("gpu.png");
        aurastitch_core::export::formats::png::write_rgba8_png(
            &cpu_png,
            cpu_img.dimensions().0,
            cpu_img.dimensions().1,
            cpu_img.as_raw(),
        )
        .unwrap();
        aurastitch_core::export::formats::png::write_rgba8_png(
            &gpu_png,
            gpu_img.dimensions().0,
            gpu_img.dimensions().1,
            gpu_img.as_raw(),
        )
        .unwrap();
        let diff = abs_diff_rgba8(cpu_img.as_raw(), gpu_img.as_raw());
        let diff_png = dir.join("diff_abs.png");
        aurastitch_core::export::formats::png::write_rgba8_png(
            &diff_png,
            cpu_img.dimensions().0,
            cpu_img.dimensions().1,
            &diff,
        )
        .unwrap();
        let report_json = dir.join("report.json");
        let report = serde_json::json!({
            "max_abs_byte": max,
            "mean_abs_byte": mean,
            "cpu_png": cpu_png,
            "gpu_png": gpu_png,
            "diff_png": diff_png,
        });
        std::fs::write(report_json, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }

    // Same ±1 bar as the pinhole gate (center-sampling matched; residual is
    // the adapter's approximate hardware sRGB decode after u8 re-encode).
    assert!(
        max <= 1,
        "fisheye max byte diff {max} > 1 (mean_abs_byte={mean})"
    );
}

#[cfg(feature = "gpu")]
struct PixelStageFixture {
    images: Vec<DynamicImage>,
    cameras: Vec<CameraPose>,
    seam: SeamMap,
    /// Base params: `gpu: false` (callers flip it), all three pixel stages
    /// applicable (hole_fill Diffuse, tonemap set, dither OrderedBayer8).
    base: QualityRenderParams,
}

/// Shared fixture for the pixel-stage gates: the same non-wrapping gradient
/// inputs as the blend/warp gates (see that fixture's comment on why
/// gradients do not wrap mod 256), yawed so the output side bands stay
/// uncovered (coverage==0) — with hole_fill Diffuse every tile has real holes
/// (well under max_area) for the fill stage to diffuse. Tonemap uses the full
/// chain (FilmicHable operator + non-default contrast/saturation/gamma so the
/// pow paths are exercised, not just the identity skips); dither is
/// OrderedBayer8, the only GPU-wired mode.
#[cfg(feature = "gpu")]
fn pixel_stage_fixture() -> PixelStageFixture {
    let iw = 96;
    let ih = 64;
    let ow = 128;
    let oh = 64;

    let mut a = RgbaImage::new(iw, ih);
    let mut b = RgbaImage::new(iw, ih);
    for y in 0..ih {
        for x in 0..iw {
            a.put_pixel(
                x,
                y,
                Rgba([
                    (x as u8).wrapping_mul(2),
                    (y as u8).wrapping_mul(2),
                    10,
                    255,
                ]),
            );
            b.put_pixel(
                x,
                y,
                Rgba([
                    20,
                    30 + (x as u8).wrapping_mul(2),
                    40 + (y as u8).wrapping_mul(2),
                    255,
                ]),
            );
        }
    }
    let images = vec![DynamicImage::ImageRgba8(a), DynamicImage::ImageRgba8(b)];
    let cameras = vec![cam_yaw_deg(-8.0, 70.0), cam_yaw_deg(8.0, 70.0)];

    let editor = aurastitch_core::panorama::EditorState {
        projection: Projection::Spherical,
        output_width: ow,
        output_height: oh,
        ..Default::default()
    };
    let seam = seam_half_split(ow, oh);

    let base = QualityRenderParams {
        render_threads: aurastitch_core::final_render_quality::default_render_threads(),
        ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
        editor,
        masks: BTreeMap::new(),
        mask_behavior: MaskBehavior::Transparent,
        tile_size: 64,
        gpu: false,
        gpu_device_id: None,
        vram_cap_bytes: None,
        seam: SeamEnable::On,
        seam_mode: SeamMode::Simple,
        seam_align: false,
        seam_params: Default::default(),
        priorities: None,
        blend_priorities: None,
        blend: BlendMode::Multiband,
        multiband_levels: Some(2),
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
        hole_fill: aurastitch_core::fill::HoleFillParams {
            mode: aurastitch_core::fill::HoleFillMode::Diffuse,
            max_area: 50_000,
            iterations: 25,
        },
        vignetting: None,
        viewpoint_plane_axis: "z".to_string(),
        parallax: Default::default(),
        patches: Vec::new(),
        tonemap: Some(aurastitch_core::hdr::ToneMapParams {
            operator: aurastitch_core::hdr::ToneMapOperator::FilmicHable,
            exposure: 0.35,
            contrast: 1.4,
            saturation: 1.15,
            gamma: 2.0,
            white_point: 4.0,
        }),
        tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
        dither: aurastitch_core::dither::DitherMode::OrderedBayer8,
    };
    PixelStageFixture {
        images,
        cameras,
        seam,
        base,
    }
}

/// End-to-end gate for the GPU post-blend pixel stages (the kernel-library
/// wiring wave, 2026-10-13): hole-fill diffusion + tonemap + ordered-Bayer
/// dither on the u8 path, all on GPU-prefer, vs the full-CPU reference.
///
/// Anti-vacuous contract (ADR-0027 telemetry): each wired stage's telemetry
/// must show used=true / tiles_gpu>0 / tiles_cpu==0 / no fallback for a
/// fixture that actually exercises it — fill gets its holes from the
/// uncovered side bands of the yawed pair (coverage==0 work-tile regions),
/// tonemap runs on every tile, dither runs on every tile.
///
/// Combined byte bound (measured, pinned below): the dither stage is
/// byte-exact vs the CPU quantizer (strict kernel gate), the fill
/// (≤1.2e-7 linear) / tonemap (~3e-7 vs f32 CPU) residuals are far below a
/// byte-boundary flip, and since the fused v2 kernel (ADR-0029 fast-follow)
/// the encode is byte-exact by construction (threshold tables; the
/// exhaustive sweep lives in `gpu_encode_sweep.rs`). The end-to-end bound
/// stays dominated by the warp stage's hardware-sRGB-decode ±1 and the
/// blend stage's f32-accumulation ±1 documented on the pre-existing gates.
#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_pixel_stages_fill_tonemap_dither_matches_cpu() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu pixel-stage parity test: no wgpu adapter available");
        return;
    }

    let fixture = pixel_stage_fixture();
    let ow = fixture.base.editor.output_width;
    let oh = fixture.base.editor.output_height;
    let images = &fixture.images;
    let cameras = &fixture.cameras;
    let seam = &fixture.seam;
    let base = &fixture.base;

    // CPU reference (every stage on CPU; the CPU code paths inside the render
    // are untouched by the wiring).
    let mut cpu_out = InMemoryTiledOutput::default();
    render_quality_to_output(
        images,
        cameras,
        &base.editor,
        &base.masks,
        base,
        &mut cpu_out,
        None,
        Some(seam),
        None,
    )
    .unwrap();
    let cpu_img = cpu_out.into_image_rgba8().unwrap();

    // GPU-prefer render with all three pixel stages applicable.
    let mut gpu_params = base.clone();
    gpu_params.gpu = true;
    let mut gpu_out = InMemoryTiledOutput::default();
    let mut gpu_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        images,
        cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out,
        None,
        Some(seam),
        None,
        &mut gpu_diag,
        None,
    )
    .unwrap();
    let gpu_img = gpu_out.into_image_rgba8().unwrap();

    // Anti-vacuous telemetry per stage: every wired stage must have actually
    // dispatched on the GPU, with zero CPU-fallback tiles.
    let total_tiles =
        (ow.div_ceil(gpu_params.tile_size) * (oh.div_ceil(gpu_params.tile_size))) as u64;
    let fill = gpu_diag
        .gpu_fill
        .as_ref()
        .expect("gpu_fill diagnostics must be recorded when gpu=prefer");
    assert!(
        fill.requested && fill.supported && fill.enabled && fill.used,
        "gpu fill stage did not run: requested={} supported={} enabled={} used={} fallback={:?}",
        fill.requested,
        fill.supported,
        fill.enabled,
        fill.used,
        fill.fallback_reason
    );
    assert!(
        fill.fallback_reason.is_none(),
        "gpu fill fell back: {:?}",
        fill.fallback_reason
    );
    assert!(
        fill.tiles_gpu > 0 && fill.tiles_cpu == 0,
        "expected fill tiles on GPU only: tiles_gpu={} tiles_cpu={}",
        fill.tiles_gpu,
        fill.tiles_cpu
    );

    let tm = gpu_diag
        .gpu_tonemap
        .as_ref()
        .expect("gpu_tonemap diagnostics must be recorded when gpu=prefer");
    assert!(
        tm.requested && tm.supported && tm.enabled && tm.used,
        "gpu tonemap stage did not run: requested={} supported={} enabled={} used={} fallback={:?}",
        tm.requested,
        tm.supported,
        tm.enabled,
        tm.used,
        tm.fallback_reason
    );
    assert!(
        tm.fallback_reason.is_none(),
        "gpu tonemap fell back: {:?}",
        tm.fallback_reason
    );
    assert_eq!(
        tm.tiles_gpu, total_tiles,
        "tonemap must dispatch on every tile"
    );
    assert_eq!(tm.tiles_cpu, 0, "tonemap must not fall back");
    // Anti-vacuous for the fused v2 path (ADR-0029 fast-follow): this
    // fixture's config (sRGB OETF / BT.709 / no view transform /
    // OrderedBayer8) is fused-eligible, so every tile's tonemap AND dither
    // work must have run inside the fused kernel, not the separable ones.
    assert!(tm.fused, "tonemap must run fused on this fixture: {tm:?}");

    let dither = gpu_diag
        .gpu_dither
        .as_ref()
        .expect("gpu_dither diagnostics must be recorded when gpu=prefer");
    assert!(
        dither.requested && dither.supported && dither.enabled && dither.used,
        "gpu dither stage did not run: requested={} supported={} enabled={} used={} fallback={:?}",
        dither.requested,
        dither.supported,
        dither.enabled,
        dither.used,
        dither.fallback_reason
    );
    assert!(
        dither.fallback_reason.is_none(),
        "gpu dither fell back: {:?}",
        dither.fallback_reason
    );
    assert_eq!(
        dither.tiles_gpu, total_tiles,
        "dither must dispatch on every tile"
    );
    assert_eq!(dither.tiles_cpu, 0, "dither must not fall back");
    assert!(
        dither.fused,
        "dither must run fused on this fixture: {dither:?}"
    );
    // The dedicated fused slot must agree: the stage ran on every tile inside
    // the fused kernel (enabled ⇒ fused for this slot by definition).
    let fused = gpu_diag
        .gpu_fused
        .as_ref()
        .expect("gpu_fused diagnostics must be recorded when gpu=prefer");
    assert!(
        fused.requested && fused.supported && fused.enabled && fused.used && fused.fused,
        "gpu fused stage did not run: requested={} supported={} enabled={} used={} fused={} fallback={:?}",
        fused.requested,
        fused.supported,
        fused.enabled,
        fused.used,
        fused.fused,
        fused.fallback_reason
    );
    assert!(
        fused.fallback_reason.is_none(),
        "gpu fused stage fell back: {:?}",
        fused.fallback_reason
    );
    assert_eq!(
        fused.tiles_gpu, total_tiles,
        "fused kernel must cover every tile"
    );
    assert_eq!(fused.tiles_cpu, 0, "fused kernel must not fall back");

    assert_eq!(cpu_img.dimensions(), gpu_img.dimensions());
    let (max, mean) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());
    eprintln!("pixel-stage gate: cpu-vs-gpu max_abs_byte={max} mean_abs_byte={mean:.6}");

    // Combined bound (measured, pinned): warp ±1 (adapter hardware sRGB
    // decode) + blend ±1 (f32 accumulation) dominate; fill ≤1.2e-7 linear and
    // tonemap ~3e-7 vs f32 CPU sit far below a byte-boundary flip, the
    // ordered-Bayer dither is byte-exact, and since the fused v2 kernel the
    // encode is byte-exact by construction (this run exercises the fused
    // path; see the tm.fused/dither.fused asserts above). Measured on this
    // fixture: 1.
    assert!(
        max <= 1,
        "pixel-stage combined bound: max byte diff {max} > 1 (mean_abs_byte={mean})"
    );

    // Run-to-run determinism of the full GPU path (warp+blend+fill+tonemap+
    // dither), byte-identical.
    let mut gpu_out_2 = InMemoryTiledOutput::default();
    render_quality_to_output(
        images,
        cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out_2,
        None,
        Some(seam),
        None,
    )
    .unwrap();
    let gpu_img_2 = gpu_out_2.into_image_rgba8().unwrap();
    assert_eq!(
        gpu_img.as_raw(),
        gpu_img_2.as_raw(),
        "GPU pixel-stage render is not run-to-run deterministic"
    );

    // FloydSteinberg stays CPU even on GPU-prefer (sequential serpentine
    // error diffusion is a CPU-stay by design): its telemetry must show no
    // GPU work and no false fallback, and the render must stay within the
    // same combined bound (only the dither stage differs, on CPU on both
    // sides — byte-exact vs itself).
    let mut fs_params = base.clone();
    fs_params.gpu = true;
    fs_params.dither = aurastitch_core::dither::DitherMode::FloydSteinberg;
    let mut fs_out = InMemoryTiledOutput::default();
    let mut fs_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        images,
        cameras,
        &fs_params.editor,
        &fs_params.masks,
        &fs_params,
        &mut fs_out,
        None,
        Some(seam),
        None,
        &mut fs_diag,
        None,
    )
    .unwrap();
    let fs_img = fs_out.into_image_rgba8().unwrap();
    let fs_dither = fs_diag
        .gpu_dither
        .as_ref()
        .expect("gpu_dither diagnostics must be recorded");
    assert!(
        !fs_dither.used && fs_dither.tiles_gpu == 0 && fs_dither.tiles_cpu == 0,
        "FloydSteinberg must not dispatch on the GPU: {fs_dither:?}"
    );
    assert!(
        !fs_dither.supported,
        "FS is not GPU-supported: {fs_dither:?}"
    );
    // The fused kernel requires Off/OrderedBayer8 dither (FS is serial
    // CPU-stay), so with FS the tonemap must have run SEPARABLY — the fused
    // marker must be false while the stage still ran. This is the
    // anti-vacuous counterpart to the fused=true asserts above: the marker
    // is not stuck on.
    let fs_tm = fs_diag
        .gpu_tonemap
        .as_ref()
        .expect("gpu_tonemap diagnostics must be recorded for the FS render");
    assert!(
        fs_tm.used && !fs_tm.fused,
        "FS render must tonemap separably: {fs_tm:?}"
    );
    // And the dedicated fused slot must show FS as structurally unsupported
    // (the serial CPU-stay exclusion is a gate, not an accident).
    let fs_fused = fs_diag
        .gpu_fused
        .as_ref()
        .expect("gpu_fused diagnostics must be recorded for the FS render");
    assert!(
        fs_fused.requested
            && !fs_fused.supported
            && !fs_fused.enabled
            && !fs_fused.used
            && !fs_fused.fused
            && fs_fused.tiles_gpu == 0
            && fs_fused.tiles_cpu == 0,
        "FS must make the fused stage unsupported: {fs_fused:?}"
    );
    assert!(
        fs_fused
            .fallback_reason
            .as_deref()
            .unwrap_or_default()
            .contains("FloydSteinberg"),
        "FS fused inapplicability must be recorded: {fs_fused:?}"
    );
    let mut cpu_fs_params = base.clone();
    cpu_fs_params.dither = aurastitch_core::dither::DitherMode::FloydSteinberg;
    let mut cpu_fs_out = InMemoryTiledOutput::default();
    render_quality_to_output(
        images,
        cameras,
        &cpu_fs_params.editor,
        &cpu_fs_params.masks,
        &cpu_fs_params,
        &mut cpu_fs_out,
        None,
        Some(seam),
        None,
    )
    .unwrap();
    let cpu_fs_img = cpu_fs_out.into_image_rgba8().unwrap();
    let (fs_max, fs_mean) = byte_diff_stats(cpu_fs_img.as_raw(), fs_img.as_raw());
    eprintln!(
        "pixel-stage gate (FS dither): cpu-vs-gpu max_abs_byte={fs_max} mean_abs_byte={fs_mean:.6}"
    );
    assert!(
        fs_max <= 1,
        "FS-dither render bound: max byte diff {fs_max} > 1 (mean_abs_byte={fs_mean})"
    );

    // Artifacts on demand (or when the bound trips), same convention as the
    // other gates.
    let keep_artifacts = std::env::var("AURASTITCH_GPU_PARITY_ARTIFACTS")
        .ok()
        .is_some_and(|v| v != "0" && v != "off");
    if keep_artifacts {
        let dir = artifacts_dir("gpu_quality_render_pixel_stages_fill_tonemap_dither").unwrap();
        let (w, h) = cpu_img.dimensions();
        aurastitch_core::export::formats::png::write_rgba8_png(
            &dir.join("cpu.png"),
            w,
            h,
            cpu_img.as_raw(),
        )
        .unwrap();
        aurastitch_core::export::formats::png::write_rgba8_png(
            &dir.join("gpu.png"),
            w,
            h,
            gpu_img.as_raw(),
        )
        .unwrap();
        let diff = abs_diff_rgba8(cpu_img.as_raw(), gpu_img.as_raw());
        aurastitch_core::export::formats::png::write_rgba8_png(
            &dir.join("diff_abs.png"),
            w,
            h,
            &diff,
        )
        .unwrap();
    }
}

/// End-to-end gate for the fused kernel on the DEFAULT render (owner
/// decision, 2026-10-14): no tonemap, dither Off — the config where no
/// separable pixel stage is applicable and the fused kernel runs as a pure
/// encode+quantize stage (`tm_enabled=false` identity + the table's Off row,
/// both byte-exact vs the CPU encode loop by construction and pinned in the
/// kernel gates).
///
/// Anti-vacuous contract: the dedicated `gpu_fused` slot must show
/// requested+supported+enabled+used+fused on every tile with zero fallback,
/// while the tonemap/dither slots stay honestly idle (their work is not
/// configured). Byte bound: the encode adds zero flips to the documented ±1
/// envelope (warp hardware-sRGB decode + blend f32 accumulation dominate);
/// measured and pinned below.
#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_default_render_fused_encode_matches_cpu() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu default-render fused test: no wgpu adapter available");
        return;
    }

    let fixture = pixel_stage_fixture();
    let ow = fixture.base.editor.output_width;
    let oh = fixture.base.editor.output_height;
    let images = &fixture.images;
    let cameras = &fixture.cameras;
    let seam = &fixture.seam;

    // The default render profile of the fixture: no tonemap, dither Off
    // (hole_fill/blend/seam stay as the shared fixture configures them).
    let mut base = fixture.base.clone();
    base.tonemap = None;
    base.dither = aurastitch_core::dither::DitherMode::Off;

    // CPU reference (--gpu off semantics: historical bytes, no GPU work).
    let mut cpu_out = InMemoryTiledOutput::default();
    let mut cpu_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        images,
        cameras,
        &base.editor,
        &base.masks,
        &base,
        &mut cpu_out,
        None,
        Some(seam),
        None,
        &mut cpu_diag,
        None,
    )
    .unwrap();
    let cpu_img = cpu_out.into_image_rgba8().unwrap();
    let cpu_fused = cpu_diag
        .gpu_fused
        .as_ref()
        .expect("gpu_fused diagnostics must be recorded on the CPU reference");
    assert!(
        !cpu_fused.requested && !cpu_fused.used && cpu_fused.tiles_gpu == 0,
        "gpu=off must not touch the fused stage: {cpu_fused:?}"
    );

    // GPU-prefer default render.
    let mut gpu_params = base.clone();
    gpu_params.gpu = true;
    let mut gpu_out = InMemoryTiledOutput::default();
    let mut gpu_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        images,
        cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out,
        None,
        Some(seam),
        None,
        &mut gpu_diag,
        None,
    )
    .unwrap();
    let gpu_img = gpu_out.into_image_rgba8().unwrap();

    let total_tiles =
        (ow.div_ceil(gpu_params.tile_size) * (oh.div_ceil(gpu_params.tile_size))) as u64;

    // Anti-vacuous: the fused kernel covered every tile (used=true is the
    // dispatch proof; fused=true is definitional for this slot).
    let fused = gpu_diag
        .gpu_fused
        .as_ref()
        .expect("gpu_fused diagnostics must be recorded when gpu=prefer");
    assert!(
        fused.requested && fused.supported && fused.enabled && fused.used && fused.fused,
        "default render did not engage the fused kernel: requested={} supported={} enabled={} used={} fused={} fallback={:?}",
        fused.requested,
        fused.supported,
        fused.enabled,
        fused.used,
        fused.fused,
        fused.fallback_reason
    );
    assert!(
        fused.fallback_reason.is_none(),
        "gpu fused stage fell back on the default render: {:?}",
        fused.fallback_reason
    );
    assert_eq!(
        fused.tiles_gpu, total_tiles,
        "fused kernel must cover every tile of the default render"
    );
    assert_eq!(fused.tiles_cpu, 0, "fused kernel must not fall back");

    // The separable stages must stay honestly idle on this config: no
    // tonemap, dither Off — their slots record the inapplicability and no
    // work.
    let tm = gpu_diag
        .gpu_tonemap
        .as_ref()
        .expect("gpu_tonemap diagnostics must be recorded");
    assert!(
        !tm.supported && !tm.enabled && !tm.used && tm.tiles_gpu == 0,
        "tonemap slot must be idle without tonemap params: {tm:?}"
    );
    assert!(
        tm.fallback_reason
            .as_deref()
            .unwrap_or_default()
            .contains("tonemap params are not set"),
        "tonemap inapplicability must be recorded: {tm:?}"
    );
    let dither = gpu_diag
        .gpu_dither
        .as_ref()
        .expect("gpu_dither diagnostics must be recorded");
    assert!(
        !dither.supported && !dither.enabled && !dither.used && dither.tiles_gpu == 0,
        "dither slot must be idle with dither Off: {dither:?}"
    );
    assert!(
        dither
            .fallback_reason
            .as_deref()
            .unwrap_or_default()
            .contains("not OrderedBayer8"),
        "dither inapplicability must be recorded: {dither:?}"
    );

    assert_eq!(cpu_img.dimensions(), gpu_img.dimensions());
    let (max, mean) = byte_diff_stats(cpu_img.as_raw(), gpu_img.as_raw());
    eprintln!("default-render fused gate: cpu-vs-gpu max_abs_byte={max} mean_abs_byte={mean:.6}");
    // Combined bound (measured, pinned): the fused encode is byte-exact vs
    // the CPU encode loop (0-flip by construction), so the envelope is the
    // unchanged warp ±1 (adapter hardware sRGB decode) + blend ±1 (f32
    // accumulation). Measured on this fixture: 1.
    assert!(
        max <= 1,
        "default-render fused bound: max byte diff {max} > 1 (mean_abs_byte={mean})"
    );

    // Run-to-run determinism of the engaged default path, byte-identical.
    let mut gpu_out_2 = InMemoryTiledOutput::default();
    render_quality_to_output(
        images,
        cameras,
        &gpu_params.editor,
        &gpu_params.masks,
        &gpu_params,
        &mut gpu_out_2,
        None,
        Some(seam),
        None,
    )
    .unwrap();
    let gpu_img_2 = gpu_out_2.into_image_rgba8().unwrap();
    assert_eq!(
        gpu_img.as_raw(),
        gpu_img_2.as_raw(),
        "GPU default render (fused encode) is not run-to-run deterministic"
    );
}

/// CPU-fallback gate for the pixel stages (the second half of the wiring
/// contract): a GPU-prefer render whose device request fails (unknown device
/// id — the deterministic adapter-absent simulation, same lever as the warp
/// stage's ADR-0027 gates) must degrade every stage to its CPU call and stay
/// BYTE-EXACT vs the full-CPU reference, with honest per-stage telemetry
/// (requested+supported, never enabled/used, zero tiles, recorded fallback
/// reason). Also pins the `--gpu off` telemetry contract: no stage may claim
/// requested/used when the GPU is off.
#[cfg(feature = "gpu")]
#[test]
fn gpu_quality_render_pixel_stages_fallback_matches_cpu_byte_exact() {
    let fixture = pixel_stage_fixture();
    let images = &fixture.images;
    let cameras = &fixture.cameras;
    let seam = &fixture.seam;
    let base = &fixture.base;

    // CPU reference with diagnostics: `--gpu off` must record all three
    // stages as not requested (and never used).
    let mut cpu_out = InMemoryTiledOutput::default();
    let mut cpu_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        images,
        cameras,
        &base.editor,
        &base.masks,
        base,
        &mut cpu_out,
        None,
        Some(seam),
        None,
        &mut cpu_diag,
        None,
    )
    .unwrap();
    let cpu_img = cpu_out.into_image_rgba8().unwrap();
    for (name, slot) in [
        ("fill", &cpu_diag.gpu_fill),
        ("tonemap", &cpu_diag.gpu_tonemap),
        ("dither", &cpu_diag.gpu_dither),
        ("fused", &cpu_diag.gpu_fused),
    ] {
        let stage = slot
            .as_ref()
            .unwrap_or_else(|| panic!("gpu {name} diagnostics must be recorded on gpu=off"));
        assert!(
            !stage.requested && !stage.used && stage.tiles_gpu == 0 && stage.tiles_cpu == 0,
            "gpu {name} must be idle on gpu=off: {stage:?}"
        );
    }

    // GPU-prefer with a nonexistent device id: every GPU phase (warp, blend,
    // pixel stages) fails its device request and degrades to CPU. The bytes
    // must equal the CPU reference exactly — a fallback is a CPU path, not an
    // approximation.
    let mut fb_params = base.clone();
    fb_params.gpu = true;
    fb_params.gpu_device_id = Some("aurastitch-test-no-such-device".to_string());
    let mut fb_out = InMemoryTiledOutput::default();
    let mut fb_diag = QualityRenderDiagnostics::default();
    render_quality_to_output_with_diagnostics(
        images,
        cameras,
        &fb_params.editor,
        &fb_params.masks,
        &fb_params,
        &mut fb_out,
        None,
        Some(seam),
        None,
        &mut fb_diag,
        None,
    )
    .unwrap();
    let fb_img = fb_out.into_image_rgba8().unwrap();
    assert_eq!(
        cpu_img.dimensions(),
        fb_img.dimensions(),
        "fallback render dimensions diverged"
    );
    assert_eq!(
        cpu_img.as_raw(),
        fb_img.as_raw(),
        "pixel-stage fallback render is not byte-identical to the CPU reference"
    );

    for (name, slot) in [
        ("fill", &fb_diag.gpu_fill),
        ("tonemap", &fb_diag.gpu_tonemap),
        ("dither", &fb_diag.gpu_dither),
        ("fused", &fb_diag.gpu_fused),
    ] {
        let stage = slot
            .as_ref()
            .unwrap_or_else(|| panic!("gpu {name} diagnostics must be recorded on fallback"));
        assert!(
            stage.requested && stage.supported,
            "gpu {name} must be requested+supported by configuration: {stage:?}"
        );
        assert!(
            !stage.enabled && !stage.used,
            "gpu {name} must not run on a failed device request: {stage:?}"
        );
        assert!(
            !stage.fused,
            "gpu {name} cannot be fused when the phase never initialized: {stage:?}"
        );
        assert!(
            stage.tiles_gpu == 0 && stage.tiles_cpu == 0,
            "gpu {name} must count no tiles when the phase never initialized: {stage:?}"
        );
        let reason = stage.fallback_reason.as_deref().unwrap_or_default();
        assert!(
            reason.contains("init failed"),
            "gpu {name} fallback_reason must record the init failure: {reason:?}"
        );
    }
}

/// Pool + GPU (ADR-0038 addendum, 2026-12-07): with GPU stages active the
/// tile pool must stay on (the desktop GPU-prefer default used to pin the
/// render to one core) and its bytes must not depend on the tile order.
/// The GPU state is shared behind a lock held only around each GPU call, so
/// every tile runs the same kernels on the same inputs. Since 2026-12-09 a
/// multi-worker pool blends on the CPU (the serialized GPU blend lost to the
/// pool on every scorecard set) while the pixel stages stay on the GPU; the
/// single-worker render keeps the GPU blend.
#[cfg(feature = "gpu")]
#[test]
fn gpu_tile_pool_matches_sequential_gpu_bytes() {
    if !has_wgpu_adapter() {
        eprintln!("skipping gpu tile-pool test: no wgpu adapter available");
        return;
    }
    let fixture = pixel_stage_fixture();
    let render = |threads: usize| -> (QualityRenderDiagnostics, Vec<u8>) {
        let mut p = fixture.base.clone();
        p.gpu = true;
        p.tile_size = 32;
        p.render_threads = threads;
        let mut out = InMemoryTiledOutput::default();
        let mut diag = QualityRenderDiagnostics::default();
        render_quality_to_output_with_diagnostics(
            &fixture.images,
            &fixture.cameras,
            &p.editor,
            &p.masks,
            &p,
            &mut out,
            None,
            Some(&fixture.seam),
            None,
            &mut diag,
            None,
        )
        .unwrap();
        (diag, out.into_image_rgba8().unwrap().into_raw())
    };
    type Stage = (&'static str, bool, u64, u64);
    let stats = |d: &QualityRenderDiagnostics| -> [Stage; 3] {
        let b = d.gpu_blend.as_ref().expect("blend diagnostics recorded");
        let t = d
            .gpu_tonemap
            .as_ref()
            .expect("tonemap diagnostics recorded");
        let q = d.gpu_dither.as_ref().expect("dither diagnostics recorded");
        [
            ("blend", b.used, b.tiles_gpu, b.tiles_cpu),
            ("tonemap", t.used, t.tiles_gpu, t.tiles_cpu),
            ("dither", q.used, q.tiles_gpu, q.tiles_cpu),
        ]
    };

    let (seq_diag, _) = render(1);
    assert!(
        stats(&seq_diag)[0].1,
        "single-worker render must blend on the GPU"
    );
    let (ref_diag, ref_pixels) = render(2);
    let blend = ref_diag.gpu_blend.as_ref().expect("blend diagnostics");
    assert!(
        blend.supported && !blend.enabled && !blend.used,
        "{blend:?}"
    );
    assert!(
        blend
            .fallback_reason
            .as_deref()
            .is_some_and(|r| r.contains("2-worker CPU tile pool")),
        "{blend:?}"
    );
    for threads in [4, 6] {
        let (pool_diag, pool_pixels) = render(threads);
        assert_eq!(
            pool_pixels, ref_pixels,
            "GPU tile pool ({threads} threads) must match the 2-thread pool byte for byte"
        );
        // Anti-vacuous: the GPU pixel stages really ran inside the pool, on
        // every tile, exactly like the sequential loop.
        for ((seq, reference), pool) in stats(&seq_diag)
            .into_iter()
            .zip(stats(&ref_diag))
            .zip(stats(&pool_diag))
            .skip(1)
        {
            let name = seq.0;
            assert!(pool.1, "{name}: GPU stage must run");
            assert!(pool.2 > 0, "{name}: pool dispatched no GPU tiles");
            assert_eq!(
                pool, seq,
                "{name}: pool telemetry must match the sequential loop"
            );
            assert_eq!(
                pool, reference,
                "{name}: pool telemetry must not depend on the size"
            );
        }
    }
}
