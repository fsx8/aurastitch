//! GPU runners of a render and the state its tiles share.

#[cfg(feature = "gpu")]
use crate::photometric::clip::SampleGain;

use super::diagnostics::QualityRenderDiagnostics;

#[cfg(feature = "gpu")]
pub(super) struct PhaseEGpuWarp {
    pub(super) sampler: aurastitch_gpu::warp::WarpSampler,
    pub(super) info: aurastitch_gpu::wgpu_device::DeviceInfo,
}

#[cfg(feature = "gpu")]
impl PhaseEGpuWarp {
    pub(super) fn new(preferred_device_id: Option<&str>) -> anyhow::Result<Self> {
        let (device, queue, info) = pollster::block_on(
            aurastitch_gpu::wgpu_device::request_device(preferred_device_id),
        )?;
        Ok(Self {
            sampler: aurastitch_gpu::warp::WarpSampler::new(device, queue)?,
            info,
        })
    }
}

/// GPU multiband/fusion blend stage (per-work-tile). Owns its own
/// device/queue — blend support is independent of warp support
/// (projection/mask conditions), so a shared device would couple two
/// unrelated fallback decisions. Which blender runs is decided by the
/// render's fusion recipe: the pinned multi-res fusion operator
/// (`fusion_multires`, fixed 3 bands, always score-capable) for default
/// fusion renders, the seam-multiband operator for fusion-off multiband
/// renders.
#[cfg(feature = "gpu")]
pub(super) struct PhaseEGpuBlend {
    blender: PhaseEBlender,
    pub(super) info: aurastitch_gpu::wgpu_device::DeviceInfo,
}

#[cfg(feature = "gpu")]
enum PhaseEBlender {
    Multiband(Box<aurastitch_gpu::blend::GpuMultiBandBlender>),
    Fusion(Box<aurastitch_gpu::fusion_multires::GpuFusionMultiResBlender>),
}

#[cfg(feature = "gpu")]
impl PhaseEGpuBlend {
    pub(super) fn new(
        preferred_device_id: Option<&str>,
        n: usize,
        max_work_w: u32,
        max_work_h: u32,
        levels: u32,
        fusion_multires: bool,
    ) -> anyhow::Result<Self> {
        let (device, queue, info) = pollster::block_on(
            aurastitch_gpu::wgpu_device::request_device(preferred_device_id),
        )?;
        // Score planes: the fusion stage always prepares them (the recipe's
        // scores feed the alpha); the multiband arm never does (fusion
        // renders are refused by the gate, so a multiband blender only ever
        // sees fusion-off work).
        let blender = if fusion_multires {
            let mut b = aurastitch_gpu::fusion_multires::GpuFusionMultiResBlender::new(
                device.clone(),
                queue.clone(),
            )?;
            // The pinned pyramid is FIXED at 3 bands — the `levels` arg (the
            // blend-mode multiband level count) is meaningless for it.
            b.ensure_capacity(n, max_work_w, max_work_h)?;
            PhaseEBlender::Fusion(Box::new(b))
        } else {
            let mut b =
                aurastitch_gpu::blend::GpuMultiBandBlender::new(device.clone(), queue.clone())?;
            b.ensure_capacity(n, max_work_w, max_work_h, levels, false)?;
            PhaseEBlender::Multiband(Box::new(b))
        };
        Ok(Self { blender, info })
    }

    /// Per-tile blend dispatch (raw weights + CPU-precomputed scores +
    /// feather radius; both blenders consume the same prepared-inputs
    /// contract: scores from RAW weights, blending on SOFTENED weights).
    pub(super) fn blend_tile_prepared(
        &mut self,
        inputs: &aurastitch_gpu::blend::PreparedTileInputs,
    ) -> anyhow::Result<Vec<f32>> {
        match &mut self.blender {
            PhaseEBlender::Multiband(b) => b.blend_tile_prepared(inputs),
            PhaseEBlender::Fusion(b) => b.blend_tile_prepared(inputs),
        }
    }
}

/// GPU post-blend pixel stages (u8 output path): hole-fill diffusion, tonemap
/// and ordered-Bayer dither, each mirroring its CPU reference op-for-op
/// (`aurastitch_gpu::render_kernels::*`; ADR-0026/0027 parity discipline).
///
/// Device sharing decision (ADR note, 2026-10-13): the three runners share
/// ONE device request. Unlike warp/blend — whose support conditions are
/// independent of each other (projection/mask semantics vs blend mode), the
/// reason each of those kept its own handle — these three stages key off the
/// same `params.gpu` gate and the same u8 render scope, so a single
/// `request_device` is one less adapter enumeration + device init per render
/// with no support decision coupled to it. Fallback stays per-stage: every
/// runner owns its pipelines on the shared device and its `Err` path only
/// disables that one stage for the remainder of the render (device loss is
/// the only shared failure, and it disables every GPU stage anyway).
///
/// Unlike the blend stage there is no `ensure_capacity` to pre-plan: the
/// three runners allocate their per-tile buffers per dispatch and guard the
/// dispatch shape internally (they return `Err` for over-limit tiles, which
/// routes to the CPU fallback), so the per-stage phase struct carries only
/// the runners plus the shared `DeviceInfo` for telemetry.
#[cfg(feature = "gpu")]
pub(super) struct PhaseEGpuPixelStages {
    pub(super) fill: Option<aurastitch_gpu::render_kernels::fill_diffuse::FillDiffusion>,
    pub(super) tonemap: Option<aurastitch_gpu::render_kernels::tonemap::Tonemap>,
    pub(super) dither: Option<aurastitch_gpu::render_kernels::dither_bayer::DitherBayer>,
    /// Fused tonemap+encode+dither kernel (ADR-0029 v2 fast-follow): one
    /// dispatch replaces the separable tonemap dispatch + the CPU per-pixel
    /// encode loop + the ordered-Bayer dither dispatch on this u8 path. The
    /// encode half is byte-exact by construction (inverse threshold tables,
    /// `render_kernels::encode_srgb`); the tonemap half carries the
    /// separable tonemap kernel's documented bound. Per-render gates: the
    /// encode config must be table-supported (ViewTransform::None + BT.709
    /// primaries, Off/OrderedBayer8 dither) — otherwise `None` and the
    /// separable stages run exactly as before.
    ///
    /// Owner decision, 2026-10-14: the gate no longer requires the tonemap
    /// or the ordered-Bayer stage to be configured — the fused kernel also
    /// serves the DEFAULT render (no tonemap, dither Off) as a pure
    /// encode+quantize stage (`tm_enabled=false` is the kernel's identity
    /// representation, byte-exact-pinned in the kernel gates; the table's
    /// Off row reproduces the CPU round-to-nearest byte, exhaustively
    /// sweep-proven 0-flip). The encode therefore adds zero flips to the
    /// documented ±1-of-CPU u8 envelope, which stays dominated by the warp
    /// stage's hardware-sRGB decode and the blend stage's f32 accumulation;
    /// `--gpu off` never touches this path and keeps historical bytes.
    /// Floyd–Steinberg still routes the dither stage CPU and never takes the
    /// fused path.
    pub(super) fused: Option<aurastitch_gpu::render_kernels::fused_pixel::FusedPixelEncode>,
    pub(super) info: aurastitch_gpu::wgpu_device::DeviceInfo,
}

#[cfg(feature = "gpu")]
impl PhaseEGpuPixelStages {
    /// Build every requested stage's runner on one shared device. A runner
    /// that fails to build records `(stage, reason)` and stays `None`
    /// (per-stage fallback) without killing the others; only a failed device
    /// request is fatal for the whole phase.
    pub(super) fn new(
        preferred_device_id: Option<&str>,
        want_fill: bool,
        want_tonemap: bool,
        want_dither: bool,
        want_fused_encoding: Option<u32>,
    ) -> anyhow::Result<(Self, Vec<(&'static str, String)>)> {
        let (device, queue, info) = pollster::block_on(
            aurastitch_gpu::wgpu_device::request_device(preferred_device_id),
        )?;
        let mut stage_errors = Vec::new();
        let fill = if want_fill {
            match aurastitch_gpu::render_kernels::fill_diffuse::FillDiffusion::new(
                device.clone(),
                queue.clone(),
            ) {
                Ok(r) => Some(r),
                Err(e) => {
                    stage_errors.push(("fill", format!("{e:#}")));
                    None
                }
            }
        } else {
            None
        };
        let tonemap = if want_tonemap {
            match aurastitch_gpu::render_kernels::tonemap::Tonemap::new(
                device.clone(),
                queue.clone(),
            ) {
                Ok(r) => Some(r),
                Err(e) => {
                    stage_errors.push(("tonemap", format!("{e:#}")));
                    None
                }
            }
        } else {
            None
        };
        let dither = if want_dither {
            match aurastitch_gpu::render_kernels::dither_bayer::DitherBayer::new(
                device.clone(),
                queue.clone(),
            ) {
                Ok(r) => Some(r),
                Err(e) => {
                    stage_errors.push(("dither", format!("{e:#}")));
                    None
                }
            }
        } else {
            None
        };
        let fused = match want_fused_encoding {
            Some(encoding) => {
                match aurastitch_gpu::render_kernels::fused_pixel::FusedPixelEncode::new(
                    device.clone(),
                    queue.clone(),
                    encoding,
                ) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        stage_errors.push(("fused", format!("{e:#}")));
                        None
                    }
                }
            }
            None => None,
        };
        Ok((
            Self {
                fill,
                tonemap,
                dither,
                fused,
                info,
            },
            stage_errors,
        ))
    }
}

/// Map the (already-sanitized, see below) CPU tonemap config plus the
/// application mode to the kernel's C-layout parameter block. Sanitization
/// stays on the CPU (`ToneMapParams::sanitized()`), matching the CPU call
/// site which sanitizes per call inside `apply_tonemap_to_pixel_with_mode`.
#[cfg(feature = "gpu")]
pub(super) fn tonemap_params_gpu(
    tm: &crate::hdr::ToneMapParams,
    mode: crate::hdr::ToneMapApplicationMode,
) -> aurastitch_gpu::render_kernels::tonemap::TonemapParamsGpu {
    use aurastitch_gpu::render_kernels::tonemap as tk;
    let operator = match tm.operator {
        crate::hdr::ToneMapOperator::Classic => tk::OPERATOR_CLASSIC,
        crate::hdr::ToneMapOperator::ExtendedReinhard => tk::OPERATOR_EXTENDED_REINHARD,
        crate::hdr::ToneMapOperator::FilmicHable => tk::OPERATOR_FILMIC_HABLE,
    };
    let mode_u32 = match mode {
        crate::hdr::ToneMapApplicationMode::Full => tk::MODE_FULL,
        crate::hdr::ToneMapApplicationMode::ExposureOnly => tk::MODE_EXPOSURE_ONLY,
    };
    tk::TonemapParamsGpu {
        exposure: tm.exposure,
        contrast: tm.contrast,
        saturation: tm.saturation,
        gamma: tm.gamma,
        white_point: tm.white_point,
        operator,
        mode: mode_u32,
        // Filled in by Tonemap::apply from the buffer length / dispatch shape.
        pixel_count: 0,
        dispatch_stride: 0,
        _pad0: 0,
        _pad1: 0,
        _pad2: 0,
    }
}

/// Per-render GPU warp precomputation (lens/gain/vignette packs for the
/// sampler uploads). Moved to module scope (2026-12-03 render-speed work) so
/// the per-tile bundle (`GpuTileBundle`) can reference it.
#[cfg(feature = "gpu")]
pub(super) struct GpuWarpPrecomp {
    pub(super) input_decode: aurastitch_gpu::warp::InputDecode,
    pub(super) use_feather: bool,
    pub(super) lens: Vec<aurastitch_gpu::warp::LensRadtanParamsF32>,
    pub(super) r_cw: Vec<[[f32; 3]; 3]>,
    pub(super) gain: Vec<SampleGain>,
    pub(super) vig: Vec<([f32; 3], f32, f32, u32)>,
}

/// The running GPU warp with its uploads.
#[cfg(feature = "gpu")]
pub(super) struct GpuWarpStage {
    pub(super) phase: PhaseEGpuWarp,
    pub(super) precomp: GpuWarpPrecomp,
    /// All sources on the device; `None` = upload per tile.
    pub(super) cached_inputs: Option<Vec<aurastitch_gpu::warp::WarpInput>>,
    /// 8-bit weights of the exclusion masks, `(width, height, values)`.
    pub(super) masks_u8: Vec<(u32, u32, Vec<u8>)>,
    pub(super) rgba: Vec<image::RgbaImage>,
    pub(super) max_dispatch_pixels: u32,
    pub(super) parity_checked: bool,
}

/// The GPU stages a render has started, with what they keep between tiles.
/// Without the `gpu` feature there are none.
#[derive(Default)]
pub(super) struct GpuStages {
    #[cfg(feature = "gpu")]
    pub(super) warp: Option<GpuWarpStage>,
    #[cfg(feature = "gpu")]
    pub(super) blend: Option<PhaseEGpuBlend>,
    #[cfg(feature = "gpu")]
    pub(super) pixel: Option<PhaseEGpuPixelStages>,
    /// The output encoding suits the fused encode kernel.
    #[cfg(feature = "gpu")]
    pub(super) fused_applicable: bool,
}

impl GpuStages {
    /// The state behind one mutex for the tile loop, if any stage runs; the
    /// tile body locks it only around each GPU stage.
    pub(super) fn share<'a, 'd>(
        &'a mut self,
        diag: &'a mut Option<&'d mut QualityRenderDiagnostics>,
    ) -> Option<GpuShared<'a, 'd>> {
        #[cfg(feature = "gpu")]
        return (self.warp.is_some() || self.blend.is_some() || self.pixel.is_some()).then(|| {
            std::sync::Mutex::new(GpuTileBundle {
                stages: self,
                diag,
                failed: false,
            })
        });
        #[cfg(not(feature = "gpu"))]
        {
            let _ = diag;
            None
        }
    }
}

/// The per-render mutable GPU state the tile body touches. Both tile drivers
/// share it behind one mutex (`GpuShared`); the tile body locks it only
/// around each GPU stage, so CPU work stays parallel. `failed` records any
/// GPU stage failure: the worker pool then re-renders every tile on the CPU
/// so no output depends on which tiles ran before the failure (ADR-0038
/// addendum 2026-12-07); the sequential loop keeps its historical per-tile
/// fallback.
#[cfg(feature = "gpu")]
pub(super) struct GpuTileBundle<'a, 'd> {
    pub(super) stages: &'a mut GpuStages,
    pub(super) diag: &'a mut Option<&'d mut QualityRenderDiagnostics>,
    /// Set when any GPU stage fails on a tile (see the struct docs).
    pub(super) failed: bool,
}

/// After a GPU stage failed inside the worker pool every tile is rendered
/// again on the CPU (ADR-0038 addendum 2026-12-07): the per-tile GPU
/// counters of the abandoned pass no longer describe the output, so they are
/// cleared (the fallback reasons stay and a pool-rerun note is added).
#[cfg(feature = "gpu")]
pub(super) fn reset_gpu_tile_counters_for_cpu_rerun(d: &mut QualityRenderDiagnostics) {
    const NOTE: &str =
        "a gpu stage failed during the parallel render; every tile was rendered again on the CPU";
    if let Some(w) = d.gpu_warp.as_mut() {
        w.used = false;
        w.fallback_reason.get_or_insert_with(|| NOTE.to_string());
    }
    if let Some(b) = d.gpu_blend.as_mut() {
        b.used = false;
        b.tiles_gpu = 0;
        b.tiles_cpu = 0;
        b.fallback_reason.get_or_insert_with(|| NOTE.to_string());
    }
    for stage in [
        d.gpu_fill.as_mut(),
        d.gpu_tonemap.as_mut(),
        d.gpu_dither.as_mut(),
        d.gpu_fused.as_mut(),
    ]
    .into_iter()
    .flatten()
    {
        stage.used = false;
        stage.tiles_gpu = 0;
        stage.tiles_cpu = 0;
        stage.fused = false;
        stage
            .fallback_reason
            .get_or_insert_with(|| NOTE.to_string());
    }
}

#[cfg(feature = "gpu")]
pub(super) type GpuShared<'a, 'd> = std::sync::Mutex<GpuTileBundle<'a, 'd>>;

#[cfg(feature = "gpu")]
pub(super) fn lock_gpu<'m, 'a, 'd>(
    shared: Option<&'m GpuShared<'a, 'd>>,
) -> Option<std::sync::MutexGuard<'m, GpuTileBundle<'a, 'd>>> {
    shared.map(|m| m.lock().expect("gpu tile state mutex poisoned"))
}

/// Whether a GPU stage has failed on a tile so far.
pub(super) fn gpu_stage_failed(shared: Option<&GpuShared<'_, '_>>) -> bool {
    #[cfg(feature = "gpu")]
    return lock_gpu(shared).is_some_and(|b| b.failed);
    #[cfg(not(feature = "gpu"))]
    {
        let _ = shared;
        false
    }
}

/// Without the `gpu` feature there is no GPU state; the name keeps the
/// signatures alike.
#[cfg(not(feature = "gpu"))]
pub(super) type GpuShared<'a, 'd> = std::marker::PhantomData<(&'a (), &'d ())>;
