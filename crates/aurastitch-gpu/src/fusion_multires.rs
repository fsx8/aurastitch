//! GPU port of the multi-resolution fusion operator (the 3-band Gaussian
//! pyramid of `aurastitch-core::blend::fusion_multires`).
//!
//! CPU reference: `aurastitch-core/src/blend/fusion_multires.rs`
//! (`FusionMultiResBlender::blend_tile`) — the operator spec AND the
//! production CPU implementation; the shader
//! (`shaders/blend_fusion_multires.wgsl`) mirrors it op-for-op. This is NOT
//! the seam-multiband operator of [`crate::blend::GpuMultiBandBlender`]
//! (different taps, true-reflection instead of clamped padding, dropped
//! out-of-range expand taps, no per-level renormalization, fixed 3 bands,
//! modified coarsest band).
//!
//! Scope: ONLY the u8 render loop's per-tile blend (the `blend_tile_prepared`
//! call site in `final_render_quality/gpu_tile.rs`). The rgb16/f32 render inners keep
//! the byte-exact CPU blend; exposure-weighted fusion stays refused (CPU-only);
//! fusion-off renders are untouched (multiband path). GPU acceleration only —
//! **the CPU remains the reference path** (AGENTS.md framing): every change
//! here must keep the CPU operator semantics intact and is gated against it.
//!
//! # Precision contract (pinned 2026-11-02, ADR-0026/0027 style)
//!
//! The CPU operator accumulates in f64 inside every pass/pixel-sum and
//! stores f32 at each boundary (after each separable pass's tmp, after each
//! pyramid level, after the alpha normalization, after the collapse adds).
//! WGSL has no f64. The contract:
//!
//! * WGSL kernels accumulate in f32 with IDENTICAL operand pairs, tap
//!   order, skip conditions, and storage boundaries — an f32 value is
//!   stored after the vertical reduce/expand pass and read back for the
//!   horizontal pass (the two separable passes are NOT fused: reassociating
//!   a convolution's two passes changes the rounding structure).
//! * Fusing the laplacian subtract into the expand's horizontal kernel
//!   (`fusion_expand_sub_rgb`) and fusing the level adds into the
//!   cross-image kernels (`fusion_band1`, `fusion_finish`) ARE exact —
//!   pure reorders of per-pixel operations on already-stored f32 values.
//! * Kernel-level golden bar: **<= 1e-3 linear** vs an
//!   f64-accumulate/f32-store-per-pass CPU mirror of the exact semantics
//!   (measured expectation ~1e-6; pinned by the module's golden tests).
//! * End-to-end bar: **<= 1 u8 code** GPU-vs-CPU fusion render, pinned in
//!   `aurastitch-core/tests/gpu_parity.rs`
//!   (`gpu_quality_render_fusion_multires_matches_cpu_within_1_code`).
//!
//! # Upload decision (recorded): NO second weight upload
//!
//! The alternative considered — uploading a second, pre-flattened weight
//! plane for the level-2 coarse band — is rejected. Alpha is computed ON
//! DEVICE from the single (raw weight, score) upload: `fusion_alpha`
//! normalizes `max(w,0)·max(s,0)` per pixel, and the level-1/level-2
//! planes are the pinned reduce of that normalized alpha (the reduce is
//! linear, so Σα = 1 propagates without any per-level renormalization).
//! The level-2 "flattening" is not a weight field at all — it is the
//! excursion compression `c_i = S2·μ_i²/K` computed INSIDE `fusion_coarse`
//! from the reduced α² and the membership mass μ² (= reduce² of the
//! α > 0 mask). A second upload would double the weight traffic AND fork
//! the reduce (a different code path would produce the level-2 planes),
//! breaking the single-source invariant the goldens pin. Evidence: the CPU
//! operator derives every plane from one alpha field
//! (`fusion_multires.rs` lines ~455–557); the GPU does the same.
//!
//! # Feather-soften reuse (not duplicated)
//!
//! The feather-radius weight softening reuses the `blend_multiband`
//! shader module's `soften_x_scalar`/`soften_y_scalar` entry points: the
//! host creates THAT module alongside the fusion module and dispatches its
//! soften pipelines through a fusion-owned bind-group layout (uniform +
//! read + read_write, identical binding numbering). This works because the
//! fusion uniform struct's first ten fields are layout-identical to
//! blend_multiband's `Params` (the soften kernels read
//! dst_w/dst_h/n_images/stride_scalar/radius from those offsets) — see the
//! shader header note. Ordering is exactly the CPU's: scores from RAW
//! weights, blending on SOFTENED weights.
//!
//! # Constants provenance (MUST-STAY-IN-SYNC)
//!
//! [`GAMMA2`] = 1.313 and [`S2`] = 0.347 are f32 duplicates of core's
//! `blend::fusion_multires::FUSION_MULTIGRES_GAMMA2` / `FUSION_MULTIGRES_S2`
//! (their fit is described on the core constants). The production code keeps
//! the f32 duplicates (this crate's runtime does not depend on
//! aurastitch-core); a plain adapter-independent `#[test]` in this module
//! imports the core constants through the dev-dependency and asserts the
//! mirrors are within 1e-6, so the pin runs on every machine — not only where
//! the end-to-end gpu_parity gate finds an adapter. The reduce/expand tap
//! literals in the shader are likewise the exact f32 values of the core's
//! `gauss_taps()` + phase-split arithmetic, pinned by a test here that
//! re-derives them with the same arithmetic.
//!
//! Determinism: all kernels are pure per-pixel functions; the cross-image
//! reductions run inside one invocation in fixed ascending image order; no
//! atomics; dispatch grids are fixed per tile shape. `blend_tile_prepared`
//! is run-to-run byte-deterministic (pinned by a golden test).

use crate::blend::{read_back, PreparedTileInputs};
use crate::shaders;
use wgpu::util::DeviceExt as _;

/// Level-2 mean amplification γ — f32 mirror of core's
/// `FUSION_MULTIGRES_GAMMA2` (MUST-STAY-IN-SYNC; see the module doc).
const GAMMA2: f32 = 1.313;

/// Level-2 weight-excursion factor s — f32 mirror of core's
/// `FUSION_MULTIGRES_S2` (MUST-STAY-IN-SYNC; see the module doc).
const S2: f32 = 0.347;

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
struct FusionParams {
    // ---- prefix layout-identical to `blend.rs`'s BlendParams (the reused
    // ---- blend-module soften kernels read these offsets) ----
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    /// Unused by the fusion kernels (kept for the blend Params prefix
    /// layout).
    px: u32,
    n_images: u32,
    has_scores: u32,
    /// Per-image stride of multi-image rgb buffers, in f32 elements.
    stride_rgb: u32,
    /// Per-image stride of multi-image scalar buffers, in f32 elements.
    stride_scalar: u32,
    /// Feather-soften radius, consumed by the reused blend-module soften
    /// entry points only.
    radius: u32,
    // ---- fusion extension ----
    /// Level-2 mean amplification γ ([`GAMMA2`]).
    gamma: f32,
    /// Level-2 excursion factor s ([`S2`]).
    s: f32,
}

unsafe impl bytemuck::Zeroable for FusionParams {}
unsafe impl bytemuck::Pod for FusionParams {}

/// Uniform arena slot stride; every adapter's `min_uniform_buffer_offset_alignment`
/// is <= 256 (same convention as blend.rs).
const UNIFORM_SLOT: u64 = 256;
/// Storage binding offsets are validated against
/// `min_storage_buffer_offset_alignment` (256 by default and on Metal); all
/// per-image slice strides are padded to this (same convention as blend.rs).
const BINDING_ALIGN: u64 = 256;
const WORKGROUP: u32 = 16;

fn align_up(v: u64, align: u64) -> u64 {
    v.div_ceil(align) * align
}

/// Padded byte stride of one image slice in a packed rgb buffer.
fn stride_rgb_bytes(px: u64) -> u64 {
    align_up(px * 12, BINDING_ALIGN)
}

/// Padded byte stride of one image slice in a scalar buffer.
fn stride_scalar_bytes(px: u64) -> u64 {
    align_up(px * 4, BINDING_ALIGN)
}

/// The pinned pyramid is FIXED at exactly 3 bands: two UNCONDITIONAL
/// `div_ceil(2)` reduces — unlike `blend::pyramid_level_dims`, there is no
/// early stop at 1x1 (a 1x1 tile stays 1x1 at every level; the true-reflection
/// reduce degenerates to the single pixel).
fn fusion_level_dims(w: u32, h: u32) -> [(u32, u32); 3] {
    let w1 = w.div_ceil(2);
    let h1 = h.div_ceil(2);
    let w2 = w1.div_ceil(2);
    let h2 = h1.div_ceil(2);
    [(w, h), (w1, h1), (w2, h2)]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kernel {
    ReduceVRgb,
    ReduceHRgb,
    ReduceVScalar,
    ReduceHScalar,
    ExpandVRgb,
    ExpandHRgb,
    ExpandSubRgb,
    Alpha,
    Coarse,
    Band1,
    Finish,
    // The feather-soften entry points are REUSED from the blend_multiband
    // shader module (pipelines built on that module's shader; see the
    // module doc) — dispatched through bgl 0.
    SoftenX,
    SoftenY,
    ApplyValidity,
}

/// Which bind-group layout a kernel uses (kernels with the same binding
/// signature share one layout).
fn kernel_bgl(k: Kernel) -> usize {
    match k {
        // uniform(dyn) + read + read_write: pinned reduce (rgb/scalar,
        // vertical/horizontal), plain expand (v/h) — and the reused
        // blend-module soften pair.
        Kernel::ReduceVRgb
        | Kernel::ReduceHRgb
        | Kernel::ReduceVScalar
        | Kernel::ReduceHScalar
        | Kernel::ExpandVRgb
        | Kernel::ExpandHRgb
        | Kernel::SoftenX
        | Kernel::SoftenY
        | Kernel::ApplyValidity => 0,
        // uniform(dyn) + read + read + read_write: expand fused with the
        // laplacian subtract.
        Kernel::ExpandSubRgb => 1,
        // uniform(dyn) + read x2 + read_write x3: fusion_alpha
        // (w, s -> alpha, mask, coverage).
        Kernel::Alpha => 2,
        // uniform(dyn) + read x3 + read_write: fusion_coarse and
        // fusion_band1 (same signature).
        Kernel::Coarse | Kernel::Band1 => 3,
        // uniform(dyn) + read x4 + read_write: fusion_finish.
        Kernel::Finish => 4,
    }
}

const fn kernel_entry(k: Kernel) -> &'static str {
    match k {
        Kernel::ReduceVRgb => "fusion_reduce_v_rgb",
        Kernel::ReduceHRgb => "fusion_reduce_h_rgb",
        Kernel::ReduceVScalar => "fusion_reduce_v_scalar",
        Kernel::ReduceHScalar => "fusion_reduce_h_scalar",
        Kernel::ExpandVRgb => "fusion_expand_v_rgb",
        Kernel::ExpandHRgb => "fusion_expand_h_rgb",
        Kernel::ExpandSubRgb => "fusion_expand_sub_rgb",
        Kernel::Alpha => "fusion_alpha",
        Kernel::Coarse => "fusion_coarse",
        Kernel::Band1 => "fusion_band1",
        Kernel::Finish => "fusion_finish",
        Kernel::SoftenX => "soften_x_scalar",
        Kernel::SoftenY => "soften_y_scalar",
        Kernel::ApplyValidity => "apply_validity_scalar",
    }
}

/// Uniform arena slot plan per tile (fixed; `n` images):
///
/// ```text
///   0, 1                reused blend-module soften x/y (whole-buffer)
///   2                   fusion_alpha
///   per image i (base = 3 + 16*i):
///     base+0..+4        pinned reduce, rgb chain  (g0->g1 v,h; g1->g2 v,h)
///     base+4..+8        pinned reduce, alpha chain (alpha0->1 v,h; 1->2 v,h)
///     base+8..+12       pinned reduce, mask chain  (mask0->1 v,h; 1->2 v,h)
///     base+12..+16      expand v + h-sub           (L0 from g1; L1 from g2)
///   3+16n .. +2         up_m2 expand v,h
///   +2 .. +4            up_b1 expand v,h
///   +4                  fusion_coarse
///   +5                  fusion_band1
///   +6                  fusion_finish
/// ```
const SLOT_SOFTEN_X: u64 = 0;
const SLOT_SOFTEN_Y: u64 = 1;
const SLOT_ALPHA: u64 = 2;
/// Validity clip after the soften pair (coverage convention; dispatched only
/// when validity planes were uploaded and a feather radius is active).
const fn slot_validity(n: usize) -> u64 {
    slot_finish(n) + 1
}
const fn image_slot_base(i: usize) -> u64 {
    3 + i as u64 * 16
}
const fn slot_up_m2_base(n: usize) -> u64 {
    3 + n as u64 * 16
}
const fn slot_up_b1_base(n: usize) -> u64 {
    slot_up_m2_base(n) + 2
}
const fn slot_coarse(n: usize) -> u64 {
    slot_up_b1_base(n) + 2
}
const fn slot_band1(n: usize) -> u64 {
    slot_coarse(n) + 1
}
const fn slot_finish(n: usize) -> u64 {
    slot_coarse(n) + 2
}
const fn slot_count(n: usize) -> u64 {
    slot_finish(n) + 2
}

/// Persistent buffers for the max work tile (capacity). Per-image planes
/// hold `n` padded slices; the dense scratch is single-image (one image's
/// chain runs at a time; passes are ordered, so the scratch is safe to
/// share across the per-image dispatches and across the pyramid stages).
struct FusionBufs {
    // Per-image planes (n padded slices each).
    /// Level-0 code-space plates (uploaded).
    g0: wgpu::Buffer,
    /// Level-1 Gaussian plates (built by the pinned reduce).
    g1: wgpu::Buffer,
    /// Level-2 Gaussian plates (the coarse band's input).
    g2: wgpu::Buffer,
    /// Level-0 laplacian bands.
    l0: wgpu::Buffer,
    /// Level-1 laplacian bands.
    l1: wgpu::Buffer,
    /// RAW (pre-softening) weight upload target.
    w_raw: wgpu::Buffer,
    /// Soften x-pass intermediate (whole-buffer dispatches).
    w_tmp: wgpu::Buffer,
    /// Softened weights (the alpha kernel's input).
    w_soft: wgpu::Buffer,
    /// Per-image validity planes (f32 0/1) for the soften clip.
    validity: wgpu::Buffer,
    /// CPU-precomputed fusion scores (uploaded; content unused when
    /// `has_scores == 0`).
    scores: wgpu::Buffer,
    alpha0: wgpu::Buffer,
    mask0: wgpu::Buffer,
    alpha1: wgpu::Buffer,
    mask1: wgpu::Buffer,
    alpha2: wgpu::Buffer,
    mask2: wgpu::Buffer,
    // Single-image dense scratch.
    /// Vertical reduce tmp (rgb chains).
    red_tmp_rgb: wgpu::Buffer,
    /// Vertical reduce tmp (scalar chains).
    red_tmp_sca: wgpu::Buffer,
    /// Vertical expand tmp ((sw x dh) — shared, passes are ordered).
    exp_tmp_rgb: wgpu::Buffer,
    /// Level-2 fused coarse band.
    m2: wgpu::Buffer,
    /// expand(m2) at level 1.
    up_m2: wgpu::Buffer,
    /// Level-1 fused band.
    b1: wgpu::Buffer,
    /// expand(b1) at level 0.
    up_b1: wgpu::Buffer,
    /// Fused level-0 output (read back).
    out: wgpu::Buffer,
    /// Per-pixel coverage (total > 0) at level 0.
    coverage: wgpu::Buffer,
}

/// Prepared per-level buffer budgets (same resource-budget-not-shape-
/// contract semantics as blend.rs's `BlendCapacity`): a tile fits when every
/// level of ITS fixed 3-band pyramid fits inside the prepared allocations.
struct FusionCapacity {
    n: usize,
    /// Tile shape the capacity was prepared from (diagnostics/messages; the
    /// fit decision is the per-level budget check in `blend_tile_prepared`).
    max_w: u32,
    max_h: u32,
    /// Per level: prepared per-image slice bytes (`stride_rgb_bytes(px_l)` /
    /// `stride_scalar_bytes(px_l)`) and dense rgb/scalar bytes.
    slice_rgb: [u64; 3],
    slice_scalar: [u64; 3],
    dense_rgb: [u64; 3],
    dense_scalar: [u64; 3],
}

/// GPU multi-resolution fusion blender: owns the pipelines and persistent
/// buffers for the max work tile of one quality render. One instance per
/// render. The pyramid is FIXED at 3 bands; the capacity is always
/// score-capable (fusion renders carry scores in practice, but
/// `score_tiles: None` is supported — alpha is then the normalized softened
/// weights, exactly like the CPU blender).
pub struct GpuFusionMultiResBlender {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bgls: [wgpu::BindGroupLayout; 5],
    pipelines: Vec<(Kernel, wgpu::ComputePipeline)>,
    cap: Option<FusionCapacity>,
    bufs: Option<FusionBufs>,
    arena: Option<wgpu::Buffer>,
    arena_slots: u64,
}

impl GpuFusionMultiResBlender {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> anyhow::Result<Self> {
        anyhow::ensure!(
            device.limits().min_uniform_buffer_offset_alignment as u64 <= UNIFORM_SLOT,
            "gpu fusion: min_uniform_buffer_offset_alignment {:?} exceeds slot stride {UNIFORM_SLOT}",
            device.limits().min_uniform_buffer_offset_alignment,
        );
        anyhow::ensure!(
            device.limits().min_storage_buffer_offset_alignment as u64 <= BINDING_ALIGN,
            "gpu fusion: min_storage_buffer_offset_alignment {:?} exceeds slice alignment {BINDING_ALIGN}",
            device.limits().min_storage_buffer_offset_alignment,
        );

        // Two shader modules: the fusion kernels, plus the blend_multiband
        // module for the REUSED feather-soften entry points (see the module
        // doc — not duplicated).
        let fusion_src = shaders::blend_fusion_multires_wgsl();
        let fusion_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blend_fusion_multires_wgsl"),
            source: wgpu::ShaderSource::Wgsl(fusion_src.into()),
        });
        let blend_src = shaders::blend_multiband_wgsl();
        let blend_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blend_multiband_wgsl (fusion soften reuse)"),
            source: wgpu::ShaderSource::Wgsl(blend_src.into()),
        });

        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform_dyn = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            count: None,
        };
        let mk_bgl = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        // 0: uniform(dyn) + read + read_write (reduce v/h rgb/scalar, expand
        // v/h, reused soften x/y).
        let bgl0 = mk_bgl(
            "fusion_bgl0",
            &[uniform_dyn, storage(1, true), storage(2, false)],
        );
        // 1: uniform(dyn) + read + read + read_write (expand fused subtract)
        let bgl1 = mk_bgl(
            "fusion_bgl1",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, false),
            ],
        );
        // 2: uniform(dyn) + read x2 + read_write x3 (fusion_alpha)
        let bgl2 = mk_bgl(
            "fusion_bgl2",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, false),
                storage(4, false),
                storage(5, false),
            ],
        );
        // 3: uniform(dyn) + read x3 + read_write (fusion_coarse, fusion_band1)
        let bgl3 = mk_bgl(
            "fusion_bgl3",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, false),
            ],
        );
        // 4: uniform(dyn) + read x4 + read_write (fusion_finish)
        let bgl4 = mk_bgl(
            "fusion_bgl4",
            &[
                uniform_dyn,
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, true),
                storage(5, false),
            ],
        );

        let kernels = [
            Kernel::ReduceVRgb,
            Kernel::ReduceHRgb,
            Kernel::ReduceVScalar,
            Kernel::ReduceHScalar,
            Kernel::ExpandVRgb,
            Kernel::ExpandHRgb,
            Kernel::ExpandSubRgb,
            Kernel::Alpha,
            Kernel::Coarse,
            Kernel::Band1,
            Kernel::Finish,
            Kernel::SoftenX,
            Kernel::SoftenY,
            Kernel::ApplyValidity,
        ];
        let mut built: Vec<(Kernel, wgpu::ComputePipeline)> = Vec::with_capacity(kernels.len());
        for &k in &kernels {
            // The soften pair is built on the blend_multiband module; every
            // fusion kernel on the fusion module.
            let module = match k {
                Kernel::SoftenX | Kernel::SoftenY | Kernel::ApplyValidity => &blend_shader,
                _ => &fusion_shader,
            };
            let bgl: &wgpu::BindGroupLayout = match kernel_bgl(k) {
                0 => &bgl0,
                1 => &bgl1,
                2 => &bgl2,
                3 => &bgl3,
                _ => &bgl4,
            };
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("fusion_pl_layout"),
                bind_group_layouts: &[bgl],
                push_constant_ranges: &[],
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("fusion_pipeline"),
                layout: Some(&pl),
                module,
                entry_point: Some(kernel_entry(k)),
                compilation_options: Default::default(),
                cache: None,
            });
            built.push((k, pipeline));
        }

        Ok(Self {
            device,
            queue,
            bgls: [bgl0, bgl1, bgl2, bgl3, bgl4],
            pipelines: built,
            cap: None,
            bufs: None,
            arena: None,
            arena_slots: 0,
        })
    }

    /// (Re)allocate persistent buffers for the given max tile. The pyramid
    /// is fixed at 3 bands and the capacity is always score-capable, so
    /// there are no `levels`/`with_scores` knobs (the multiband blender's
    /// signature shrinks accordingly for this stage). Errors with a
    /// descriptive reason when the required buffers exceed device limits
    /// (the caller records that reason and falls back to CPU blend).
    pub fn ensure_capacity(&mut self, n: usize, max_w: u32, max_h: u32) -> anyhow::Result<()> {
        anyhow::ensure!(n >= 1, "gpu fusion needs at least one image");
        anyhow::ensure!(
            max_w >= 1 && max_h >= 1,
            "gpu fusion tile dimensions must be non-zero"
        );
        if let Some(cap) = &self.cap {
            if cap.n == n && cap.max_w == max_w && cap.max_h == max_h {
                return Ok(());
            }
        }

        let dims = fusion_level_dims(max_w, max_h);
        let px: [u64; 3] = dims
            .iter()
            .map(|&(lw, lh)| u64::from(lw) * u64::from(lh))
            .collect::<Vec<_>>()
            .try_into()
            .expect("3 levels");
        let slice_rgb: [u64; 3] = px.map(stride_rgb_bytes);
        let slice_scalar: [u64; 3] = px.map(stride_scalar_bytes);
        let dense_rgb: [u64; 3] = px.map(|p| p * 12);
        let dense_scalar: [u64; 3] = px.map(|p| p * 4);

        let limits = self.device.limits();
        // Largest single buffer AND largest storage binding (the cross-image
        // kernels bind whole multi-image buffers from offset 0 with
        // `size: None`, so the bound size is the full buffer; both limits
        // apply).
        let multi_rgb_max = slice_rgb.map(|s| n as u64 * s);
        let multi_scalar_max = slice_scalar.map(|s| n as u64 * s);
        let largest = multi_rgb_max
            .into_iter()
            .chain(multi_scalar_max)
            .chain(dense_rgb)
            .chain(dense_scalar)
            .max()
            .unwrap_or(4);
        anyhow::ensure!(
            largest <= limits.max_buffer_size
                && largest <= u64::from(limits.max_storage_buffer_binding_size),
            "gpu fusion buffers exceed device limits: largest buffer/binding needs \
             {largest} bytes (max_buffer_size={}, max_storage_buffer_binding_size={}) \
             for tile {max_w}x{max_h} with {n} images (fixed 3 bands)",
            limits.max_buffer_size,
            limits.max_storage_buffer_binding_size,
        );

        let mk = |label: &'static str, bytes: u64, extra: wgpu::BufferUsages| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes.max(4),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra,
                mapped_at_creation: false,
            })
        };

        let bufs = FusionBufs {
            g0: mk("fusion_g0", multi_rgb_max[0], wgpu::BufferUsages::empty()),
            g1: mk("fusion_g1", multi_rgb_max[1], wgpu::BufferUsages::empty()),
            g2: mk("fusion_g2", multi_rgb_max[2], wgpu::BufferUsages::empty()),
            l0: mk("fusion_l0", multi_rgb_max[0], wgpu::BufferUsages::empty()),
            l1: mk("fusion_l1", multi_rgb_max[1], wgpu::BufferUsages::empty()),
            // w_raw/w_tmp carry COPY_SRC: the radius-0 identity path copies
            // the raw upload to w_soft with exact device copies (and
            // blend.rs's soften scratch does the same).
            w_raw: mk(
                "fusion_w_raw",
                multi_scalar_max[0],
                wgpu::BufferUsages::COPY_SRC,
            ),
            w_tmp: mk(
                "fusion_w_tmp",
                multi_scalar_max[0],
                wgpu::BufferUsages::COPY_SRC,
            ),
            w_soft: mk(
                "fusion_w_soft",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            // Per-image validity planes (f32 0/1, coverage convention) for
            // the soften clip.
            validity: mk(
                "fusion_validity",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            scores: mk(
                "fusion_scores",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            alpha0: mk(
                "fusion_alpha0",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            mask0: mk(
                "fusion_mask0",
                multi_scalar_max[0],
                wgpu::BufferUsages::empty(),
            ),
            alpha1: mk(
                "fusion_alpha1",
                multi_scalar_max[1],
                wgpu::BufferUsages::empty(),
            ),
            mask1: mk(
                "fusion_mask1",
                multi_scalar_max[1],
                wgpu::BufferUsages::empty(),
            ),
            alpha2: mk(
                "fusion_alpha2",
                multi_scalar_max[2],
                wgpu::BufferUsages::empty(),
            ),
            mask2: mk(
                "fusion_mask2",
                multi_scalar_max[2],
                wgpu::BufferUsages::empty(),
            ),
            red_tmp_rgb: mk(
                "fusion_red_tmp_rgb",
                dense_rgb[0],
                wgpu::BufferUsages::empty(),
            ),
            red_tmp_sca: mk(
                "fusion_red_tmp_sca",
                dense_scalar[0],
                wgpu::BufferUsages::empty(),
            ),
            exp_tmp_rgb: mk(
                "fusion_exp_tmp_rgb",
                dense_rgb[0],
                wgpu::BufferUsages::empty(),
            ),
            m2: mk("fusion_m2", dense_rgb[2], wgpu::BufferUsages::empty()),
            up_m2: mk("fusion_up_m2", dense_rgb[1], wgpu::BufferUsages::empty()),
            b1: mk("fusion_b1", dense_rgb[1], wgpu::BufferUsages::empty()),
            up_b1: mk("fusion_up_b1", dense_rgb[0], wgpu::BufferUsages::empty()),
            out: mk("fusion_out", dense_rgb[0], wgpu::BufferUsages::COPY_SRC),
            coverage: mk(
                "fusion_coverage",
                dense_scalar[0],
                wgpu::BufferUsages::empty(),
            ),
        };

        let slots = slot_count(n);
        let arena = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fusion_params"),
                contents: &vec![0u8; (slots * UNIFORM_SLOT) as usize],
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        self.bufs = Some(bufs);
        self.arena = Some(arena);
        self.arena_slots = slots;
        self.cap = Some(FusionCapacity {
            n,
            max_w,
            max_h,
            slice_rgb,
            slice_scalar,
            dense_rgb,
            dense_scalar,
        });
        Ok(())
    }

    /// Per-tile resource-budget check (see `FusionCapacity`): every level of
    /// THIS tile's fixed 3-band pyramid must fit inside the prepared
    /// per-level allocations. A shape-only width/height check would reject
    /// valid narrower-but-taller tiles whose buffers actually hold (same
    /// rationale as blend.rs's `check_tile_fits`).
    fn check_tile_fits(
        &self,
        w: u32,
        h: u32,
        n: usize,
        px: &[u64; 3],
        stride_rgb: &[u64; 3],
        stride_scalar: &[u64; 3],
    ) -> anyhow::Result<()> {
        let cap = self
            .cap
            .as_ref()
            .expect("gpu fusion: call ensure_capacity first");
        anyhow::ensure!(
            n == cap.n,
            "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity (n={})",
            cap.n
        );
        for l in 0..3 {
            anyhow::ensure!(
                stride_rgb[l] <= cap.slice_rgb[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} rgb slice needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                stride_rgb[l],
                cap.slice_rgb[l]
            );
            anyhow::ensure!(
                stride_scalar[l] <= cap.slice_scalar[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} scalar slice needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                stride_scalar[l],
                cap.slice_scalar[l]
            );
            anyhow::ensure!(
                px[l] * 12 <= cap.dense_rgb[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} dense rgb needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                px[l] * 12,
                cap.dense_rgb[l]
            );
            anyhow::ensure!(
                px[l] * 4 <= cap.dense_scalar[l],
                "gpu fusion tile {w}x{h} x{n} exceeds prepared capacity {}x{}: \
                 level {l} dense scalar needs {} bytes, prepared {}",
                cap.max_w,
                cap.max_h,
                px[l] * 4,
                cap.dense_scalar[l]
            );
        }
        Ok(())
    }

    /// Blend one work tile on the GPU with device-side weight preparation:
    /// the raw weights are uploaded once and the device computes the
    /// feather-radius softening (reused blend-module kernels); the fusion
    /// score tiles (if any) are CPU-precomputed
    /// ([`aurastitch_core::blend::score`] is the single score
    /// implementation) and uploaded alongside — exactly the CPU ordering:
    /// scores from RAW weights, blending on SOFTENED weights. Returns the
    /// fused tile as interleaved RGB f32 (tile_w*tile_h*3), in code space,
    /// matching the CPU blender's output domain.
    ///
    /// Run-to-run byte-deterministic (pure per-pixel kernels, single-
    /// invocation cross-image reductions in fixed order, fixed dispatch
    /// sizes; pinned by a golden test).
    pub fn blend_tile_prepared(&mut self, inputs: &PreparedTileInputs) -> anyhow::Result<Vec<f32>> {
        let w = inputs.tile_w;
        let h = inputs.tile_h;
        let n = inputs.image_tiles_rgb.len().min(inputs.weight_tiles.len());
        anyhow::ensure!(n >= 1, "gpu fusion needs at least one image");
        anyhow::ensure!(
            w >= 1 && h >= 1,
            "gpu fusion tile dimensions must be non-zero"
        );
        let feather_radius = inputs.feather_radius;
        // Mirror the CPU: score tiles shorter than n are ignored entirely.
        let score_tiles = inputs.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);
        // Validity planes (coverage convention): consumed by the soften clip
        // only when a radius is active (the CPU identity path at radius 0
        // never clips). The CPU clips PER IMAGE (`softened_weights` uses
        // `validity_tiles.and_then(|v| v.get(i))`; a missing image is fully
        // valid), so pad a shorter-than-n set with all-valid planes instead
        // of dropping it wholesale (the old dropped-set behavior skipped the
        // clip for every image).
        let validity_tiles: Option<Vec<Option<&[u8]>>> = inputs
            .validity_tiles
            .filter(|_| feather_radius > 0)
            .map(|v| (0..n).map(|i| v.get(i).map(|t| t.as_slice())).collect());
        let px0 = (w as usize) * (h as usize);

        let dims = fusion_level_dims(w, h);
        let px: [u64; 3] = dims
            .iter()
            .map(|&(lw, lh)| u64::from(lw) * u64::from(lh))
            .collect::<Vec<_>>()
            .try_into()
            .expect("3 levels");
        let stride_rgb: [u64; 3] = px.map(stride_rgb_bytes);
        let stride_scalar: [u64; 3] = px.map(stride_scalar_bytes);

        self.check_tile_fits(w, h, n, &px, &stride_rgb, &stride_scalar)?;
        let bufs = self
            .bufs
            .as_ref()
            .expect("gpu fusion: ensure_capacity first");

        // ---- uploads: code-space rgb tiles + RAW weights + (CPU-
        // precomputed) scores. write_buffer is ordered before this submit's
        // commands. ----
        for i in 0..n {
            let src = &inputs.image_tiles_rgb[i];
            anyhow::ensure!(
                src.len() >= px0 * 3,
                "gpu fusion image tile {i} too short: {} < {}",
                src.len(),
                px0 * 3
            );
            let bytes: &[u8] = bytemuck::cast_slice(&src[..px0 * 3]);
            self.queue
                .write_buffer(&bufs.g0, (i as u64) * stride_rgb[0], bytes);
            let wt = &inputs.weight_tiles[i];
            anyhow::ensure!(
                wt.len() >= px0,
                "gpu fusion weight tile {i} too short: {} < {px0}",
                wt.len()
            );
            let wbytes: &[u8] = bytemuck::cast_slice(&wt[..px0]);
            self.queue
                .write_buffer(&bufs.w_raw, (i as u64) * stride_scalar[0], wbytes);
            if let Some(s) = score_tiles {
                let st = &s[i];
                if let Some(full) = st.get(..px0) {
                    let sbytes: &[u8] = bytemuck::cast_slice(full);
                    self.queue
                        .write_buffer(&bufs.scores, (i as u64) * stride_scalar[0], sbytes);
                } else {
                    // Short per-image score tile: the CPU `effective_weight`
                    // zero-fills missing score pixels
                    // (`tile.get(pixel).copied().unwrap_or(0.0)`), so pad the
                    // upload with zeros — every device read then sees exactly
                    // `st[p]` for p < st.len() and 0.0 beyond (the old ensure
                    // errored the whole tile instead).
                    let mut padded = vec![0.0f32; px0];
                    padded[..st.len()].copy_from_slice(st);
                    let sbytes: &[u8] = bytemuck::cast_slice(&padded);
                    self.queue
                        .write_buffer(&bufs.scores, (i as u64) * stride_scalar[0], sbytes);
                }
            }
            if let Some(v) = validity_tiles.as_deref() {
                match v[i] {
                    Some(vt) => {
                        anyhow::ensure!(
                            vt.len() >= px0,
                            "gpu fusion validity tile {i} too short: {} < {px0}",
                            vt.len()
                        );
                        // u8 0/1 mask uploaded as the kernel's f32 0/1 plane.
                        let vf: Vec<f32> = vt[..px0].iter().map(|&b| f32::from(b.min(1))).collect();
                        let vbytes: &[u8] = bytemuck::cast_slice(&vf);
                        self.queue.write_buffer(
                            &bufs.validity,
                            (i as u64) * stride_scalar[0],
                            vbytes,
                        );
                    }
                    None => {
                        // Image missing from a shorter-than-n set: fully
                        // valid on the CPU — upload an all-ones plane (the
                        // clip kernel keeps any nonzero validity verbatim).
                        let ones = vec![1.0f32; px0];
                        let vbytes: &[u8] = bytemuck::cast_slice(&ones);
                        self.queue.write_buffer(
                            &bufs.validity,
                            (i as u64) * stride_scalar[0],
                            vbytes,
                        );
                    }
                }
            }
        }

        // ---- uniform arena ----
        let mut arena_bytes = vec![0u8; (self.arena_slots * UNIFORM_SLOT) as usize];
        let set = |dst: &mut Vec<u8>, slot: u64, p: FusionParams| {
            let off = (slot * UNIFORM_SLOT) as usize;
            dst[off..off + std::mem::size_of::<FusionParams>()]
                .copy_from_slice(bytemuck::bytes_of(&p));
        };
        let has_scores = u32::from(score_tiles.is_some());
        // Soften slots (the kernels dispatch only when feather_radius > 0).
        let prep_dims = FusionParams {
            dst_w: w,
            dst_h: h,
            n_images: n as u32,
            stride_scalar: (stride_scalar[0] / 4) as u32,
            radius: u32::from(feather_radius),
            ..Default::default()
        };
        set(&mut arena_bytes, SLOT_SOFTEN_X, prep_dims);
        set(&mut arena_bytes, SLOT_SOFTEN_Y, prep_dims);
        set(
            &mut arena_bytes,
            slot_validity(n),
            FusionParams {
                dst_w: w,
                dst_h: h,
                n_images: n as u32,
                stride_scalar: (stride_scalar[0] / 4) as u32,
                ..Default::default()
            },
        );
        // fusion_alpha
        set(
            &mut arena_bytes,
            SLOT_ALPHA,
            FusionParams {
                dst_w: w,
                dst_h: h,
                n_images: n as u32,
                has_scores,
                stride_scalar: (stride_scalar[0] / 4) as u32,
                ..Default::default()
            },
        );
        // Per-image chains.
        for i in 0..n {
            let base = image_slot_base(i);
            let (w1, h1) = dims[1];
            let (w2, h2) = dims[2];
            // Pinned reduce chains: identical dims for the rgb, alpha and
            // mask chains (level 0->1 then 1->2).
            for (k, (sw, sh, dw, dh)) in [
                (w, h, w, h),
                (w, h, w1, h1),
                (w1, h1, w1, h1),
                (w1, h1, w2, h2),
            ]
            .into_iter()
            .enumerate()
            {
                let p = FusionParams {
                    src_w: sw,
                    src_h: sh,
                    dst_w: dw,
                    dst_h: dh,
                    ..Default::default()
                };
                set(&mut arena_bytes, base + k as u64, p); // rgb
                set(&mut arena_bytes, base + 4 + k as u64, p); // alpha
                set(&mut arena_bytes, base + 8 + k as u64, p); // mask
            }
            // Laplacian expands: L0 = g0 - expand(g1) (tmp (w1 x h));
            // L1 = g1 - expand(g2) (tmp (w2 x h1)).
            set(
                &mut arena_bytes,
                base + 12,
                FusionParams {
                    src_w: w1,
                    src_h: h1,
                    dst_w: w1,
                    dst_h: h,
                    ..Default::default()
                },
            );
            set(
                &mut arena_bytes,
                base + 13,
                FusionParams {
                    src_w: w1,
                    src_h: h,
                    dst_w: w,
                    dst_h: h,
                    ..Default::default()
                },
            );
            set(
                &mut arena_bytes,
                base + 14,
                FusionParams {
                    src_w: w2,
                    src_h: h2,
                    dst_w: w2,
                    dst_h: h1,
                    ..Default::default()
                },
            );
            set(
                &mut arena_bytes,
                base + 15,
                FusionParams {
                    src_w: w2,
                    src_h: h1,
                    dst_w: w1,
                    dst_h: h1,
                    ..Default::default()
                },
            );
        }
        // up_m2: m2 (w2,h2) -> tmp (w2 x h1) -> up_m2 (w1,h1).
        let (w1, h1) = dims[1];
        let (w2, h2) = dims[2];
        set(
            &mut arena_bytes,
            slot_up_m2_base(n),
            FusionParams {
                src_w: w2,
                src_h: h2,
                dst_w: w2,
                dst_h: h1,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_up_m2_base(n) + 1,
            FusionParams {
                src_w: w2,
                src_h: h1,
                dst_w: w1,
                dst_h: h1,
                ..Default::default()
            },
        );
        // up_b1: b1 (w1,h1) -> tmp (w1 x h) -> up_b1 (w,h).
        set(
            &mut arena_bytes,
            slot_up_b1_base(n),
            FusionParams {
                src_w: w1,
                src_h: h1,
                dst_w: w1,
                dst_h: h,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_up_b1_base(n) + 1,
            FusionParams {
                src_w: w1,
                src_h: h,
                dst_w: w,
                dst_h: h,
                ..Default::default()
            },
        );
        // Cross-image kernels.
        set(
            &mut arena_bytes,
            slot_coarse(n),
            FusionParams {
                dst_w: w2,
                dst_h: h2,
                n_images: n as u32,
                stride_rgb: (stride_rgb[2] / 4) as u32,
                stride_scalar: (stride_scalar[2] / 4) as u32,
                gamma: GAMMA2,
                s: S2,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_band1(n),
            FusionParams {
                dst_w: w1,
                dst_h: h1,
                n_images: n as u32,
                stride_rgb: (stride_rgb[1] / 4) as u32,
                stride_scalar: (stride_scalar[1] / 4) as u32,
                ..Default::default()
            },
        );
        set(
            &mut arena_bytes,
            slot_finish(n),
            FusionParams {
                dst_w: w,
                dst_h: h,
                n_images: n as u32,
                stride_rgb: (stride_rgb[0] / 4) as u32,
                stride_scalar: (stride_scalar[0] / 4) as u32,
                ..Default::default()
            },
        );
        let arena = self.arena.as_ref().expect("capacity");
        self.queue.write_buffer(arena, 0, &arena_bytes);

        // ---- encode ----
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fusion_encoder"),
            });

        // Buffers written CONDITIONALLY by a kernel must be cleared so
        // reused capacity cannot leak the previous tile's values: alpha0/mask0
        // (written only where w_eff > 0 / alpha > 0), m2 (left 0 where the
        // membership mass K <= 0) and coverage (written only where total > 0).
        // Everything else is fully overwritten each tile.
        enc.clear_buffer(&bufs.alpha0, 0, Some(n as u64 * stride_scalar[0]));
        enc.clear_buffer(&bufs.mask0, 0, Some(n as u64 * stride_scalar[0]));
        enc.clear_buffer(&bufs.m2, 0, Some(px[2] * 12));
        enc.clear_buffer(&bufs.coverage, 0, Some(px[0] * 4));

        // Feather softening: raw weights -> x-pass scratch -> softened
        // weights. Radius 0 is the CPU's `softened_weights` identity: the
        // raw upload reaches the alpha kernel through an exact device-side
        // copy. The uploaded score tiles are consumed untouched (scores from
        // RAW weights, blending on SOFTENED weights — the CPU order).
        if feather_radius > 0 {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_pass_soften"),
                timestamp_writes: None,
            });
            let src = wgpu::BufferBinding {
                buffer: &bufs.w_raw,
                offset: 0,
                size: None,
            };
            let tmp = wgpu::BufferBinding {
                buffer: &bufs.w_tmp,
                offset: 0,
                size: None,
            };
            let dst = wgpu::BufferBinding {
                buffer: &bufs.w_soft,
                offset: 0,
                size: None,
            };
            self.dispatch_kernel(
                &mut pass,
                Kernel::SoftenX,
                SLOT_SOFTEN_X,
                &[src, tmp.clone()],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                n as u32,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::SoftenY,
                SLOT_SOFTEN_Y,
                &[tmp, dst.clone()],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                n as u32,
            );
            if validity_tiles.is_some() {
                let vbind = wgpu::BufferBinding {
                    buffer: &bufs.validity,
                    offset: 0,
                    size: None,
                };
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ApplyValidity,
                    slot_validity(n),
                    &[vbind, dst],
                    w.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    n as u32,
                );
            }
        } else {
            for i in 0..n {
                enc.copy_buffer_to_buffer(
                    &bufs.w_raw,
                    (i as u64) * stride_scalar[0],
                    &bufs.w_soft,
                    (i as u64) * stride_scalar[0],
                    px0 as u64 * 4,
                );
            }
        }

        // Pass A: alpha/membership/coverage, per-image pinned reduce chains
        // (rgb/alpha/mask) and laplacian construction.
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_pass_pyramid"),
                timestamp_writes: None,
            });
            // fusion_alpha: whole multi-image buffers from offset 0.
            self.dispatch_kernel(
                &mut pass,
                Kernel::Alpha,
                SLOT_ALPHA,
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.w_soft,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.scores,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.mask0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.coverage,
                        offset: 0,
                        size: None,
                    },
                ],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );

            let (w1, h1) = dims[1];
            for i in 0..n {
                let io_rgb: Vec<u64> = (0..3).map(|l| (i as u64) * stride_rgb[l]).collect();
                // RGB chain: g0 -> red_tmp -> g1 -> red_tmp -> g2.
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceVRgb,
                    image_slot_base(i),
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g0,
                            offset: io_rgb[0],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceHRgb,
                    image_slot_base(i) + 1,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceVRgb,
                    image_slot_base(i) + 2,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ReduceHRgb,
                    image_slot_base(i) + 3,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.red_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.g2,
                            offset: io_rgb[2],
                            size: None,
                        },
                    ],
                    w2.div_ceil(WORKGROUP),
                    h2.div_ceil(WORKGROUP),
                    1,
                );
                // Alpha chain: alpha0 -> tmp -> alpha1 -> tmp -> alpha2.
                // Slot layout within the group is [v0, h01, v1, h12], so the
                // k-th reduce's v slot is base+4+2k and its h slot is
                // base+4+2k+1.
                for (k, (src_buf, dst_buf, (sw, sh), (dw, dh))) in [
                    (&bufs.alpha0, &bufs.alpha1, (w, h), (w1, h1)),
                    (&bufs.alpha1, &bufs.alpha2, (w1, h1), (w2, h2)),
                ]
                .into_iter()
                .enumerate()
                {
                    let slot_v = image_slot_base(i) + 4 + 2 * k as u64;
                    let slot_h = image_slot_base(i) + 4 + 2 * k as u64 + 1;
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceVScalar,
                        slot_v,
                        &[
                            wgpu::BufferBinding {
                                buffer: src_buf,
                                offset: (i as u64) * stride_scalar[k],
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                        ],
                        sw.div_ceil(WORKGROUP),
                        sh.div_ceil(WORKGROUP),
                        1,
                    );
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceHScalar,
                        slot_h,
                        &[
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: dst_buf,
                                offset: (i as u64) * stride_scalar[k + 1],
                                size: None,
                            },
                        ],
                        dw.div_ceil(WORKGROUP),
                        dh.div_ceil(WORKGROUP),
                        1,
                    );
                }
                // Mask chain: identical shape, from mask0/mask1/mask2
                // (same [v0, h01, v1, h12] slot layout).
                for (k, (src_buf, dst_buf, (sw, sh), (dw, dh))) in [
                    (&bufs.mask0, &bufs.mask1, (w, h), (w1, h1)),
                    (&bufs.mask1, &bufs.mask2, (w1, h1), (w2, h2)),
                ]
                .into_iter()
                .enumerate()
                {
                    let slot_v = image_slot_base(i) + 8 + 2 * k as u64;
                    let slot_h = image_slot_base(i) + 8 + 2 * k as u64 + 1;
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceVScalar,
                        slot_v,
                        &[
                            wgpu::BufferBinding {
                                buffer: src_buf,
                                offset: (i as u64) * stride_scalar[k],
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                        ],
                        sw.div_ceil(WORKGROUP),
                        sh.div_ceil(WORKGROUP),
                        1,
                    );
                    self.dispatch_kernel(
                        &mut pass,
                        Kernel::ReduceHScalar,
                        slot_h,
                        &[
                            wgpu::BufferBinding {
                                buffer: &bufs.red_tmp_sca,
                                offset: 0,
                                size: None,
                            },
                            wgpu::BufferBinding {
                                buffer: dst_buf,
                                offset: (i as u64) * stride_scalar[k + 1],
                                size: None,
                            },
                        ],
                        dw.div_ceil(WORKGROUP),
                        dh.div_ceil(WORKGROUP),
                        1,
                    );
                }
                // Laplacian bands: L0 = g0 - expand(g1); L1 = g1 - expand(g2).
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandVRgb,
                    image_slot_base(i) + 12,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandSubRgb,
                    image_slot_base(i) + 13,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g0,
                            offset: io_rgb[0],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.l0,
                            offset: io_rgb[0],
                            size: None,
                        },
                    ],
                    w.div_ceil(WORKGROUP),
                    h.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandVRgb,
                    image_slot_base(i) + 14,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g2,
                            offset: io_rgb[2],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                    ],
                    w2.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
                self.dispatch_kernel(
                    &mut pass,
                    Kernel::ExpandSubRgb,
                    image_slot_base(i) + 15,
                    &[
                        wgpu::BufferBinding {
                            buffer: &bufs.g1,
                            offset: io_rgb[1],
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.exp_tmp_rgb,
                            offset: 0,
                            size: None,
                        },
                        wgpu::BufferBinding {
                            buffer: &bufs.l1,
                            offset: io_rgb[1],
                            size: None,
                        },
                    ],
                    w1.div_ceil(WORKGROUP),
                    h1.div_ceil(WORKGROUP),
                    1,
                );
            }
        }

        // Pass B: coarse band, upchain, band1, collapse.
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_pass_collapse"),
                timestamp_writes: None,
            });
            let (w1, h1) = dims[1];
            let (w2, h2) = dims[2];
            self.dispatch_kernel(
                &mut pass,
                Kernel::Coarse,
                slot_coarse(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.mask2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.g2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.m2,
                        offset: 0,
                        size: None,
                    },
                ],
                w2.div_ceil(WORKGROUP),
                h2.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandVRgb,
                slot_up_m2_base(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.m2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                ],
                w2.div_ceil(WORKGROUP),
                h1.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandHRgb,
                slot_up_m2_base(n) + 1,
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_m2,
                        offset: 0,
                        size: None,
                    },
                ],
                w1.div_ceil(WORKGROUP),
                h1.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::Band1,
                slot_band1(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.l1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_m2,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.b1,
                        offset: 0,
                        size: None,
                    },
                ],
                w1.div_ceil(WORKGROUP),
                h1.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandVRgb,
                slot_up_b1_base(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.b1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                ],
                w1.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::ExpandHRgb,
                slot_up_b1_base(n) + 1,
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.exp_tmp_rgb,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_b1,
                        offset: 0,
                        size: None,
                    },
                ],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );
            self.dispatch_kernel(
                &mut pass,
                Kernel::Finish,
                slot_finish(n),
                &[
                    wgpu::BufferBinding {
                        buffer: &bufs.alpha0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.l0,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.up_b1,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.coverage,
                        offset: 0,
                        size: None,
                    },
                    wgpu::BufferBinding {
                        buffer: &bufs.out,
                        offset: 0,
                        size: None,
                    },
                ],
                w.div_ceil(WORKGROUP),
                h.div_ceil(WORKGROUP),
                1,
            );
        }

        // Read back the fused level 0.
        let out_bytes = (px0 as u64) * 12;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fusion_readback"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        enc.copy_buffer_to_buffer(&bufs.out, 0, &readback, 0, out_bytes);
        self.queue.submit(Some(enc.finish()));

        read_back(&self.device, &readback, out_bytes)
    }

    /// One kernel dispatch: whole-buffer or slice bindings, one uniform
    /// arena slot, optional z-extended grid (the whole-buffer soften
    /// dispatches cover the images on z; every other kernel dispatches z=1).
    #[allow(clippy::too_many_arguments)]
    fn dispatch_kernel<'a>(
        &'a self,
        pass: &mut wgpu::ComputePass<'a>,
        kernel: Kernel,
        slot: u64,
        entries: &[wgpu::BufferBinding<'a>],
        gw: u32,
        gh: u32,
        gz: u32,
    ) {
        let bgl = &self.bgls[kernel_bgl(kernel)];
        let mut resources: Vec<wgpu::BindGroupEntry> = Vec::with_capacity(entries.len() + 1);
        resources.push(wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: self.arena.as_ref().expect("capacity"),
                offset: 0,
                size: Some(std::num::NonZeroU64::new(UNIFORM_SLOT).unwrap()),
            }),
        });
        for (idx, e) in entries.iter().enumerate() {
            resources.push(wgpu::BindGroupEntry {
                binding: idx as u32 + 1,
                resource: wgpu::BindingResource::Buffer(e.clone()),
            });
        }
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fusion_bg"),
            layout: bgl,
            entries: &resources,
        });
        let pl = &self
            .pipelines
            .iter()
            .find(|(k, _)| *k == kernel)
            .expect("pipeline registered")
            .1;
        pass.set_pipeline(pl);
        pass.set_bind_group(
            0,
            &bg,
            &[u32::try_from(slot * UNIFORM_SLOT).expect("slot fits u32")],
        );
        pass.dispatch_workgroups(gw, gh, gz);
    }
}

#[cfg(test)]
pub mod tests {
    //! Kernel goldens vs an f64 CPU mirror of the exact
    //! `fusion_multires.rs` semantics, a full-tile golden + determinism,
    //! anti-vacuous sensitivity, and a perf smoke. Every test errors with
    //! "no wgpu adapter available" / "request_device failed" when the host
    //! has no adapter; lib.rs's test harness turns those into skips
    //! (ADR-0027 contract: execution gates where an adapter exists).

    use super::*;
    use crate::blend::BlendTileInputs;
    use crate::wgpu_device;

    // ------------------------------------------------------------------
    // Pinned tap literals — the exact f32 values of
    // `fusion_multires.rs::gauss_taps()` + the phase-split renormalization
    // (identical to the WGSL literals; see the shader header). Pinned
    // against the core arithmetic by `tap_literals_match_the_core_f32_arithmetic`.
    // ------------------------------------------------------------------
    const REDUCE_TAPS: [f32; 9] = [
        0.0012853811,
        0.014608608,
        0.082907185,
        0.23495369,
        0.33249027,
        0.23495369,
        0.082907185,
        0.014608608,
        0.0012853811,
    ];
    const EVEN_TAPS: [f32; 5] = [
        0.0025662694,
        0.16552457,
        0.6638183,
        0.16552457,
        0.0025662694,
    ];
    const ODD_TAPS: [f32; 4] = [0.029268458, 0.47073153, 0.47073153, 0.029268458];

    /// Re-derives the tap literals with the EXACT f32 arithmetic of
    /// `fusion_multires.rs::gauss_taps()` + the phase-split block in
    /// `FusionMultiResBlender::blend_tile`, so the hardcoded literals (here
    /// and in the shader) cannot silently drift from the core's taps.
    fn derive_taps() -> ([f32; 9], [f32; 5], [f32; 4]) {
        let sigma = 1.2f32;
        let mut taps = [0.0f32; 9];
        let mut sum = 0.0f64;
        for (i, t) in taps.iter_mut().enumerate() {
            let x = i as f32 - 4.0;
            let v = (-(x * x) / (2.0 * sigma * sigma)).exp();
            *t = v;
            sum += f64::from(v);
        }
        for t in taps.iter_mut() {
            *t = (f64::from(*t) / sum) as f32;
        }
        let mut even = [0.0f32; 5];
        let mut odd = [0.0f32; 4];
        let mut even_sum = 0.0f64;
        let mut odd_sum = 0.0f64;
        for (i, &t) in taps.iter().enumerate() {
            let o = i as i64 - 4;
            if o % 2 == 0 {
                even[(o / 2 + 2) as usize] = t;
                even_sum += f64::from(t);
            } else {
                odd[((o + 3) / 2) as usize] = t;
                odd_sum += f64::from(t);
            }
        }
        for t in even.iter_mut() {
            *t = (f64::from(*t) / even_sum) as f32;
        }
        for t in odd.iter_mut() {
            *t = (f64::from(*t) / odd_sum) as f32;
        }
        (taps, even, odd)
    }

    #[test]
    fn tap_literals_match_the_core_f32_arithmetic() {
        let (taps, even, odd) = derive_taps();
        assert_eq!(taps, REDUCE_TAPS, "reduce tap literals drifted");
        assert_eq!(even, EVEN_TAPS, "even expand tap literals drifted");
        assert_eq!(odd, ODD_TAPS, "odd expand tap literals drifted");
    }

    /// Adapter-independent sync gate for the coarse-band f32 mirrors: GAMMA2
    /// and S2 duplicate core's pinned `FUSION_MULTIGRES_GAMMA2` /
    /// `FUSION_MULTIGRES_S2` (see the module doc),
    /// and unlike the end-to-end parity gate this plain `#[test]` runs on
    /// EVERY machine — no wgpu adapter required — so core-side constant
    /// drift cannot survive unnoticed on adapter-less hosts.
    #[test]
    fn fusion_constants_match_the_core_pins() {
        use aurastitch_core::blend::fusion_multires::{
            FUSION_MULTIGRES_GAMMA2, FUSION_MULTIGRES_S2,
        };
        assert!(
            (f64::from(GAMMA2) - FUSION_MULTIGRES_GAMMA2).abs() < 1e-6,
            "GAMMA2 f32 mirror {GAMMA2} drifted from core \
             FUSION_MULTIGRES_GAMMA2 = {FUSION_MULTIGRES_GAMMA2}"
        );
        assert!(
            (f64::from(S2) - FUSION_MULTIGRES_S2).abs() < 1e-6,
            "S2 f32 mirror {S2} drifted from core FUSION_MULTIGRES_S2 = {FUSION_MULTIGRES_S2}"
        );
    }

    const KERNEL_BAR: f32 = 1e-3;

    fn test_device() -> anyhow::Result<(wgpu::Device, wgpu::Queue)> {
        let (device, queue, _info) = pollster::block_on(wgpu_device::request_device(None))?;
        Ok((device, queue))
    }

    /// Deterministic pseudo-random f32 in [-1.5, 1.5] (LCG; no external deps).
    struct Lcg(u64);
    impl Lcg {
        fn next_f32(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let v = ((self.0 >> 33) & 0xffff) as f32 / u16::MAX as f32;
            v * 3.0 - 1.5
        }
        fn fill(&mut self, n: usize) -> Vec<f32> {
            (0..n).map(|_| self.next_f32()).collect()
        }
    }

    // ------------------------------------------------------------------
    // f64 CPU mirrors (exact `fusion_multires.rs` semantics: f64
    // accumulate with f32 store at every boundary; the vertical expand
    // accumulates in f32 like the CPU's `+=` loop).
    // ------------------------------------------------------------------

    fn mirror_reflect(i: i64, n: usize) -> usize {
        let n = n as i64;
        if n == 1 {
            return 0;
        }
        let mut j = i;
        while j < 0 || j >= n {
            if j < 0 {
                j = -j;
            } else {
                j = 2 * n - 2 - j;
            }
        }
        j as usize
    }

    fn mirror_reduce_rgb(field: &[f32], w: usize, h: usize) -> (usize, usize, Vec<f32>) {
        let ow = w.div_ceil(2);
        let oh = h.div_ceil(2);
        let mut tmp = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0f64; 3];
                for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                    let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                    let si = (sy * w + x) * 3;
                    for c in 0..3 {
                        acc[c] += f64::from(field[si + c]) * f64::from(tap);
                    }
                }
                let di = (y * w + x) * 3;
                for c in 0..3 {
                    tmp[di + c] = acc[c] as f32;
                }
            }
        }
        let mut out = vec![0.0f32; ow * oh * 3];
        for y in 0..oh {
            let sy = y * 2;
            for x in 0..ow {
                let mut acc = [0.0f64; 3];
                for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                    let sx = mirror_reflect(x as i64 * 2 + t as i64 - 4, w);
                    let si = (sy * w + sx) * 3;
                    for c in 0..3 {
                        acc[c] += f64::from(tmp[si + c]) * f64::from(tap);
                    }
                }
                let di = (y * ow + x) * 3;
                for c in 0..3 {
                    out[di + c] = acc[c] as f32;
                }
            }
        }
        (ow, oh, out)
    }

    fn mirror_reduce_scalar(field: &[f32], w: usize, h: usize) -> (usize, usize, Vec<f32>) {
        let ow = w.div_ceil(2);
        let oh = h.div_ceil(2);
        let mut tmp = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0f64;
                for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                    let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                    acc += f64::from(field[sy * w + x]) * f64::from(tap);
                }
                tmp[y * w + x] = acc as f32;
            }
        }
        let mut out = vec![0.0f32; ow * oh];
        for y in 0..oh {
            let sy = y * 2;
            for x in 0..ow {
                let mut acc = 0.0f64;
                for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                    let sx = mirror_reflect(x as i64 * 2 + t as i64 - 4, w);
                    acc += f64::from(tmp[sy * w + sx]) * f64::from(tap);
                }
                out[y * ow + x] = acc as f32;
            }
        }
        (ow, oh, out)
    }

    /// Vertical expand (sw, sh) -> tmp (sw x dh): f32 accumulation into the
    /// tmp cells (exactly the CPU's `+=` loop), out-of-range taps DROPPED.
    fn mirror_expand_v_rgb(src: &[f32], sw: usize, sh: usize, dh: usize) -> Vec<f32> {
        let mut tmp = vec![0.0f32; sw * dh * 3];
        for y in 0..dh {
            let i = (y / 2) as i64;
            let (taps, base): (&[f32], i64) = if y % 2 == 0 {
                (&EVEN_TAPS[..], i - 2)
            } else {
                (&ODD_TAPS[..], i - 1)
            };
            for (k, &wt) in taps.iter().enumerate() {
                let s = base + k as i64;
                if s >= 0 && (s as usize) < sh {
                    let row = (s as usize) * sw;
                    for x in 0..sw {
                        let si = (row + x) * 3;
                        let di = (y * sw + x) * 3;
                        tmp[di] += wt * src[si];
                        tmp[di + 1] += wt * src[si + 1];
                        tmp[di + 2] += wt * src[si + 2];
                    }
                }
            }
        }
        tmp
    }

    /// Horizontal expand tmp (sw x dh) -> (dw x dh): f64 accumulate, f32
    /// store (exact CPU semantics).
    fn mirror_expand_h_rgb(tmp: &[f32], sw: usize, dw: usize, dh: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; dw * dh * 3];
        for y in 0..dh {
            for x in 0..dw {
                let j = (x / 2) as i64;
                let (taps, base): (&[f32], i64) = if x % 2 == 0 {
                    (&EVEN_TAPS[..], j - 2)
                } else {
                    (&ODD_TAPS[..], j - 1)
                };
                let mut acc = [0.0f64; 3];
                for (k, &wt) in taps.iter().enumerate() {
                    let s = base + k as i64;
                    if s >= 0 && (s as usize) < sw {
                        let si = (y * sw + s as usize) * 3;
                        for c in 0..3 {
                            acc[c] += f64::from(tmp[si + c]) * f64::from(wt);
                        }
                    }
                }
                let di = (y * dw + x) * 3;
                for c in 0..3 {
                    out[di + c] = acc[c] as f32;
                }
            }
        }
        out
    }

    /// Fused horizontal expand + laplacian subtract: a - expand_h(tmp).
    /// The subtract is one f32 op on stored f32 values (exact reorder).
    fn mirror_expand_h_sub_rgb(
        a: &[f32],
        tmp: &[f32],
        sw: usize,
        dw: usize,
        dh: usize,
    ) -> Vec<f32> {
        let up = mirror_expand_h_rgb(tmp, sw, dw, dh);
        a.iter().zip(&up).map(|(x, y)| x - y).collect()
    }

    /// fusion_alpha mirror: CPU effective-weight + normalization semantics
    /// (`effective_weight` = f32 product widened to f64; total in f64;
    /// normalized alpha stored f32; mask = alpha > 0; coverage = total > 0).
    fn mirror_alpha(
        weights: &[f32],
        scores: Option<&[f32]>,
        n: usize,
        px: usize,
        stride_scalar_elems: usize,
    ) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        let mut alpha = vec![0f32; n * stride_scalar_elems];
        let mut mask = vec![0f32; n * stride_scalar_elems];
        let mut coverage = vec![0f32; px];
        for p in 0..px {
            let mut total = 0.0f64;
            for i in 0..n {
                let w = weights[i * stride_scalar_elems + p].max(0.0);
                let wv = match scores {
                    Some(s) => w * s[i * stride_scalar_elems + p].max(0.0),
                    None => w,
                };
                let wv = f64::from(wv);
                if wv <= 0.0 {
                    continue;
                }
                alpha[i * stride_scalar_elems + p] = wv as f32;
                total += wv;
            }
            if total > 0.0 {
                let inv = 1.0 / total;
                for i in 0..n {
                    let a = f64::from(alpha[i * stride_scalar_elems + p]);
                    if a <= 0.0 {
                        continue;
                    }
                    alpha[i * stride_scalar_elems + p] = (a * inv) as f32;
                    mask[i * stride_scalar_elems + p] = 1.0;
                }
                coverage[p] = 1.0;
            }
        }
        (alpha, mask, coverage)
    }

    /// fusion_coarse mirror (membership-mass m2, f64 throughout, f32 store).
    #[allow(clippy::too_many_arguments)] // mirrors the CPU operand plumbing
    fn mirror_coarse(
        a2: &[f32],
        mu2: &[f32],
        g2: &[f32],
        n: usize,
        px2: usize,
        stride_s_elems: usize,
        stride_r_elems: usize,
        gamma: f64,
        s: f64,
    ) -> Vec<f32> {
        let mut m2 = vec![0f32; px2 * 3];
        for p2 in 0..px2 {
            let mut s_mass = 0.0f64;
            let mut k_mass = 0.0f64;
            for i in 0..n {
                s_mass += f64::from(a2[i * stride_s_elems + p2]);
                k_mass += f64::from(mu2[i * stride_s_elems + p2]);
            }
            if k_mass <= 0.0 {
                continue;
            }
            let inv_k = 1.0 / k_mass;
            let mut mean = [0.0f64; 3];
            let mut exc = [0.0f64; 3];
            for i in 0..n {
                let a2v = f64::from(a2[i * stride_s_elems + p2]);
                let mu2v = f64::from(mu2[i * stride_s_elems + p2]);
                let center = s_mass * mu2v * inv_k;
                for c in 0..3 {
                    let v = f64::from(g2[i * stride_r_elems + p2 * 3 + c]);
                    mean[c] += mu2v * v;
                    exc[c] += (a2v - center) * v;
                }
            }
            for c in 0..3 {
                m2[p2 * 3 + c] = (gamma * s_mass * inv_k * mean[c] + s * exc[c]) as f32;
            }
        }
        m2
    }

    /// fusion_band1 mirror: b1 = sum alpha^1 * L^1 (skip alpha <= 0) + up(m2).
    fn mirror_band1(
        a1: &[f32],
        l1: &[f32],
        up_m2: &[f32],
        n: usize,
        px1: usize,
        stride_s_elems: usize,
        stride_r_elems: usize,
    ) -> Vec<f32> {
        let mut b1 = vec![0f32; px1 * 3];
        for p1 in 0..px1 {
            let mut acc = [0.0f64; 3];
            for i in 0..n {
                let a = f64::from(a1[i * stride_s_elems + p1]);
                if a <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    acc[c] += a * f64::from(l1[i * stride_r_elems + p1 * 3 + c]);
                }
            }
            for c in 0..3 {
                b1[p1 * 3 + c] = (acc[c] + f64::from(up_m2[p1 * 3 + c])) as f32;
            }
        }
        b1
    }

    /// fusion_finish mirror: out = sum alpha^0 * L^0 + up(b1), clamped
    /// [0,1] where covered; exact 0 where coverage <= 0.
    #[allow(clippy::too_many_arguments)] // mirrors the CPU operand plumbing
    fn mirror_finish(
        a0: &[f32],
        l0: &[f32],
        up_b1: &[f32],
        coverage: &[f32],
        n: usize,
        px0: usize,
        stride_s_elems: usize,
        stride_r_elems: usize,
    ) -> Vec<f32> {
        let mut out = vec![0f32; px0 * 3];
        for p in 0..px0 {
            if coverage[p] <= 0.0 {
                continue; // stays exactly 0
            }
            let mut acc = [0.0f64; 3];
            for i in 0..n {
                let a = f64::from(a0[i * stride_s_elems + p]);
                if a <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    acc[c] += a * f64::from(l0[i * stride_r_elems + p * 3 + c]);
                }
            }
            for c in 0..3 {
                out[p * 3 + c] = (acc[c] + f64::from(up_b1[p * 3 + c])).clamp(0.0, 1.0) as f32;
            }
        }
        out
    }

    /// Feather-weight softening, f64 box blur exactly like
    /// `aurastitch_core::blend::soften_weights` (clamped edges, horizontal
    /// pass then vertical pass, f32 output).
    fn mirror_soften(weights: &[f32], w: usize, h: usize, radius: u32) -> Vec<f32> {
        if radius == 0 {
            return weights.to_vec();
        }
        let r = radius as usize;
        let window = 2 * r + 1;
        let window_f = window as f64;
        let mut tmp = vec![0.0f64; w * h];
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let mut acc = 0.0f64;
                for dx in -(r as i32)..=(r as i32) {
                    let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    acc += weights[row + sx] as f64;
                }
                tmp[row + x] = acc / window_f;
            }
        }
        let mut out = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0f64;
                for dy in -(r as i32)..=(r as i32) {
                    let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    acc += tmp[sy * w + x];
                }
                out[y * w + x] = (acc / window_f) as f32;
            }
        }
        out
    }

    /// Full-tile inputs for the mirrors (raw weights, like
    /// [`PreparedTileInputs`]).
    struct MirrorInputs<'a> {
        tile_w: u32,
        tile_h: u32,
        image_tiles_rgb: &'a [Vec<f32>],
        weight_tiles: &'a [Vec<f32>],
        score_tiles: Option<&'a [Vec<f32>]>,
        /// Per-image validity masks (mirror of [`PreparedTileInputs`]).
        validity_tiles: Option<&'a [Vec<u8>]>,
        feather_radius: u16,
        /// Coarse-band constants (defaults = the shipped pins; the
        /// anti-vacuous test perturbs gamma).
        gamma: f64,
        s: f64,
    }

    impl<'a> MirrorInputs<'a> {
        fn from_prepared(inputs: &'a PreparedTileInputs<'a>) -> Self {
            Self {
                tile_w: inputs.tile_w,
                tile_h: inputs.tile_h,
                image_tiles_rgb: inputs.image_tiles_rgb,
                weight_tiles: inputs.weight_tiles,
                score_tiles: inputs.score_tiles,
                validity_tiles: inputs.validity_tiles,
                feather_radius: inputs.feather_radius,
                gamma: f64::from(GAMMA2),
                s: f64::from(S2),
            }
        }

        fn with_gamma(&self, gamma: f64) -> MirrorInputs<'a> {
            MirrorInputs {
                gamma,
                ..MirrorInputs::from_fields(self)
            }
        }

        fn from_fields(m: &MirrorInputs<'a>) -> MirrorInputs<'a> {
            MirrorInputs {
                tile_w: m.tile_w,
                tile_h: m.tile_h,
                image_tiles_rgb: m.image_tiles_rgb,
                weight_tiles: m.weight_tiles,
                score_tiles: m.score_tiles,
                validity_tiles: m.validity_tiles,
                feather_radius: m.feather_radius,
                gamma: m.gamma,
                s: m.s,
            }
        }
    }

    /// The complete CPU-operator mirror: line-for-line against
    /// `FusionMultiResBlender::blend_tile` (taps, reflect, phase-split
    /// expand, alpha normalization, membership-mass m2, collapse, clamp,
    /// holes) with the pinned f64-accumulate/f32-store boundaries.
    fn mirror_fusion_tile(inputs: &MirrorInputs) -> Vec<f32> {
        let w = inputs.tile_w as usize;
        let h = inputs.tile_h as usize;
        let px = w * h;
        let n = inputs.image_tiles_rgb.len().min(inputs.weight_tiles.len());
        let score_tiles = inputs.score_tiles.filter(|s| s.len() >= n).map(|s| &s[..n]);
        // Softened weights (CPU f64 box blur; radius 0 = identity), then the
        // CPU `softened_weights` validity clip, PER IMAGE (`v.get(i)` — an
        // image missing from a shorter set is fully valid): weight 0 exactly
        // where the u8 mask is 0, kept verbatim everywhere else.
        let softened: Vec<Vec<f32>> = if inputs.feather_radius > 0 {
            inputs
                .weight_tiles
                .iter()
                .take(n)
                .enumerate()
                .map(|(i, wt)| {
                    let s = mirror_soften(wt, w, h, u32::from(inputs.feather_radius));
                    match inputs.validity_tiles.and_then(|v| v.get(i)) {
                        Some(validity) => {
                            let mut clipped = s;
                            for (o, &valid) in clipped.iter_mut().zip(validity.iter().take(px)) {
                                if valid == 0 {
                                    *o = 0.0;
                                }
                            }
                            clipped
                        }
                        None => s,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let weight_at = |i: usize, p: usize| -> f32 {
            if softened.is_empty() {
                inputs.weight_tiles[i][p]
            } else {
                softened[i][p]
            }
        };

        // Alpha normalization (f64 total, f32 stores).
        let mut alpha = vec![vec![0.0f32; px]; n];
        let mut coverage = vec![0.0f32; px];
        for p in 0..px {
            let mut total = 0.0f64;
            for (i, alpha_i) in alpha.iter_mut().enumerate().take(n) {
                let raw = weight_at(i, p);
                let wv = match score_tiles {
                    Some(s) => raw.max(0.0) * s[i][p].max(0.0),
                    None => raw.max(0.0),
                };
                let wv = f64::from(wv);
                if wv <= 0.0 {
                    continue;
                }
                alpha_i[p] = wv as f32;
                total += wv;
            }
            if total > 0.0 {
                let inv = 1.0 / total;
                for alpha_i in alpha.iter_mut().take(n) {
                    let a = f64::from(alpha_i[p]);
                    if a <= 0.0 {
                        continue;
                    }
                    alpha_i[p] = (a * inv) as f32;
                }
                coverage[p] = 1.0;
            }
        }

        // Per-candidate laplacian pyramids + alpha/mask pyramids.
        let mut lap: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
        let mut alpha_pyr: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
        let mut mu_pyr: Vec<Vec<(usize, usize, Vec<f32>)>> = Vec::with_capacity(n);
        for (i, alpha_i) in alpha.iter().enumerate().take(n) {
            let tiles = &inputs.image_tiles_rgb[i];
            let (w1, h1, g1) = mirror_reduce_rgb(tiles, w, h);
            let (w2, h2, g2) = mirror_reduce_rgb(&g1, w1, h1);
            let l0 = {
                let tmp = mirror_expand_v_rgb(&g1, w1, h1, h);
                let up = mirror_expand_h_rgb(&tmp, w1, w, h);
                tiles
                    .iter()
                    .zip(&up)
                    .map(|(d, u)| d - u)
                    .collect::<Vec<f32>>()
            };
            let l1 = {
                let tmp = mirror_expand_v_rgb(&g2, w2, h2, h1);
                let up = mirror_expand_h_rgb(&tmp, w2, w1, h1);
                g1.iter().zip(&up).map(|(d, u)| d - u).collect::<Vec<f32>>()
            };
            lap.push(vec![(w, h, l0), (w1, h1, l1), (w2, h2, g2)]);
            // Alpha pyramid: level 0 is the field, then chained reduces.
            {
                let mut pyr = Vec::with_capacity(3);
                pyr.push((w, h, alpha_i.clone()));
                let (aw, ah, a1) = mirror_reduce_scalar(alpha_i, w, h);
                pyr.push((aw, ah, a1));
                let (aw2, ah2, a2) = mirror_reduce_scalar(&pyr[1].2, aw, ah);
                pyr.push((aw2, ah2, a2));
                alpha_pyr.push(pyr);
            }
            // Membership-mass pyramid: reduce^2 of the alpha > 0 mask.
            {
                let mask: Vec<f32> = alpha_i
                    .iter()
                    .map(|&a| if a > 0.0 { 1.0 } else { 0.0 })
                    .collect();
                let mut pyr = Vec::with_capacity(3);
                pyr.push((w, h, mask));
                let (mw, mh, m1) = mirror_reduce_scalar(&pyr[0].2, w, h);
                pyr.push((mw, mh, m1));
                let (mw2, mh2, m2) = mirror_reduce_scalar(&pyr[1].2, mw, mh);
                pyr.push((mw2, mh2, m2));
                mu_pyr.push(pyr);
            }
        }

        // Level 2 (coarse Gaussian), membership-mass form.
        let (mw, mh, _) = lap[0][2];
        let px2 = mw * mh;
        let mut m2 = vec![0.0f32; px2 * 3];
        for p2 in 0..px2 {
            let mut s_mass = 0.0f64;
            let mut k_mass = 0.0f64;
            for (alpha_pyr_i, mu_pyr_i) in alpha_pyr.iter().zip(&mu_pyr).take(n) {
                s_mass += f64::from(alpha_pyr_i[2].2[p2]);
                k_mass += f64::from(mu_pyr_i[2].2[p2]);
            }
            if k_mass <= 0.0 {
                continue;
            }
            let inv_k = 1.0 / k_mass;
            let mut mean = [0.0f64; 3];
            let mut exc = [0.0f64; 3];
            for i in 0..n {
                let a2 = f64::from(alpha_pyr[i][2].2[p2]);
                let mu2 = f64::from(mu_pyr[i][2].2[p2]);
                let center = s_mass * mu2 * inv_k;
                for c in 0..3 {
                    let v = f64::from(lap[i][2].2[p2 * 3 + c]);
                    mean[c] += mu2 * v;
                    exc[c] += (a2 - center) * v;
                }
            }
            for c in 0..3 {
                m2[p2 * 3 + c] =
                    (inputs.gamma * s_mass * inv_k * mean[c] + inputs.s * exc[c]) as f32;
            }
        }

        // Collapse: fused = c0 + expand(c1 + expand(m2)) = c0 + expand(c1)
        // + upchain2(m2) (expand is linear; the add split is exact).
        let (w1, h1, _) = lap[0][1];
        let up_m2 = {
            let tmp = mirror_expand_v_rgb(&m2, mw, mh, h1);
            mirror_expand_h_rgb(&tmp, mw, w1, h1)
        };
        let mut b1 = vec![0.0f32; w1 * h1 * 3];
        for p1 in 0..w1 * h1 {
            let mut acc = [0.0f64; 3];
            for (i, ap) in alpha_pyr.iter().enumerate().take(n) {
                let a1 = f64::from(ap[1].2[p1]);
                if a1 <= 0.0 {
                    continue;
                }
                for (c, acc_c) in acc.iter_mut().enumerate() {
                    *acc_c += a1 * f64::from(lap[i][1].2[p1 * 3 + c]);
                }
            }
            for (c, acc_c) in acc.iter().enumerate() {
                b1[p1 * 3 + c] = (*acc_c + f64::from(up_m2[p1 * 3 + c])) as f32;
            }
        }
        let up_b1 = {
            let tmp = mirror_expand_v_rgb(&b1, w1, h1, h);
            mirror_expand_h_rgb(&tmp, w1, w, h)
        };
        let mut out = vec![0.0f32; px * 3];
        for p in 0..px {
            if coverage[p] <= 0.0 {
                continue; // hole: exactly 0
            }
            let mut acc = [0.0f64; 3];
            for (i, alpha_i) in alpha.iter().enumerate().take(n) {
                let a0 = f64::from(alpha_i[p]);
                if a0 <= 0.0 {
                    continue;
                }
                for (c, acc_c) in acc.iter_mut().enumerate() {
                    *acc_c += a0 * f64::from(lap[i][0].2[p * 3 + c]);
                }
            }
            for (c, acc_c) in acc.iter().enumerate() {
                out[p * 3 + c] = (*acc_c + f64::from(up_b1[p * 3 + c])).clamp(0.0, 1.0) as f32;
            }
        }
        out
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max)
    }

    // Single-kernel dispatch harness: builds fresh buffers, runs one
    // dispatch, reads the destination back (mirrors blend.rs's golden_run).
    fn golden_run(
        blender: &GpuFusionMultiResBlender,
        kernel: Kernel,
        p: FusionParams,
        reads: &[(u32, Vec<f32>)],
        dst_binding: u32,
        dst_init: &[f32],
        dst_len: usize,
    ) -> anyhow::Result<Vec<f32>> {
        let device = &blender.device;
        let queue = &blender.queue;

        let mut uniform = [0u8; UNIFORM_SLOT as usize];
        uniform[..std::mem::size_of::<FusionParams>()].copy_from_slice(bytemuck::bytes_of(&p));
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fusion_golden_uniform"),
            contents: &uniform,
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let src_bufs: Vec<wgpu::Buffer> = reads
            .iter()
            .map(|(_, r)| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("fusion_golden_src"),
                    contents: bytemuck::cast_slice(r),
                    usage: wgpu::BufferUsages::STORAGE,
                })
            })
            .collect();
        let dst = if dst_init.is_empty() {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("fusion_golden_dst"),
                size: ((dst_len * 4) as u64).max(4),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        } else {
            debug_assert_eq!(dst_init.len(), dst_len);
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fusion_golden_dst"),
                contents: bytemuck::cast_slice(dst_init),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            })
        };

        let bgl = &blender.bgls[kernel_bgl(kernel)];
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: ubuf.as_entire_binding(),
        }];
        for (i, b) in src_bufs.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: reads[i].0,
                resource: b.as_entire_binding(),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: dst_binding,
            resource: dst.as_entire_binding(),
        });
        entries.sort_by_key(|e| e.binding);
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fusion_golden_bg"),
            layout: bgl,
            entries: &entries,
        });
        let pl = &blender
            .pipelines
            .iter()
            .find(|(k, _)| *k == kernel)
            .expect("pipeline registered")
            .1;

        let out_bytes = (dst_len * 4) as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fusion_golden_readback"),
            size: out_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("fusion_golden_enc"),
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_golden_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pl);
            pass.set_bind_group(0, &bg, &[0]);
            pass.dispatch_workgroups(p.dst_w.div_ceil(WORKGROUP), p.dst_h.div_ceil(WORKGROUP), 1);
        }
        enc.copy_buffer_to_buffer(&dst, 0, &readback, 0, out_bytes);
        queue.submit(Some(enc.finish()));
        read_back(device, &readback, out_bytes)
    }

    fn params(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> FusionParams {
        FusionParams {
            src_w,
            src_h,
            dst_w,
            dst_h,
            ..Default::default()
        }
    }

    /// fusion_alpha's dedicated golden harness: three read_write destinations
    /// (alpha, mask, coverage) that are read back and concatenated in kernel
    /// binding order for the single mirror comparison.
    fn golden_run_alpha(
        blender: &GpuFusionMultiResBlender,
        p: FusionParams,
        weights: &[f32],
        scores: &[f32],
        alpha_len: usize,
        mask_len: usize,
        cov_len: usize,
    ) -> anyhow::Result<Vec<f32>> {
        let device = &blender.device;
        let queue = &blender.queue;

        let mut uniform = [0u8; UNIFORM_SLOT as usize];
        uniform[..std::mem::size_of::<FusionParams>()].copy_from_slice(bytemuck::bytes_of(&p));
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fusion_alpha_golden_uniform"),
            contents: &uniform,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mk_src = |label, data: &[f32]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(data),
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let w_buf = mk_src("fusion_alpha_golden_w", weights);
        let s_buf = mk_src("fusion_alpha_golden_s", scores);
        let mk_dst = |label, len: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: ((len * 4) as u64).max(4),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let alpha_dst = mk_dst("fusion_alpha_golden_alpha", alpha_len);
        let mask_dst = mk_dst("fusion_alpha_golden_mask", mask_len);
        let cov_dst = mk_dst("fusion_alpha_golden_cov", cov_len);

        let bgl = &blender.bgls[kernel_bgl(Kernel::Alpha)];
        let entries = [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: w_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: s_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: alpha_dst.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: mask_dst.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: cov_dst.as_entire_binding(),
            },
        ];
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fusion_alpha_golden_bg"),
            layout: bgl,
            entries: &entries,
        });
        let pl = &blender
            .pipelines
            .iter()
            .find(|(k, _)| *k == Kernel::Alpha)
            .expect("pipeline registered")
            .1;

        let readback_bytes = ((alpha_len + mask_len + cov_len) * 4) as u64;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fusion_alpha_golden_readback"),
            size: readback_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("fusion_alpha_golden_enc"),
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fusion_alpha_golden_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pl);
            pass.set_bind_group(0, &bg, &[0]);
            pass.dispatch_workgroups(p.dst_w.div_ceil(WORKGROUP), p.dst_h.div_ceil(WORKGROUP), 1);
        }
        // alpha || mask || coverage in kernel binding order.
        let mut off = 0u64;
        for (buf, len) in [
            (&alpha_dst, alpha_len),
            (&mask_dst, mask_len),
            (&cov_dst, cov_len),
        ] {
            enc.copy_buffer_to_buffer(buf, 0, &readback, off, (len * 4) as u64);
            off += (len * 4) as u64;
        }
        queue.submit(Some(enc.finish()));
        read_back(device, &readback, readback_bytes)
    }

    // ------------------------------------------------------------------
    // The harness-referenced gates (aurastitch-gpu/src/lib.rs).
    // ------------------------------------------------------------------

    /// Kernel-level goldens: every kernel vs an f64 CPU mirror evaluated at
    /// the same operands (fixed tap order). Bar 1e-3 linear — same bar as
    /// the warp/multiband kernels (ADR-0026/0027); measured residual is f32
    /// accumulation noise (~1e-6).
    pub fn gpu_fusion_kernels_match_f64_reference() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let blender = GpuFusionMultiResBlender::new(device, queue)?;
        let mut rng = Lcg(0x9E3779B97F4A7C15);
        // Per-kernel-family residual trackers for the summary eprintln.
        let mut d_reduce = 0.0f32;
        let mut d_expand = 0.0f32;
        let mut d_alpha = 0.0f32;
        let mut d_coarse = 0.0f32;
        let mut d_band1 = 0.0f32;

        // reduce_v_rgb + reduce_h_rgb (odd and even source dims).
        for (sw, sh) in [(17u32, 12u32), (16u32, 11u32)] {
            let src = rng.fill((sw * sh * 3) as usize);
            let got_v = golden_run(
                &blender,
                Kernel::ReduceVRgb,
                params(sw, sh, sw, sh),
                &[(1, src.clone())],
                2,
                &[],
                (sw * sh * 3) as usize,
            )?;
            // Mirror: vertical pass only (full-res tmp).
            let mut tmp = vec![0.0f32; (sw * sh) as usize * 3];
            {
                let (w, h) = (sw as usize, sh as usize);
                for y in 0..h {
                    for x in 0..w {
                        let mut acc = [0.0f64; 3];
                        for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                            let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                            let si = (sy * w + x) * 3;
                            for c in 0..3 {
                                acc[c] += f64::from(src[si + c]) * f64::from(tap);
                            }
                        }
                        let di = (y * w + x) * 3;
                        for c in 0..3 {
                            tmp[di + c] = acc[c] as f32;
                        }
                    }
                }
            }
            let d = max_abs_diff(&got_v, &tmp);
            d_reduce = d_reduce.max(d);
            assert!(
                d <= KERNEL_BAR,
                "reduce_v_rgb {sw}x{sh} diff {d} > {KERNEL_BAR}"
            );

            let (dw, dh) = (sw.div_ceil(2), sh.div_ceil(2));
            let got_h = golden_run(
                &blender,
                Kernel::ReduceHRgb,
                params(sw, sh, dw, dh),
                &[(1, tmp.clone())],
                2,
                &[],
                (dw * dh * 3) as usize,
            )?;
            let (_, _, want) = mirror_reduce_rgb(&src, sw as usize, sh as usize);
            let d = max_abs_diff(&got_h, &want);
            d_reduce = d_reduce.max(d);
            assert!(
                d <= KERNEL_BAR,
                "reduce_h_rgb {sw}x{sh} diff {d} > {KERNEL_BAR}"
            );
        }

        // reduce_v_scalar + reduce_h_scalar.
        for (sw, sh) in [(17u32, 12u32), (9u32, 5u32)] {
            let src = rng.fill((sw * sh) as usize);
            let got_v = golden_run(
                &blender,
                Kernel::ReduceVScalar,
                params(sw, sh, sw, sh),
                &[(1, src.clone())],
                2,
                &[],
                (sw * sh) as usize,
            )?;
            let mut tmp = vec![0.0f32; (sw * sh) as usize];
            {
                let (w, h) = (sw as usize, sh as usize);
                for y in 0..h {
                    for x in 0..w {
                        let mut acc = 0.0f64;
                        for (t, &tap) in REDUCE_TAPS.iter().enumerate() {
                            let sy = mirror_reflect(y as i64 + t as i64 - 4, h);
                            acc += f64::from(src[sy * w + x]) * f64::from(tap);
                        }
                        tmp[y * w + x] = acc as f32;
                    }
                }
            }
            let d = max_abs_diff(&got_v, &tmp);
            d_reduce = d_reduce.max(d);
            assert!(
                d <= KERNEL_BAR,
                "reduce_v_scalar {sw}x{sh} diff {d} > {KERNEL_BAR}"
            );

            let (dw, dh) = (sw.div_ceil(2), sh.div_ceil(2));
            let got_h = golden_run(
                &blender,
                Kernel::ReduceHScalar,
                params(sw, sh, dw, dh),
                &[(1, tmp.clone())],
                2,
                &[],
                (dw * dh) as usize,
            )?;
            let (_, _, want) = mirror_reduce_scalar(&src, sw as usize, sh as usize);
            let d = max_abs_diff(&got_h, &want);
            d_reduce = d_reduce.max(d);
            assert!(
                d <= KERNEL_BAR,
                "reduce_h_scalar {sw}x{sh} diff {d} > {KERNEL_BAR}"
            );
        }

        // expand_v_rgb + expand_h_rgb (out-of-range taps dropped at the
        // edges; interior preserves constants).
        let (sw, sh) = (11u32, 7u32);
        let src = rng.fill((sw * sh * 3) as usize);
        let dh = (sh as usize) * 2;
        let got_v = golden_run(
            &blender,
            Kernel::ExpandVRgb,
            params(sw, sh, sw, dh as u32),
            &[(1, src.clone())],
            2,
            &[],
            (sw as usize * dh) * 3,
        )?;
        let tmp = mirror_expand_v_rgb(&src, sw as usize, sh as usize, dh);
        let d = max_abs_diff(&got_v, &tmp);
        d_expand = d_expand.max(d);
        assert!(d <= KERNEL_BAR, "expand_v_rgb diff {d} > {KERNEL_BAR}");

        let dw = (sw as usize) * 2;
        let got_h = golden_run(
            &blender,
            Kernel::ExpandHRgb,
            params(sw, sh, dw as u32, dh as u32),
            &[(1, tmp.clone())],
            2,
            &[],
            dw * dh * 3,
        )?;
        let want = mirror_expand_h_rgb(&tmp, sw as usize, dw, dh);
        let d = max_abs_diff(&got_h, &want);
        d_expand = d_expand.max(d);
        assert!(d <= KERNEL_BAR, "expand_h_rgb diff {d} > {KERNEL_BAR}");

        // expand_sub_rgb (laplacian subtract fused into the horizontal
        // expand).
        let a = rng.fill(dw * dh * 3);
        let got = golden_run(
            &blender,
            Kernel::ExpandSubRgb,
            params(sw, sh, dw as u32, dh as u32),
            &[(1, a.clone()), (2, tmp.clone())],
            3,
            &[],
            dw * dh * 3,
        )?;
        let want = mirror_expand_h_sub_rgb(&a, &tmp, sw as usize, dw, dh);
        let d = max_abs_diff(&got, &want);
        d_expand = d_expand.max(d);
        assert!(d <= KERNEL_BAR, "expand_sub_rgb diff {d} > {KERNEL_BAR}");

        // fusion_alpha: with and without scores; negative/zero weights
        // exercise the skip + zero-default paths.
        for has_scores in [false, true] {
            let (w, h, n) = (13u32, 9u32, 4u32);
            let px = (w * h) as usize;
            let stride_elems = (stride_scalar_bytes(u64::from(w * h)) / 4) as usize;
            let mut wgt = vec![0f32; n as usize * stride_elems];
            let mut scores = vec![0f32; n as usize * stride_elems];
            for i in 0..n as usize {
                let mut ww = rng.fill(px);
                if i == 1 {
                    for (p, v) in ww.iter_mut().enumerate() {
                        if p % 5 == 0 {
                            *v = 0.0;
                        } else if p % 7 == 0 {
                            *v = -0.5;
                        }
                    }
                }
                wgt[i * stride_elems..i * stride_elems + px].copy_from_slice(&ww);
                let mut ss = rng.fill(px);
                if has_scores && i == 2 {
                    for (p, s) in ss.iter_mut().enumerate() {
                        if p % 3 == 0 {
                            *s = -1.0;
                        }
                    }
                }
                scores[i * stride_elems..i * stride_elems + px].copy_from_slice(&ss);
            }
            let got = golden_run_alpha(
                &blender,
                FusionParams {
                    dst_w: w,
                    dst_h: h,
                    n_images: n,
                    has_scores: u32::from(has_scores),
                    stride_scalar: stride_elems as u32,
                    ..Default::default()
                },
                &wgt,
                &scores,
                n as usize * stride_elems,
                n as usize * stride_elems,
                px,
            )?;
            // The readback holds alpha || mask || coverage in binding order.
            let (want_alpha, want_mask, want_cov) = mirror_alpha(
                &wgt,
                has_scores.then_some(&scores[..]),
                n as usize,
                px,
                stride_elems,
            );
            let want: Vec<f32> = want_alpha
                .into_iter()
                .chain(want_mask)
                .chain(want_cov)
                .collect();
            let d = max_abs_diff(&got, &want);
            d_alpha = d_alpha.max(d);
            assert!(
                d <= KERNEL_BAR,
                "fusion_alpha (scores={has_scores}) diff {d} > {KERNEL_BAR}"
            );
        }

        // fusion_coarse: real-ish alpha/mass planes (zeros exercise the
        // K <= 0 leave-0 path).
        let (w2, h2, n) = (7u32, 5u32, 3u32);
        let px2 = (w2 * h2) as usize;
        let stride_s_elems = (stride_scalar_bytes(u64::from(w2 * h2)) / 4) as usize;
        let stride_r_elems = (stride_rgb_bytes(u64::from(w2 * h2)) / 4) as usize;
        let mut a2 = vec![0f32; n as usize * stride_s_elems];
        let mut mu2 = vec![0f32; n as usize * stride_s_elems];
        let mut g2 = vec![0f32; n as usize * stride_r_elems];
        for i in 0..n as usize {
            let av = rng
                .fill(px2)
                .into_iter()
                .map(|v| v * 0.3 + 0.4)
                .collect::<Vec<_>>();
            a2[i * stride_s_elems..i * stride_s_elems + px2].copy_from_slice(&av);
            let mut mv = av.clone();
            for (p, v) in mv.iter_mut().enumerate() {
                if p % 4 == 0 {
                    *v = 0.0; // non-members exercise the mass form
                }
            }
            mu2[i * stride_s_elems..i * stride_s_elems + px2].copy_from_slice(&mv);
            let gv = rng.fill(px2 * 3);
            g2[i * stride_r_elems..i * stride_r_elems + px2 * 3].copy_from_slice(&gv);
        }
        let got = golden_run(
            &blender,
            Kernel::Coarse,
            FusionParams {
                dst_w: w2,
                dst_h: h2,
                n_images: n,
                stride_rgb: stride_r_elems as u32,
                stride_scalar: stride_s_elems as u32,
                gamma: GAMMA2,
                s: S2,
                ..Default::default()
            },
            &[(1, a2.clone()), (2, mu2.clone()), (3, g2.clone())],
            4,
            &[],
            px2 * 3,
        )?;
        let want = mirror_coarse(
            &a2,
            &mu2,
            &g2,
            n as usize,
            px2,
            stride_s_elems,
            stride_r_elems,
            f64::from(GAMMA2),
            f64::from(S2),
        );
        let d = max_abs_diff(&got, &want);
        d_coarse = d_coarse.max(d);
        assert!(d <= KERNEL_BAR, "fusion_coarse diff {d} > {KERNEL_BAR}");

        // fusion_band1.
        let (w1, h1) = (11u32, 7u32);
        let px1 = (w1 * h1) as usize;
        let stride_s1 = (stride_scalar_bytes(u64::from(w1 * h1)) / 4) as usize;
        let stride_r1 = (stride_rgb_bytes(u64::from(w1 * h1)) / 4) as usize;
        let mut a1 = vec![0f32; n as usize * stride_s1];
        let mut l1 = vec![0f32; n as usize * stride_r1];
        for i in 0..n as usize {
            let av = rng
                .fill(px1)
                .into_iter()
                .map(|v| v * 0.4 + 0.45)
                .collect::<Vec<_>>();
            a1[i * stride_s1..i * stride_s1 + px1].copy_from_slice(&av);
            let lv = rng.fill(px1 * 3);
            l1[i * stride_r1..i * stride_r1 + px1 * 3].copy_from_slice(&lv);
        }
        let up_m2 = rng.fill(px1 * 3);
        let got = golden_run(
            &blender,
            Kernel::Band1,
            FusionParams {
                dst_w: w1,
                dst_h: h1,
                n_images: n,
                stride_rgb: stride_r1 as u32,
                stride_scalar: stride_s1 as u32,
                ..Default::default()
            },
            &[(1, a1.clone()), (2, l1.clone()), (3, up_m2.clone())],
            4,
            &[],
            px1 * 3,
        )?;
        let want = mirror_band1(&a1, &l1, &up_m2, n as usize, px1, stride_s1, stride_r1);
        let d = max_abs_diff(&got, &want);
        d_band1 = d_band1.max(d);
        assert!(d <= KERNEL_BAR, "fusion_band1 diff {d} > {KERNEL_BAR}");

        // fusion_finish (holes exercise the exact-0 path; values near the
        // bracket ends exercise the clamp).
        let (wf, hf) = (13u32, 8u32);
        let pxf = (wf * hf) as usize;
        let stride_s0 = (stride_scalar_bytes(u64::from(wf * hf)) / 4) as usize;
        let stride_r0 = (stride_rgb_bytes(u64::from(wf * hf)) / 4) as usize;
        let mut a0 = vec![0f32; n as usize * stride_s0];
        let mut l0 = vec![0f32; n as usize * stride_r0];
        for i in 0..n as usize {
            let av = rng
                .fill(pxf)
                .into_iter()
                .map(|v| v * 0.4 + 0.45)
                .collect::<Vec<_>>();
            a0[i * stride_s0..i * stride_s0 + pxf].copy_from_slice(&av);
            let lv = rng.fill(pxf * 3);
            l0[i * stride_r0..i * stride_r0 + pxf * 3].copy_from_slice(&lv);
        }
        let up_b1 = rng.fill(pxf * 3);
        let mut coverage = vec![0f32; pxf];
        for (p, c) in coverage.iter_mut().enumerate() {
            *c = if p % 5 == 0 { 0.0 } else { 1.0 };
        }
        let got = golden_run(
            &blender,
            Kernel::Finish,
            FusionParams {
                dst_w: wf,
                dst_h: hf,
                n_images: n,
                stride_rgb: stride_r0 as u32,
                stride_scalar: stride_s0 as u32,
                ..Default::default()
            },
            &[
                (1, a0.clone()),
                (2, l0.clone()),
                (3, up_b1.clone()),
                (4, coverage.clone()),
            ],
            5,
            &[],
            pxf * 3,
        )?;
        let want = mirror_finish(
            &a0, &l0, &up_b1, &coverage, n as usize, pxf, stride_s0, stride_r0,
        );
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "fusion_finish diff {d} > {KERNEL_BAR}");
        eprintln!(
            "gpu fusion kernel goldens: all kernels <= {KERNEL_BAR} \
             (largest measured residual this run: reduce {d_reduce}, expand {d_expand}, \
             alpha {d_alpha}, coarse {d_coarse}, band1 {d_band1}, finish {d})",
        );
        Ok(())
    }

    /// Full-tile golden: `blend_tile_prepared` vs the complete CPU-operator
    /// f64 mirror, across the load-bearing configurations (scores on/off,
    /// feather on/off, hole tile, degenerate 1x1, odd sizes, 2–4 images),
    /// plus run-to-run byte determinism including a different-shape tile in
    /// between (state-pollution check on the reused capacity buffers).
    pub fn gpu_fusion_tile_matches_f64_mirror_and_is_deterministic() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

        let (mut rng, w, h, n) = (Lcg(0xDEADBEEF), 37u32, 23u32, 3usize);
        let px0 = (w * h) as usize;
        let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
        let weight_tiles: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                let mut t = rng.fill(px0);
                if i == 0 {
                    for (p, v) in t.iter_mut().enumerate() {
                        if p % 4 == 0 {
                            *v = 0.0;
                        } else if p % 11 == 0 {
                            *v = -1.0;
                        }
                    }
                }
                t
            })
            .collect();
        let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();

        let inputs = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
            feather_radius: 0,
            validity_tiles: None,
        };
        blender.ensure_capacity(n, w, h)?;
        let gpu_out = blender.blend_tile_prepared(&inputs)?;
        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs));
        let d = max_abs_diff(&gpu_out, &want);
        let mut d_tile_worst = d;
        assert!(
            d <= KERNEL_BAR,
            "gpu fusion tile vs f64 mirror: {d} > {KERNEL_BAR}"
        );

        // No-scores path (alpha = normalized softened weights).
        let inputs_nos = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: None,
            feather_radius: 0,
            validity_tiles: None,
        };
        let got = blender.blend_tile_prepared(&inputs_nos)?;
        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_nos));
        let d = max_abs_diff(&got, &want);
        assert!(
            d <= KERNEL_BAR,
            "gpu fusion tile (no scores): {d} > {KERNEL_BAR}"
        );
        d_tile_worst = d_tile_worst.max(d);

        // Feathered path (device-side soften vs the CPU f64 box blur).
        let inputs_feather = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
            feather_radius: 2,
            validity_tiles: None,
        };
        let got = blender.blend_tile_prepared(&inputs_feather)?;
        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_feather));
        let d = max_abs_diff(&got, &want);
        assert!(
            d <= KERNEL_BAR,
            "gpu fusion tile (feather 2): {d} > {KERNEL_BAR}"
        );
        d_tile_worst = d_tile_worst.max(d);

        // Zero-coverage hole tile: every weight zero -> exact 0 output.
        let hole_weights: Vec<Vec<f32>> = (0..n).map(|_| vec![0.0f32; px0]).collect();
        let inputs_hole = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &hole_weights,
            score_tiles: Some(&score_tiles),
            feather_radius: 0,
            validity_tiles: None,
        };
        let got = blender.blend_tile_prepared(&inputs_hole)?;
        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_hole));
        let d = max_abs_diff(&got, &want);
        assert!(
            d <= KERNEL_BAR,
            "gpu fusion tile (hole): {d} > {KERNEL_BAR}"
        );
        d_tile_worst = d_tile_worst.max(d);
        assert!(
            got.iter().all(|&v| v == 0.0),
            "zero-coverage tile must fuse to exact 0"
        );

        // Degenerate 1x1 and odd-sized tiles on the reused capacity.
        let inputs_px = PreparedTileInputs {
            tile_w: 1,
            tile_h: 1,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
            feather_radius: 0,
            validity_tiles: None,
        };
        let got = blender.blend_tile_prepared(&inputs_px)?;
        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs_px));
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "gpu fusion 1x1 tile: {d} > {KERNEL_BAR}");
        d_tile_worst = d_tile_worst.max(d);

        let (mut rng3, w3, h3) = (Lcg(0x31337), 29u32, 15u32);
        let px3 = (w3 * h3) as usize;
        let image_tiles3: Vec<Vec<f32>> = (0..n).map(|_| rng3.fill(px3 * 3)).collect();
        let weight_tiles3: Vec<Vec<f32>> = (0..n).map(|_| rng3.fill(px3)).collect();
        let score_tiles3: Vec<Vec<f32>> = (0..n).map(|_| rng3.fill(px3)).collect();
        let inputs3 = PreparedTileInputs {
            tile_w: w3,
            tile_h: h3,
            image_tiles_rgb: &image_tiles3,
            weight_tiles: &weight_tiles3,
            score_tiles: Some(&score_tiles3),
            feather_radius: 1,
            validity_tiles: None,
        };
        let got = blender.blend_tile_prepared(&inputs3)?;
        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs3));
        let d = max_abs_diff(&got, &want);
        assert!(d <= KERNEL_BAR, "gpu fusion odd tile: {d} > {KERNEL_BAR}");
        d_tile_worst = d_tile_worst.max(d);

        // Multi-image sweep n = 2..4 (fresh capacity per count).
        for n2 in 2..=4usize {
            let (mut rng4, w4, h4) = (Lcg(0x5EED00 + n2 as u64), 19u32, 13u32);
            let px4 = (w4 * h4) as usize;
            let tiles: Vec<Vec<f32>> = (0..n2).map(|_| rng4.fill(px4 * 3)).collect();
            let wts: Vec<Vec<f32>> = (0..n2).map(|_| rng4.fill(px4)).collect();
            let scs: Vec<Vec<f32>> = (0..n2).map(|_| rng4.fill(px4)).collect();
            let inputs4 = PreparedTileInputs {
                tile_w: w4,
                tile_h: h4,
                image_tiles_rgb: &tiles,
                weight_tiles: &wts,
                score_tiles: Some(&scs),
                feather_radius: 0,
                validity_tiles: None,
            };
            blender.ensure_capacity(n2, w4, h4)?;
            let got = blender.blend_tile_prepared(&inputs4)?;
            let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs4));
            let d = max_abs_diff(&got, &want);
            assert!(d <= KERNEL_BAR, "gpu fusion n={n2}: {d} > {KERNEL_BAR}");
            d_tile_worst = d_tile_worst.max(d);
        }
        blender.ensure_capacity(n, w, h)?;

        // Determinism: same tile after shape churn must be byte-identical.
        let run1 = blender.blend_tile_prepared(&inputs)?;
        let _ = blender.blend_tile_prepared(&inputs_px)?;
        let _ = blender.blend_tile_prepared(&inputs3)?;
        let (mut rng2, w2, h2) = (Lcg(0xABCDEF), 24u32, 31u32);
        let px2 = (w2 * h2) as usize;
        let image_tiles2: Vec<Vec<f32>> = (0..n).map(|_| rng2.fill(px2 * 3)).collect();
        let weight_tiles2: Vec<Vec<f32>> = (0..n).map(|_| rng2.fill(px2)).collect();
        let score_tiles2: Vec<Vec<f32>> = (0..n).map(|_| rng2.fill(px2)).collect();
        let inputs2 = PreparedTileInputs {
            tile_w: w2,
            tile_h: h2,
            image_tiles_rgb: &image_tiles2,
            weight_tiles: &weight_tiles2,
            score_tiles: Some(&score_tiles2),
            feather_radius: 0,
            validity_tiles: None,
        };
        let _ = blender.blend_tile_prepared(&inputs2)?;
        let run2 = blender.blend_tile_prepared(&inputs)?;
        assert_eq!(
            bytemuck::cast_slice::<f32, u8>(&run1),
            bytemuck::cast_slice::<f32, u8>(&run2),
            "gpu fusion must be run-to-run byte-deterministic"
        );
        eprintln!(
            "gpu fusion tile golden: all configurations <= {KERNEL_BAR}              (worst measured residual vs the f64 mirror: {d_tile_worst})"
        );
        Ok(())
    }

    /// Shorter-than-n validity set: the CPU clips PER IMAGE
    /// (`softened_weights` uses `validity_tiles.and_then(|v| v.get(i))` — a
    /// missing image is fully valid). The OLD GPU dropped the whole set when
    /// `v.len() < n`, skipping the clip for EVERY image; this gate pins the
    /// per-image behavior and fails against that dropped-set behavior (the
    /// fixture's clipped-vs-unclipped separation is asserted to exceed the
    /// kernel bar, so the old behavior cannot slip under it).
    pub fn gpu_fusion_prepared_short_validity_set_clips_per_image() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

        let (mut rng, w, h, n) = (Lcg(0xF00D), 37u32, 23u32, 3usize);
        let px0 = (w * h) as usize;
        let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
        let weight_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
        let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
        // Validity for images 0 and 1 ONLY (the set is shorter than n); a
        // sparse 0/1 pattern so the soften clip bites across each plate.
        let validity: Vec<Vec<u8>> = (0..2)
            .map(|i| {
                (0..px0)
                    .map(|p| if (p / 7 + i) % 3 == 0 { 0u8 } else { 1u8 })
                    .collect()
            })
            .collect();

        let inputs = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
            feather_radius: 2,
            validity_tiles: Some(&validity),
        };
        blender.ensure_capacity(n, w, h)?;
        let got = blender.blend_tile_prepared(&inputs)?;

        let want = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs));
        let d = max_abs_diff(&got, &want);
        assert!(
            d <= KERNEL_BAR,
            "short validity set: gpu vs per-image-clipped mirror {d} > {KERNEL_BAR}"
        );

        // Anti-vacuous: validity=None is what the old dropped-set behavior
        // effectively computed. The fixture must separate the two mirrors
        // beyond the bar, else this gate could not detect the regression.
        let unclipped = mirror_fusion_tile(&MirrorInputs {
            validity_tiles: None,
            ..MirrorInputs::from_prepared(&inputs)
        });
        let d_disc = max_abs_diff(&want, &unclipped);
        assert!(
            d_disc > KERNEL_BAR,
            "fixture does not discriminate: clipped vs unclipped diff {d_disc} <= {KERNEL_BAR}"
        );
        Ok(())
    }

    #[test]
    fn gpu_fusion_prepared_short_validity_set_gate() {
        let res = gpu_fusion_prepared_short_validity_set_clips_per_image();
        if let Err(e) = res {
            let msg = format!("{e:#}");
            if msg.contains("no wgpu adapter available") || msg.contains("request_device failed") {
                eprintln!("skipping gpu test: {msg}");
                return;
            }
            panic!("gpu fusion short-validity gate failed: {msg}");
        }
    }

    /// Anti-vacuous: prove the 1e-3 gate actually discriminates. The GPU
    /// output must sit within the bar of the correct CPU-operator mirror,
    /// and clearly OUTSIDE the bar of (a) the seam-multiband operator's
    /// output on the same inputs (the wrong operator — exactly what the old
    /// refusal existed to prevent) and (b) a gamma-perturbed mirror
    /// (gamma x 1.02) — proving the pinned coarse band is actually
    /// exercised.
    pub fn gpu_fusion_anti_vacuous_gate() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

        let (mut rng, w, h, n) = (Lcg(0xC0FFEE), 41u32, 27u32, 3usize);
        let px0 = (w * h) as usize;
        // High-frequency fixture + asymmetric scores: the pyramid structure
        // and the coarse band must both matter.
        let image_tiles: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                (0..px0 * 3)
                    .map(|p| {
                        let hf = if (p / 3 + i) % 2 == 0 { 0.45 } else { 0.05 };
                        (hf + rng.next_f32() * 0.1).clamp(0.0, 1.0)
                    })
                    .collect()
            })
            .collect();
        let weight_tiles: Vec<Vec<f32>> = (0..n)
            .map(|i| {
                (0..px0)
                    .map(|p| {
                        let base = if (p + i) % 4 == 0 { 0.0 } else { 0.9 };
                        (base + rng.next_f32() * 0.2).clamp(0.0, 1.0)
                    })
                    .collect()
            })
            .collect();
        let score_tiles: Vec<Vec<f32>> = (0..n)
            .map(|_| (0..px0).map(|p| ((p % 7) as f32 / 6.0).max(0.05)).collect())
            .collect();
        let inputs = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
            feather_radius: 0,
            validity_tiles: None,
        };
        blender.ensure_capacity(n, w, h)?;
        let gpu_out = blender.blend_tile_prepared(&inputs)?;

        let correct = mirror_fusion_tile(&MirrorInputs::from_prepared(&inputs));
        let d_correct = max_abs_diff(&gpu_out, &correct);
        assert!(
            d_correct <= KERNEL_BAR,
            "correct mirror outside bar: {d_correct} > {KERNEL_BAR}"
        );

        // (a) The seam-multiband operator on the same inputs (feather 0 so
        // both operators see identical raw weights): a fusion render routed
        // through the WRONG operator must exceed the bar loudly.
        let mb_inputs = BlendTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
        };
        let wrong_operator = crate::blend::tests::mirror_multiband_tile(&mb_inputs, 3, 1.0);
        let d_wrong = max_abs_diff(&gpu_out, &wrong_operator);
        assert!(
            d_wrong > KERNEL_BAR * 2.0,
            "seam-multiband output indistinguishable from the pinned fusion operator \
             ({d_wrong}) — gate would be vacuous"
        );

        // (b) Gamma-perturbed mirror (gamma x 1.02): the pinned coarse-band
        // constants must actually be exercised.
        let perturbed = mirror_fusion_tile(
            &MirrorInputs::from_prepared(&inputs).with_gamma(f64::from(GAMMA2) * 1.02),
        );
        let d_gamma = max_abs_diff(&gpu_out, &perturbed);
        assert!(
            d_gamma > KERNEL_BAR * 2.0,
            "gamma-perturbed mirror indistinguishable from the pinned operator \
             ({d_gamma}) — gate would be vacuous"
        );
        eprintln!(
            "gpu fusion anti-vacuous: correct {d_correct:.2e} | wrong operator {d_wrong:.3e} | \
             gamma x1.02 {d_gamma:.3e} (bar {KERNEL_BAR})"
        );
        Ok(())
    }

    /// Perf smoke (blender level): GPU tile vs the CPU-mirror pipeline on a
    /// representative desktop work tile. The authoritative CPU-vs-GPU
    /// measurement (real render loop) lives in
    /// `aurastitch-core/tests/gpu_parity.rs`; this one keeps a same-build
    /// sanity ratio and prints both timings.
    pub fn gpu_fusion_tile_perf_smoke() -> anyhow::Result<()> {
        let (device, queue) = test_device()?;
        let mut blender = GpuFusionMultiResBlender::new(device, queue)?;

        let (mut rng, w, h, n) = (Lcg(0x5EED), 512u32, 512u32, 4usize);
        let px0 = (w * h) as usize;
        let image_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0 * 3)).collect();
        let weight_tiles: Vec<Vec<f32>> = (0..n)
            .map(|_| {
                (0..px0)
                    .map(|p| if p % 16 == 0 { 0.0 } else { 0.5 })
                    .collect()
            })
            .collect();
        let score_tiles: Vec<Vec<f32>> = (0..n).map(|_| rng.fill(px0)).collect();
        let inputs = PreparedTileInputs {
            tile_w: w,
            tile_h: h,
            image_tiles_rgb: &image_tiles,
            weight_tiles: &weight_tiles,
            score_tiles: Some(&score_tiles),
            feather_radius: 0,
            validity_tiles: None,
        };
        blender.ensure_capacity(n, w, h)?;

        // Warmup (pipeline/shader compilation caches).
        let _ = blender.blend_tile_prepared(&inputs)?;

        let gpu_started = std::time::Instant::now();
        for _ in 0..3 {
            let _ = blender.blend_tile_prepared(&inputs)?;
        }
        let gpu_elapsed = gpu_started.elapsed();

        let mirror_inputs = MirrorInputs::from_prepared(&inputs);
        let cpu_started = std::time::Instant::now();
        let _ = mirror_fusion_tile(&mirror_inputs);
        let _ = mirror_fusion_tile(&mirror_inputs);
        let _ = mirror_fusion_tile(&mirror_inputs);
        let cpu_elapsed = cpu_started.elapsed();

        println!(
            "gpu fusion perf smoke ({w}x{h} tile, {n} images, 3 bands): \
             gpu 3 tiles {:?} ({:?}/tile), cpu-mirror 3 tiles {:?} ({:?}/tile)",
            gpu_elapsed,
            gpu_elapsed / 3,
            cpu_elapsed,
            cpu_elapsed / 3,
        );
        // Smoke bound only: the GPU stage must not be a catastrophic
        // regression vs the CPU-mirror math on this host (real gate in core).
        assert!(
            gpu_elapsed.as_secs_f64() <= cpu_elapsed.as_secs_f64() * 3.0 + 0.5,
            "gpu fusion unexpectedly slow: gpu {gpu_elapsed:?} vs cpu-mirror {cpu_elapsed:?}"
        );
        Ok(())
    }
}
