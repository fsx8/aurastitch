//! Which stages of a render can run on the GPU, and their start-up.

#[cfg(feature = "gpu")]
use crate::photometric::clip::SampleGain;
use crate::types::{CameraPose, Projection};

use super::context::{PreparedSources, RenderInputs};
use super::diagnostics::{
    GpuBlendDiagnostics, GpuPixelStageDiagnostics, GpuWarpDiagnostics, QualityRenderDiagnostics,
};
use super::gpu_stages::GpuStages;
#[cfg(feature = "gpu")]
use super::gpu_stages::{
    GpuWarpPrecomp, GpuWarpStage, PhaseEGpuBlend, PhaseEGpuPixelStages, PhaseEGpuWarp,
};
#[cfg(feature = "gpu")]
use super::params::SeamEnable;
use super::params::{BlendMode, MaskBehavior};
use super::plan::{BlendPlan, TilePlan};
use super::sample_weight::masks_have_green_preference;

// The GPU texture sampler interpolates RGB independently of alpha. Sources
// with any transparent pixel must use the CPU's alpha-weighted interpolation.
pub(super) fn has_nonopaque_pixels(image: &image::DynamicImage) -> bool {
    // Inspect borrowed buffers; an eligibility check must not allocate a
    // second full-resolution copy before GPU upload.
    match image {
        image::DynamicImage::ImageRgba8(p) => p.pixels().any(|p| p[3] != u8::MAX),
        image::DynamicImage::ImageLumaA8(p) => p.pixels().any(|p| p[1] != u8::MAX),
        image::DynamicImage::ImageRgba16(p) => p.pixels().any(|p| p[3] != u16::MAX),
        image::DynamicImage::ImageLumaA16(p) => p.pixels().any(|p| p[1] != u16::MAX),
        image::DynamicImage::ImageRgba32F(p) => p.pixels().any(|p| p[3] != 1.0),
        _ => false,
    }
}

// Callers are in `#[cfg(feature = "gpu")]` blocks; unused in the default build.
#[allow(dead_code)]
fn calculate_v_rmax(cam: &CameraPose, img_w: u32, img_h: u32) -> f32 {
    let (wf, hf) = (img_w as f64, img_h as f64);
    let (cx, cy) = cam
        .lens
        .as_ref()
        .map(|p| (p.cx, p.cy))
        .unwrap_or(((wf - 1.0) * 0.5, (hf - 1.0) * 0.5));
    let r_max = ((cx.max(wf - 1.0 - cx)).powi(2) + (cy.max(hf - 1.0 - cy)).powi(2)).sqrt();
    r_max.max(1e-9) as f32
}

#[cfg(feature = "gpu")]
fn camera_lens_to_gpu(
    cam: &CameraPose,
    img_w: u32,
    img_h: u32,
) -> Option<aurastitch_gpu::warp::LensRadtanParamsF32> {
    if let Some(p) = cam.lens.as_ref() {
        let fx = p.fx as f32;
        let fy = p.fy as f32;
        if !(fx.is_finite() && fy.is_finite() && fx > 0.0 && fy > 0.0) {
            return None;
        }
        // Both input lens models are kernel-native (ADR-0022/0023): the
        // fisheye branch mirrors `project_bearing_to_pixel_fisheye` (image
        // circle cull at `fov_theta_max`), the legacy branch is the unchanged
        // pinhole+radtan path. A future model without a kernel port must
        // return None here so the whole-render CPU fallback stays the
        // correctness contract (never a silently wrong sampling).
        let (lens_model, fov_theta_max) = match p.kind {
            crate::lens::LensModelKind::PinholeRadtan => {
                (aurastitch_gpu::warp::LENS_MODEL_PINHOLE_RADTAN, 0.0)
            }
            crate::lens::LensModelKind::FisheyeEquidistant => (
                aurastitch_gpu::warp::LENS_MODEL_FISHEYE_EQUIDISTANT,
                p.fisheye.theta_max_rad() as f32,
            ),
        };
        return Some(aurastitch_gpu::warp::LensRadtanParamsF32 {
            fx,
            fy,
            cx: p.cx as f32,
            cy: p.cy as f32,
            k1: p.k1 as f32,
            k2: p.k2 as f32,
            k3: p.k3 as f32,
            p1: p.p1 as f32,
            p2: p.p2 as f32,
            lens_model,
            fov_theta_max,
            fisheye_factor: p.fisheye.fisheye_factor as f32,
        });
    }

    let f = cam.focal_length_px as f32;
    if !(f.is_finite() && f > 0.0) {
        return None;
    }
    let cx = (img_w.max(2) as f32 - 1.0) * 0.5;
    let cy = (img_h.max(2) as f32 - 1.0) * 0.5;
    Some(aurastitch_gpu::warp::LensRadtanParamsF32 {
        fx: f,
        fy: f,
        cx,
        cy,
        k1: 0.0,
        k2: 0.0,
        k3: 0.0,
        p1: 0.0,
        p2: 0.0,
        lens_model: aurastitch_gpu::warp::LENS_MODEL_PINHOLE_RADTAN,
        fov_theta_max: 0.0,
        fisheye_factor: 0.0,
    })
}

/// Whether the GPU can warp this render; records the answer, and the reason
/// when it was asked for and cannot.
pub(super) fn decide_gpu_warp(
    inputs: &RenderInputs<'_>,
    float_output: bool,
    legacy_view: bool,
    frames_bent: bool,
    diagnostics: &mut Option<&mut QualityRenderDiagnostics>,
) -> bool {
    let RenderInputs {
        images,
        cameras,
        editor,
        masks,
        params,
        ..
    } = *inputs;
    let nonopaque_sources = params.gpu && images.iter().any(has_nonopaque_pixels);
    let gpu_supported = params.gpu
        // The float output has no GPU surface (its radiance goldens stay
        // byte-exact CPU); the 8-bit and 16-bit outputs may warp on the GPU.
        && !float_output
        && editor.projection == Projection::Spherical
        && legacy_view
        && !inputs.has_localwarp()
        && !frames_bent
        && cameras.iter().all(|c| c.translation.is_none())
        // The GPU warp uploads 8-bit textures; keep CPU (wide sources) as the
        // reference for 16-bit/float inputs instead of silently quantizing.
        && !images
            .iter()
            .any(crate::sample::dynamic_image_needs_wide_source)
        // Hardware interpolation does not alpha-weight RGB like the CPU sampler.
        && !nonopaque_sources
        // The GPU path quantizes masks to 8-bit exclusion only; green
        // preference weights must run on the CPU or the parity gate bails.
        && (params.mask_behavior != MaskBehavior::Transparent
            || !masks_have_green_preference(masks));

    if let Some(diag) = diagnostics.as_deref_mut() {
        let mut g = GpuWarpDiagnostics {
            requested: params.gpu,
            supported: gpu_supported,
            enabled: false,
            used: false,
            requested_device_id: params.gpu_device_id.clone(),
            vram_cap_bytes: params.vram_cap_bytes,
            ..Default::default()
        };
        // These match the core GPU warp planner constants.
        g.per_dispatch_fixed_bytes = 1024 * 1024;
        g.per_pixel_bytes = 32;
        g.max_dispatch_pixels = u32::MAX;
        if params.gpu && !gpu_supported {
            g.fallback_reason = Some(if editor.projection != Projection::Spherical {
                "gpu warp unsupported: projection is not spherical".to_string()
            } else if !legacy_view {
                "gpu warp unsupported: editor view/crop active".to_string()
            } else if inputs.has_localwarp() {
                "gpu warp unsupported: localwarp enabled".to_string()
            } else if frames_bent {
                "gpu warp unsupported: frames are bent along the seams".to_string()
            } else if cameras.iter().any(|c| c.translation.is_some()) {
                "gpu warp unsupported: camera translation present".to_string()
            } else if images
                .iter()
                .any(crate::sample::dynamic_image_needs_wide_source)
            {
                "gpu warp unsupported: inputs need >8-bit precision".to_string()
            } else if nonopaque_sources {
                "gpu warp unsupported: source alpha requires CPU interpolation".to_string()
            } else if float_output {
                "gpu warp unsupported: float output".to_string()
            } else if masks_have_green_preference(masks) {
                "gpu warp unsupported: masks prefer an image".to_string()
            } else {
                "gpu warp unsupported: unknown".to_string()
            });
        }
        diag.gpu_warp = Some(g);
    }

    #[cfg(not(feature = "gpu"))]
    if gpu_supported {
        tracing::warn!("--gpu on requested, but this build lacks `aurastitch-core/gpu`; using CPU");
        if let Some(diag) = diagnostics.as_deref_mut() {
            if let Some(g) = diag.gpu_warp.as_mut() {
                g.fallback_reason = Some("gpu feature not enabled in this build".to_string());
            }
        }
    }

    gpu_supported
}

/// The sources of a render as the warp kernel takes them.
#[cfg(feature = "gpu")]
struct PackedWarpInputs {
    precomp: GpuWarpPrecomp,
    masks_u8: Vec<(u32, u32, Vec<u8>)>,
    cached_inputs_bytes: u64,
    worst_streaming_input_bytes: u64,
}

/// Starts the GPU stages that suit a render. A stage that does not suit it or
/// fails to start stays off and says why in the diagnostics.
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(super) struct GpuStart<'r, 'a, 'd> {
    pub(super) inputs: &'r RenderInputs<'a>,
    pub(super) prepared: &'r PreparedSources<'a>,
    pub(super) blend: &'r BlendPlan,
    pub(super) tiles: &'r TilePlan,
    pub(super) wide: bool,
    pub(super) stages: &'r mut GpuStages,
    pub(super) diagnostics: &'r mut Option<&'d mut QualityRenderDiagnostics>,
}

impl GpuStart<'_, '_, '_> {
    pub(super) fn blend(&mut self) {
        let RenderInputs { params, .. } = *self.inputs;
        let BlendPlan {
            levels,
            effective_blend,
            fusion_multires,
            ..
        } = *self.blend;
        // ---- GPU multiband blend stage (u8 path only) ----
        //
        // Blend support is independent of warp support (the blender only sees
        // halo-padded work tiles; projection/mask semantics never reach it), and
        // it stays off the 16-bit/float inners on purpose: those keep the
        // byte-exact CPU blend contract (ADR-0027), which the blend kernels'
        // f32 accumulation would break. Boundary note: this covers the per-tile
        // in-core blend of THIS render loop; the tiled-output spill to disk and
        // the planar-mosaic blender path remain CPU/storage-side.
        // GPU blend eligibility (u8 path): default-recipe fusion renders run the
        // pinned-port multi-res fusion kernels (`aurastitch_gpu::fusion_multires`,
        // see `fusion_gpu_parity`); fusion-off multiband renders keep the seam
        // multiband kernels. The `ExposureWeighted` fusion arm stays on the
        // CPU reference blend (no GPU kernel — the refusal is deliberate and
        // recorded), as does every non-multiband blend mode without fusion.
        let fusion_gpu_parity = params.fusion_gpu_parity();
        let multiband = matches!(
            effective_blend,
            BlendMode::Multiband
                | BlendMode::MultibandShadowLimit
                | BlendMode::MultibandLowTexture { .. }
        );
        let gpu_blend_eligible =
            params.gpu && !self.wide && (fusion_multires || (multiband && fusion_gpu_parity));
        // A multi-worker tile pool blends on the CPU (2026-12-09): every GPU
        // blend call holds the one GPU mutex, so the device serializes the
        // tiles the workers would blend side by side, and since the pyramid
        // kernel rewrites the CPU pool outruns it on every scorecard set
        // (M1, 6 workers, cold export: VV-013 5.0 s CPU vs 6.3 s GPU-prefer,
        // VV-024 9.7 vs 13.2 s, VV-017 13.1 vs 18.1 s, Malaga 2.15 vs 2.30 s).
        // A single-worker render (strict-cancel callers) keeps the GPU blend.
        let gpu_blend_pool_workers = self.tiles.workers;
        let gpu_blend_supported = gpu_blend_eligible && gpu_blend_pool_workers == 1;
        if let Some(diag) = self.diagnostics.as_deref_mut() {
            let mut b = GpuBlendDiagnostics {
                requested: params.gpu,
                supported: gpu_blend_eligible,
                requested_device_id: params.gpu_device_id.clone(),
                // The fusion stage runs the fixed 3-band pinned pyramid — the
                // blend-mode multiband level count is meaningless for it.
                multiband_levels: (!fusion_multires && multiband).then_some(levels),
                fusion_multires,
                ..Default::default()
            };
            if gpu_blend_eligible && !gpu_blend_supported {
                b.fallback_reason = Some(format!(
                    "gpu blend skipped: the {gpu_blend_pool_workers}-worker CPU tile pool \
                 outruns the serialized GPU blend"
                ));
            } else if params.gpu && !gpu_blend_supported {
                b.fallback_reason = Some(if fusion_gpu_parity {
                    "gpu blend unsupported: effective blend mode is feather (zero-overlap policy)"
                        .to_string()
                } else {
                    // NOTE: must contain the phrase "exposure fusion" — the
                    // gpu_parity refusal gate asserts on it.
                    "gpu blend unsupported: the ptgui12 exposure fusion algorithm stays on \
                 the CPU reference blend (no GPU kernel)"
                        .to_string()
                });
            }
            diag.gpu_blend = Some(b);
        }

        #[cfg(feature = "gpu")]
        if gpu_blend_supported {
            // Score planes are precomputed per tile on the CPU (the fusion
            // score for the selected algorithm — the default recipe or `ExposureWeighted`)
            // and fed to the GPU blender as extra weights; the winning-source
            // image_index the CPU blender computes is not consumed by any
            // render path, so the GPU tile carries rgba only.
            let (max_work_w, max_work_h) = self.tiles.max_work;
            let res = PhaseEGpuBlend::new(
                params.gpu_device_id.as_deref(),
                self.prepared.rots.len(),
                max_work_w,
                max_work_h,
                levels,
                fusion_multires,
            );
            match res {
                Ok(phase) => {
                    tracing::info!(
                    "gpu blend enabled (device={}, tile={}x{}, operator={}, levels={levels}, scores={})",
                    phase.info.id,
                    max_work_w,
                    max_work_h,
                    if fusion_multires { "fusion-multires" } else { "multiband" },
                    params.exposure_fusion
                );
                    if let Some(diag) = self.diagnostics.as_deref_mut() {
                        if let Some(b) = diag.gpu_blend.as_mut() {
                            b.enabled = true;
                            b.selected_device_id = Some(phase.info.id.clone());
                            b.selected_device_name = Some(phase.info.name.clone());
                            b.selected_backend = Some(phase.info.backend.clone());
                            b.max_work_tile = Some((max_work_w, max_work_h));
                            b.fallback_reason = None;
                        }
                    }
                    self.stages.blend = Some(phase);
                }
                Err(e) => {
                    tracing::warn!("gpu blend init failed; blending on CPU: {e:#}");
                    if let Some(diag) = self.diagnostics.as_deref_mut() {
                        if let Some(b) = diag.gpu_blend.as_mut() {
                            b.fallback_reason = Some(format!("gpu blend init failed: {e:#}"));
                        }
                    }
                }
            }
        }
        #[cfg(not(feature = "gpu"))]
        if gpu_blend_supported {
            tracing::warn!(
                "--gpu on requested, but this build lacks `aurastitch-core/gpu`; blend on CPU"
            );
            if let Some(diag) = self.diagnostics.as_deref_mut() {
                if let Some(b) = diag.gpu_blend.as_mut() {
                    b.fallback_reason =
                        Some("gpu blend: feature not enabled in this build".to_string());
                }
            }
        }
    }

    pub(super) fn pixel_stages(&mut self) {
        let RenderInputs { params, .. } = *self.inputs;
        // ---- GPU post-blend pixel stages (u8 path): fill / tonemap / dither ----
        //
        // u8-only by design (see [`GpuPixelStageDiagnostics`]): fill diffusion and
        // tonemap are near-exact vs the CPU but not byte-exact, so the 16-bit /
        // float inners (which keep byte-exact CPU contracts, rgb16 gates assert
        // EXACT) stay CPU; ordered-Bayer dither exists only on this path (16-bit /
        // f32 outputs are never dithered), Floyd–Steinberg stays CPU (sequential
        // error diffusion cannot hold the byte goldens under parallel reordering).
        // Each applicable stage counts tiles independently; a stage failure falls
        // back to its CPU call for this tile and disables the stage for the rest
        // of the render, mirroring the blend stage's disable-on-failure.
        // 8-bit output only: the wide outputs keep exact CPU pixel stages.
        let gpu_pixel_requested = params.gpu && !self.wide;
        let gpu_fill_applicable = params.hole_fill.mode != crate::fill::HoleFillMode::Off;
        let gpu_tonemap_applicable = params.tonemap.is_some();
        let gpu_dither_applicable = params.dither == crate::dither::DitherMode::OrderedBayer8;
        // Fused encode+quantize eligibility (ADR-0029 v2): the threshold-table
        // encode bakes in the output OETF and assumes the working-to-output
        // chain is view=None + BT.709 primaries (the CPU paths the tables were
        // built for); FS dither stays CPU (serial). Owner decision, 2026-10-14:
        // no tonemap/Bayer requirement — when the config qualifies, the fused
        // kernel replaces the separable tonemap dispatch (if any) + the CPU
        // per-pixel encode loop + the Bayer dispatch (if any) per tile, INCLUDING
        // the default render (no tonemap, dither Off), where it runs as a pure
        // encode+quantize stage: `tm_enabled=false` is the kernel's identity
        // representation and the table's Off row reproduces the CPU
        // round-to-nearest byte (both byte-exact-pinned in the kernel gates), so
        // the ±1-of-CPU envelope is unchanged. The config check is
        // feature-independent so the always-recorded telemetry slot carries the
        // same `supported` semantics in both builds.
        let fused_config_eligible = params.view_transform == crate::color::ViewTransform::None
            && params.color_policy.output_primaries == crate::color::spaces::OutputPrimaries::Bt709
            && matches!(
                params.dither,
                crate::dither::DitherMode::Off | crate::dither::DitherMode::OrderedBayer8
            );
        #[cfg(feature = "gpu")]
        {
            self.stages.fused_applicable = fused_config_eligible;
        }
        // Which table-eligibility condition failed (telemetry reason; only read
        // when `!fused_config_eligible`, so the catch-all arm is unreachable in
        // practice and exists to keep the value total).
        let fused_unsupported_reason: &str =
            if params.dither == crate::dither::DitherMode::FloydSteinberg {
                "gpu fused encode unsupported: FloydSteinberg dither stays CPU (serial)"
            } else if params.view_transform != crate::color::ViewTransform::None {
                "gpu fused encode unsupported: view transform is not None"
            } else if params.color_policy.output_primaries
                != crate::color::spaces::OutputPrimaries::Bt709
            {
                "gpu fused encode unsupported: output primaries are not BT.709"
            } else {
                "gpu fused encode unsupported"
            };
        #[cfg(feature = "gpu")]
        // The runner (and its threshold table + pipeline) is built only when the
        // config is table-eligible; `None` keeps ineligible configs (e.g.
        // FloydSteinberg, non-None view transforms) from compiling an unused
        // fused stage — "runner present" then stays honest in the telemetry.
        let fused_encoding = if fused_config_eligible {
            Some(
                aurastitch_gpu::render_kernels::fused_pixel::encoding_discriminant(
                    params.color_policy.output == crate::color::OutputEncoding::SRGB,
                ),
            )
        } else {
            None
        };

        if let Some(diag) = self.diagnostics.as_deref_mut() {
            let requested = params.gpu;
            for (slot, applicable, unsupported_msg) in [
                (
                    &mut diag.gpu_fill,
                    gpu_fill_applicable,
                    "gpu fill unsupported: hole_fill mode is off",
                ),
                (
                    &mut diag.gpu_tonemap,
                    gpu_tonemap_applicable,
                    "gpu tonemap unsupported: tonemap params are not set",
                ),
                (
                    &mut diag.gpu_dither,
                    gpu_dither_applicable,
                    "gpu dither unsupported: dither mode is not OrderedBayer8",
                ),
                (
                    &mut diag.gpu_fused,
                    fused_config_eligible,
                    fused_unsupported_reason,
                ),
            ] {
                // `supported` mirrors the blend contract (structural possibility):
                // the stage is feature-available on this path whenever the GPU is
                // requested AND its configuration gives it work at all; per-tile
                // workload (holes in range) is reflected in used/tiles_* instead.
                // Always recorded (like gpu_blend), with the inapplicable reason
                // when a requested stage has no work by configuration.
                let mut stage = GpuPixelStageDiagnostics {
                    requested,
                    supported: requested && applicable,
                    requested_device_id: params.gpu_device_id.clone(),
                    ..Default::default()
                };
                if requested && !applicable {
                    stage.fallback_reason = Some(unsupported_msg.to_string());
                }
                *slot = Some(stage);
            }
        }

        #[cfg(feature = "gpu")]
        if gpu_pixel_requested
            && (gpu_fill_applicable
                || gpu_tonemap_applicable
                || gpu_dither_applicable
                || fused_config_eligible)
        {
            match PhaseEGpuPixelStages::new(
                params.gpu_device_id.as_deref(),
                gpu_fill_applicable,
                gpu_tonemap_applicable,
                gpu_dither_applicable,
                fused_encoding,
            ) {
                Ok((phase, stage_errors)) => {
                    for (stage, err) in &stage_errors {
                        tracing::warn!("gpu {stage} init failed; stage on CPU: {err}");
                        if let Some(diag) = self.diagnostics.as_deref_mut() {
                            // The fused kernel's init failure is recorded on the
                            // dedicated fused slot (the separable stages that may
                            // keep covering the tonemap/dither work keep their own
                            // telemetry; their `fused` markers simply stay false).
                            let slot = match *stage {
                                "fill" => &mut diag.gpu_fill,
                                "tonemap" => &mut diag.gpu_tonemap,
                                "fused" => &mut diag.gpu_fused,
                                _ => &mut diag.gpu_dither,
                            };
                            if let Some(s) = slot.as_mut() {
                                s.fallback_reason = Some(format!("gpu {stage} init failed: {err}"));
                            }
                        }
                    }
                    if phase.fill.is_some()
                        || phase.tonemap.is_some()
                        || phase.dither.is_some()
                        || phase.fused.is_some()
                    {
                        tracing::info!(
                        "gpu pixel stages enabled (device={}, fill={} tonemap={} dither={} fused={})",
                        phase.info.id,
                        phase.fill.is_some(),
                        phase.tonemap.is_some(),
                        phase.dither.is_some(),
                        phase.fused.is_some()
                    );
                        if let Some(diag) = self.diagnostics.as_deref_mut() {
                            for (slot, runner_present) in [
                                (&mut diag.gpu_fill, phase.fill.is_some()),
                                (&mut diag.gpu_tonemap, phase.tonemap.is_some()),
                                (&mut diag.gpu_dither, phase.dither.is_some()),
                            ] {
                                if let Some(s) = slot.as_mut().filter(|_| runner_present) {
                                    s.enabled = true;
                                    s.selected_device_id = Some(phase.info.id.clone());
                                    s.selected_device_name = Some(phase.info.name.clone());
                                    s.selected_backend = Some(phase.info.backend.clone());
                                    s.fallback_reason = None;
                                }
                            }
                            // The dedicated fused slot: enabled ⇒ fused (the stage
                            // only exists as the fused kernel).
                            if let Some(s) =
                                diag.gpu_fused.as_mut().filter(|_| phase.fused.is_some())
                            {
                                s.enabled = true;
                                s.fused = true;
                                s.selected_device_id = Some(phase.info.id.clone());
                                s.selected_device_name = Some(phase.info.name.clone());
                                s.selected_backend = Some(phase.info.backend.clone());
                                s.fallback_reason = None;
                            }
                        }
                        self.stages.pixel = Some(phase);
                    } else {
                        // Every requested runner failed to build: drop the phase
                        // entirely (the device itself is likely unusable).
                        if let Some(diag) = self.diagnostics.as_deref_mut() {
                            for slot in [
                                &mut diag.gpu_fill,
                                &mut diag.gpu_tonemap,
                                &mut diag.gpu_dither,
                                &mut diag.gpu_fused,
                            ] {
                                if let Some(s) = slot.as_mut() {
                                    if s.fallback_reason.is_none() {
                                        s.fallback_reason =
                                            Some("gpu pixel stage init failed".to_string());
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!("gpu pixel stages init failed; stages on CPU: {e:#}");
                    if let Some(diag) = self.diagnostics.as_deref_mut() {
                        for slot in [
                            &mut diag.gpu_fill,
                            &mut diag.gpu_tonemap,
                            &mut diag.gpu_dither,
                            &mut diag.gpu_fused,
                        ] {
                            if let Some(s) = slot.as_mut() {
                                s.fallback_reason =
                                    Some(format!("gpu pixel stages init failed: {e:#}"));
                            }
                        }
                    }
                }
            }
        }
        #[cfg(not(feature = "gpu"))]
        if gpu_pixel_requested {
            tracing::warn!(
            "--gpu on requested, but this build lacks `aurastitch-core/gpu`; pixel stages on CPU"
        );
            if let Some(diag) = self.diagnostics.as_deref_mut() {
                for (slot, applicable, name) in [
                    (&mut diag.gpu_fill, gpu_fill_applicable, "fill"),
                    (&mut diag.gpu_tonemap, gpu_tonemap_applicable, "tonemap"),
                    (&mut diag.gpu_dither, gpu_dither_applicable, "dither"),
                    (&mut diag.gpu_fused, fused_config_eligible, "fused"),
                ] {
                    if applicable {
                        if let Some(s) = slot.as_mut() {
                            s.fallback_reason =
                                Some(format!("gpu {name}: feature not enabled in this build"));
                        }
                    }
                }
            }
        }
    }

    /// Only for renders that [`decide_gpu_warp`] accepts.
    #[cfg(feature = "gpu")]
    pub(super) fn warp(&mut self) {
        let RenderInputs { images, params, .. } = *self.inputs;
        let (max_work_w, max_work_h) = self.tiles.max_work;
        let dims = &self.prepared.dims;
        let n = self.prepared.rots.len();
        // GPU upload still needs 8-bit buffers; the wide-source guard in
        // `decide_gpu_warp` guarantees the conversion is lossless (8-bit inputs).
        let rgba: Vec<image::RgbaImage> = images.iter().map(|i| i.to_rgba8()).collect();
        let Some(PackedWarpInputs {
            precomp,
            masks_u8,
            cached_inputs_bytes,
            worst_streaming_input_bytes,
        }) = self.pack_warp_inputs()
        else {
            return;
        };
        if let Some(diag) = self.diagnostics.as_deref_mut() {
            if let Some(g) = diag.gpu_warp.as_mut() {
                g.cached_inputs_bytes = cached_inputs_bytes;
                g.worst_streaming_input_bytes = worst_streaming_input_bytes;
            }
        }

        let requested_pixels = max_work_w.saturating_mul(max_work_h);

        let decision =
            crate::render::plan_gpu_warp_vram_budget(crate::render::GpuWarpVramBudgetRequest {
                cap_bytes: params.vram_cap_bytes,
                overhead_bytes: 16 * 1024 * 1024,
                cached_inputs_bytes,
                worst_streaming_input_bytes,
                // Conservative headroom for non-pixel buffers.
                per_dispatch_fixed_bytes: 1024 * 1024,
                // Output buffer + readback buffer: vec4<f32> each.
                per_pixel_bytes: 32,
                requested_pixels,
            });

        if !decision.within_budget {
            tracing::warn!(
                "gpu warp VRAM cap too small (cap={:?} bytes, need~{} bytes for 1px dispatch); using CPU",
                decision.cap_bytes,
                decision.estimated_peak_bytes
            );
            if let Some(diag) = self.diagnostics.as_deref_mut() {
                if let Some(g) = diag.gpu_warp.as_mut() {
                    g.vram_decision = Some(decision);
                    g.fallback_reason = Some("gpu warp disabled: VRAM cap too small".to_string());
                }
            }
            return;
        }
        let max_dispatch_pixels = if decision.cap_bytes.is_some() {
            decision.max_dispatch_pixels.max(1)
        } else {
            u32::MAX
        };

        if let Some(diag) = self.diagnostics.as_deref_mut() {
            if let Some(g) = diag.gpu_warp.as_mut() {
                g.vram_decision = Some(decision);
                g.max_dispatch_pixels = max_dispatch_pixels;
                g.requested_pixels = requested_pixels;
            }
        }

        let phase = match PhaseEGpuWarp::new(params.gpu_device_id.as_deref()) {
            Ok(ctx) => {
                let selected_device_id = ctx.info.id.clone();
                let selected_device_name = ctx.info.name.clone();
                let selected_backend = ctx.info.backend.clone();
                tracing::info!(
                    "gpu warp enabled (device={}, residency={:?}, max_dispatch_pixels={}, vram_cap_bytes={:?}, estimated_peak_bytes={})",
                    ctx.info.id,
                    decision.residency,
                    max_dispatch_pixels,
                    decision.cap_bytes,
                    decision.estimated_peak_bytes
                );
                if let Some(diag) = self.diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.enabled = true;
                        g.selected_device_id = Some(selected_device_id);
                        g.selected_device_name = Some(selected_device_name);
                        g.selected_backend = Some(selected_backend);
                        g.fallback_reason = None;
                    }
                }
                ctx
            }
            Err(e) => {
                tracing::warn!("gpu warp init failed; falling back to CPU: {e:#}");
                if let Some(diag) = self.diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.fallback_reason = Some("gpu warp init failed".to_string());
                    }
                }
                return;
            }
        };

        let mut cached_inputs = None;
        if decision.residency == crate::render::GpuWarpInputResidency::CacheAll {
            let mut cached = Vec::with_capacity(n);
            for i in 0..n {
                let (mask_w, mask_h, mask_u8) = &masks_u8[i];
                let (img_w, img_h) = dims[i];
                let res = phase.sampler.upload_rgba8_with_mask(
                    img_w,
                    img_h,
                    rgba[i].as_raw(),
                    precomp.input_decode,
                    *mask_w,
                    *mask_h,
                    mask_u8.as_slice(),
                );
                match res {
                    Ok(inp) => cached.push(inp),
                    Err(e) => {
                        tracing::warn!(
                            "gpu warp input upload failed for image {i}; using CPU: {e:#}"
                        );
                        if let Some(diag) = self.diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.fallback_reason =
                                    Some("gpu warp input upload failed".to_string());
                            }
                        }
                        return;
                    }
                }
            }
            cached_inputs = Some(cached);
        }
        self.stages.warp = Some(GpuWarpStage {
            phase,
            precomp,
            cached_inputs,
            masks_u8,
            rgba,
            max_dispatch_pixels,
            parity_checked: false,
        });
    }

    /// `None` (with the reason recorded) when an image does not suit the GPU.
    #[cfg(feature = "gpu")]
    fn pack_warp_inputs(&mut self) -> Option<PackedWarpInputs> {
        let RenderInputs {
            cameras,
            masks,
            params,
            seam,
            vignetting,
            ..
        } = *self.inputs;
        let PreparedSources {
            rots, dims, gains, ..
        } = self.prepared;
        let effective_seam = self.blend.effective_seam;
        let n = rots.len();
        let input_decode = match params.color_policy.input_decode {
            crate::color::InputDecodePolicy::AssumeSRGB => {
                aurastitch_gpu::warp::InputDecode::AssumeSRGB
            }
            crate::color::InputDecodePolicy::AssumeLinear => {
                aurastitch_gpu::warp::InputDecode::AssumeLinear
            }
        };

        let use_feather = effective_seam == SeamEnable::Off || seam.is_none();

        let mut lens = Vec::with_capacity(n);
        let mut r_cw = Vec::with_capacity(n);
        let mut gain = Vec::with_capacity(n);
        let mut vig = Vec::with_capacity(n);
        let mut masks_u8 = Vec::with_capacity(n);

        let mut cached_inputs_bytes = 0u64;
        let mut worst_streaming_input_bytes = 0u64;

        for i in 0..n {
            let (img_w, img_h) = dims[i];
            let Some(l) = camera_lens_to_gpu(&cameras[i], img_w, img_h) else {
                tracing::warn!(
                    "gpu warp unsupported for image {i}: cannot convert lens params; using CPU"
                );
                if let Some(diag) = self.diagnostics.as_deref_mut() {
                    if let Some(g) = diag.gpu_warp.as_mut() {
                        g.fallback_reason =
                            Some("gpu warp unsupported: lens params conversion failed".to_string());
                    }
                }
                return None;
            };
            lens.push(l);

            let r_cw_f = rots[i].transpose();
            r_cw.push([
                [
                    r_cw_f[(0, 0)] as f32,
                    r_cw_f[(0, 1)] as f32,
                    r_cw_f[(0, 2)] as f32,
                ],
                [
                    r_cw_f[(1, 0)] as f32,
                    r_cw_f[(1, 1)] as f32,
                    r_cw_f[(1, 2)] as f32,
                ],
                [
                    r_cw_f[(2, 0)] as f32,
                    r_cw_f[(2, 1)] as f32,
                    r_cw_f[(2, 2)] as f32,
                ],
            ]);

            // Only 8-bit sources reach the GPU warp, and those clip at white.
            gain.push(SampleGain::new(gains, i, true));

            // CPU path skips disabled vignetting entirely (`apply_vignetting_correction`
            // returns early); GPU must match or parity drifts between --gpu off/prefer.
            let (v_b, v_rmax, v_strength, v_terms) = if let Some(v_res) = vignetting {
                if let Some(p) = v_res.vignetting_for_image(i) {
                    if p.enabled {
                        (
                            [p.b1 as f32, p.b2 as f32, p.b3 as f32],
                            calculate_v_rmax(&cameras[i], img_w, img_h),
                            p.strength,
                            p.terms as u32,
                        )
                    } else {
                        ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
                    }
                } else {
                    ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
                }
            } else {
                ([0.0, 0.0, 0.0], 1.0, 1.0, 0u32)
            };
            vig.push((v_b, v_rmax, v_strength, v_terms));

            let (mask_w, mask_h, mask_u8): (u32, u32, Vec<u8>) = if params.mask_behavior
                == MaskBehavior::Transparent
            {
                if let Some(mask) = masks.get(&(i as u32)) {
                    if mask.width != img_w || mask.height != img_h {
                        tracing::warn!(
                                "mask for image {i} has wrong dimensions: {}x{} expected {img_w}x{img_h}; using CPU",
                                mask.width,
                                mask.height
                            );
                        if let Some(diag) = self.diagnostics.as_deref_mut() {
                            if let Some(g) = diag.gpu_warp.as_mut() {
                                g.fallback_reason = Some(
                                    "gpu warp unsupported: mask dimensions mismatch".to_string(),
                                );
                            }
                        }
                        return None;
                    }
                    let px = (img_w as usize) * (img_h as usize);
                    let mut u8m = vec![0u8; px];
                    for (p, u8m_p) in u8m.iter_mut().enumerate() {
                        *u8m_p = 255u8.wrapping_sub(mask.values[p * 3]);
                    }
                    (img_w, img_h, u8m)
                } else {
                    (1, 1, vec![255u8])
                }
            } else {
                // SeamOnly: do not apply the exclude mask during warp/blend weighting.
                (1, 1, vec![255u8])
            };
            masks_u8.push((mask_w, mask_h, mask_u8));

            let src_bytes = (img_w as u64)
                .saturating_mul(img_h as u64)
                .saturating_mul(4);
            let mask_bytes = (mask_w as u64).saturating_mul(mask_h as u64);
            cached_inputs_bytes = cached_inputs_bytes
                .saturating_add(src_bytes)
                .saturating_add(mask_bytes);
            worst_streaming_input_bytes =
                worst_streaming_input_bytes.max(src_bytes.saturating_add(mask_bytes));
        }
        Some(PackedWarpInputs {
            precomp: GpuWarpPrecomp {
                input_decode,
                use_feather,
                lens,
                r_cw,
                gain,
                vig,
            },
            masks_u8,
            cached_inputs_bytes,
            worst_streaming_input_bytes,
        })
    }
}
