//! What a quality render reports about its GPU stages.

#[derive(Debug, Default, Clone)]
pub struct GpuWarpParityDiagnostics {
    pub enabled: bool,
    pub checked: bool,
    pub tripped: bool,
    pub samples: u32,
    pub max_abs: f32,
    pub mean_abs: f64,
    pub tolerance_max_abs: f32,
    pub tolerance_mean_abs: f64,
    /// Reserved for compatibility; non-opaque sources use the CPU warp.
    pub rgb_alpha_edge_skips: u32,
}

#[derive(Debug, Default, Clone)]
pub struct GpuWarpDiagnostics {
    pub requested: bool,
    pub supported: bool,
    pub enabled: bool,
    pub used: bool,
    pub requested_device_id: Option<String>,
    pub selected_device_id: Option<String>,
    pub selected_device_name: Option<String>,
    pub selected_backend: Option<String>,
    pub vram_cap_bytes: Option<u64>,
    pub cached_inputs_bytes: u64,
    pub worst_streaming_input_bytes: u64,
    pub per_dispatch_fixed_bytes: u64,
    pub per_pixel_bytes: u64,
    pub requested_pixels: u32,
    pub max_dispatch_pixels: u32,
    pub vram_decision: Option<crate::render::GpuWarpVramBudgetDecision>,
    pub parity: Option<GpuWarpParityDiagnostics>,
    pub fallback_reason: Option<String>,
}

/// Per-stage telemetry for the GPU multiband blend stage (the blend sibling
/// of [`GpuWarpDiagnostics`]; same requested/supported/enabled/used/
/// fallback_reason contract, surfaced through
/// `QualityRenderDiagnostics.gpu_blend` -> `run_report.gpu.blend`).
///
/// Parity contract (ADR note, 2026-10-13): the CPU blend accumulates the 5x5
/// convolutions and the cross-image weighted blend in f64 and stores each
/// pyramid level as f32; WGSL has no f64, so the GPU kernels accumulate in
/// f32 with identical operand pairs and tap order. This stage is therefore
/// NOT byte-exact vs the CPU blend by design: the measured kernel residual
/// is f32-accumulation noise (~1e-6 linear, kernel goldens bar 1e-3), which
/// after the u8 encode shows up as an occasional ±1 boundary flip. The
/// end-to-end u8/SSIM bounds are measured and pinned in
/// `crates/aurastitch-core/tests/gpu_parity.rs`. The 16-bit and float render
/// inners keep the byte-exact CPU blend for exactly this reason.
#[derive(Debug, Default, Clone)]
pub struct GpuBlendDiagnostics {
    pub requested: bool,
    pub supported: bool,
    pub enabled: bool,
    pub used: bool,
    pub requested_device_id: Option<String>,
    pub selected_device_id: Option<String>,
    pub selected_device_name: Option<String>,
    pub selected_backend: Option<String>,
    /// Multiband level count the stage ran (and the GPU capacity was
    /// prepared) with. `None` for fusion-multires renders (the pinned
    /// pyramid is fixed at 3 bands; see [`Self::fusion_multires`]).
    pub multiband_levels: Option<u32>,
    /// True when the stage ran the pinned multi-res fusion operator
    /// (`aurastitch_gpu::fusion_multires`, fixed 3 bands, always
    /// score-capable) instead of the seam-multiband kernels — default
    /// fusion-recipe renders. Additive telemetry (2026-11-02).
    pub fusion_multires: bool,
    /// Max work tile (tile_size + 2*halo, clamped to the output) the GPU
    /// buffers were prepared for; real tiles are never larger.
    pub max_work_tile: Option<(u32, u32)>,
    /// Tiles blended on the GPU vs on the CPU fallback within this render.
    pub tiles_gpu: u64,
    pub tiles_cpu: u64,
    pub fallback_reason: Option<String>,
}

/// Per-stage telemetry for the GPU post-blend pixel stages — hole-fill
/// diffusion (`gpu_fill`), tonemap (`gpu_tonemap`) and ordered-Bayer dither
/// (`gpu_dither`), the siblings of [`GpuBlendDiagnostics`] — same
/// requested/supported/enabled/used/tiles/fallback_reason contract
/// (ADR-0027).
///
/// Parity contract (ADR note, 2026-10-13, kernel-library wiring wave): fill
/// diffusion and tonemap are near-exact but NOT byte-exact by design
/// (measured kernel residuals: fill ≤1.2e-7 linear across iteration counts
/// 1..=200; tonemap ~3e-7 vs the f32 CPU arithmetic across all operators;
/// kernel goldens bar 1e-3 like the warp kernel), so they are wired ONLY on
/// the quantized u8 output path — the 16-bit/float render inners keep the
/// byte-exact CPU stages, exactly like the blend stage (ADR-0027/0029).
/// Ordered-Bayer dither is byte-exact vs the CPU quantizer (strict assert in
/// the kernel gates). `tiles_cpu` counts tiles of this stage's work that ran
/// on the CPU because the stage fell back (not tiles where the stage was
/// inapplicable — no holes, tonemap off, dither off/FS); end-to-end u8 bounds
/// are measured and pinned in `crates/aurastitch-core/tests/gpu_parity.rs`.
#[derive(Debug, Default, Clone)]
pub struct GpuPixelStageDiagnostics {
    pub requested: bool,
    pub supported: bool,
    pub enabled: bool,
    pub used: bool,
    pub requested_device_id: Option<String>,
    pub selected_device_id: Option<String>,
    pub selected_device_name: Option<String>,
    pub selected_backend: Option<String>,
    /// Tiles of this stage's work dispatched on the GPU vs run on the CPU
    /// after a fallback within this render.
    pub tiles_gpu: u64,
    pub tiles_cpu: u64,
    pub fallback_reason: Option<String>,
    /// The stage's work ran inside the fused tonemap+encode+dither kernel
    /// (ADR-0029 v2) for the counted tiles, instead of this stage's separable
    /// kernel. The byte/parity contracts are per-path: the fused encode is
    /// byte-exact by construction (threshold tables), the separable path
    /// keeps its documented bounds. On the dedicated `gpu_fused` slot (see
    /// [`QualityRenderDiagnostics`]) the flag is definitionally true whenever
    /// the stage is enabled — that slot exists only for the fused kernel
    /// itself.
    pub fused: bool,
}

#[derive(Debug, Default, Clone)]
pub struct QualityRenderDiagnostics {
    pub gpu_warp: Option<GpuWarpDiagnostics>,
    pub gpu_blend: Option<GpuBlendDiagnostics>,
    pub gpu_fill: Option<GpuPixelStageDiagnostics>,
    pub gpu_tonemap: Option<GpuPixelStageDiagnostics>,
    pub gpu_dither: Option<GpuPixelStageDiagnostics>,
    /// The fused tonemap+encode+dither kernel (ADR-0029 v2) as its own stage.
    /// Recorded whenever the encode is table-eligible (ViewTransform::None +
    /// BT.709 primaries + Off/OrderedBayer8 dither), including the default
    /// render (no tonemap, dither Off) where no separable stage is applicable
    /// and this slot is the only telemetry for the GPU crop-out stage (owner
    /// decision 2026-10-14). The per-stage `fused` markers on
    /// `gpu_tonemap`/`gpu_dither` are unchanged and independent.
    pub gpu_fused: Option<GpuPixelStageDiagnostics>,
}
