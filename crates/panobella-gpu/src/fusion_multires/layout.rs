//! Constants, uniform layout, kernel table and buffer slots shared by the passes.

/// Level-2 mean amplification γ — f32 mirror of core's
/// `FUSION_MULTIGRES_GAMMA2` (MUST-STAY-IN-SYNC; see the module doc).
pub(super) const GAMMA2: f32 = 1.313;

/// Level-2 weight-excursion factor s — f32 mirror of core's
/// `FUSION_MULTIGRES_S2` (MUST-STAY-IN-SYNC; see the module doc).
pub(super) const S2: f32 = 0.347;

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub(super) struct FusionParams {
    // ---- prefix layout-identical to `blend.rs`'s BlendParams (the reused
    // ---- blend-module soften kernels read these offsets) ----
    pub(super) src_w: u32,
    pub(super) src_h: u32,
    pub(super) dst_w: u32,
    pub(super) dst_h: u32,
    /// Unused by the fusion kernels (kept for the blend Params prefix
    /// layout).
    pub(super) px: u32,
    pub(super) n_images: u32,
    pub(super) has_scores: u32,
    /// Per-image stride of multi-image rgb buffers, in f32 elements.
    pub(super) stride_rgb: u32,
    /// Per-image stride of multi-image scalar buffers, in f32 elements.
    pub(super) stride_scalar: u32,
    /// Feather-soften radius, consumed by the reused blend-module soften
    /// entry points only.
    pub(super) radius: u32,
    // ---- fusion extension ----
    /// Level-2 mean amplification γ ([`GAMMA2`]).
    pub(super) gamma: f32,
    /// Level-2 excursion factor s ([`S2`]).
    pub(super) s: f32,
}

unsafe impl bytemuck::Zeroable for FusionParams {}
unsafe impl bytemuck::Pod for FusionParams {}

/// Uniform arena slot stride; every adapter's `min_uniform_buffer_offset_alignment`
/// is <= 256 (same convention as blend.rs).
pub(super) const UNIFORM_SLOT: u64 = 256;
/// Storage binding offsets are validated against
/// `min_storage_buffer_offset_alignment` (256 by default and on Metal); all
/// per-image slice strides are padded to this (same convention as blend.rs).
pub(super) const BINDING_ALIGN: u64 = 256;
pub(super) const WORKGROUP: u32 = 16;

fn align_up(v: u64, align: u64) -> u64 {
    v.div_ceil(align) * align
}

/// Padded byte stride of one image slice in a packed rgb buffer.
pub(super) fn stride_rgb_bytes(px: u64) -> u64 {
    align_up(px * 12, BINDING_ALIGN)
}

/// Padded byte stride of one image slice in a scalar buffer.
pub(super) fn stride_scalar_bytes(px: u64) -> u64 {
    align_up(px * 4, BINDING_ALIGN)
}

/// The pinned pyramid is FIXED at exactly 3 bands: two UNCONDITIONAL
/// `div_ceil(2)` reduces — unlike `blend::pyramid_level_dims`, there is no
/// early stop at 1x1 (a 1x1 tile stays 1x1 at every level; the true-reflection
/// reduce degenerates to the single pixel).
pub(super) fn fusion_level_dims(w: u32, h: u32) -> [(u32, u32); 3] {
    let w1 = w.div_ceil(2);
    let h1 = h.div_ceil(2);
    let w2 = w1.div_ceil(2);
    let h2 = h1.div_ceil(2);
    [(w, h), (w1, h1), (w2, h2)]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kernel {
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
pub(super) fn kernel_bgl(k: Kernel) -> usize {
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

pub(super) const fn kernel_entry(k: Kernel) -> &'static str {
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
pub(super) const SLOT_SOFTEN_X: u64 = 0;
pub(super) const SLOT_SOFTEN_Y: u64 = 1;
pub(super) const SLOT_ALPHA: u64 = 2;
/// Validity clip after the soften pair (coverage convention; dispatched only
/// when validity planes were uploaded and a feather radius is active).
pub(super) const fn slot_validity(n: usize) -> u64 {
    slot_finish(n) + 1
}
pub(super) const fn image_slot_base(i: usize) -> u64 {
    3 + i as u64 * 16
}
pub(super) const fn slot_up_m2_base(n: usize) -> u64 {
    3 + n as u64 * 16
}
pub(super) const fn slot_up_b1_base(n: usize) -> u64 {
    slot_up_m2_base(n) + 2
}
pub(super) const fn slot_coarse(n: usize) -> u64 {
    slot_up_b1_base(n) + 2
}
pub(super) const fn slot_band1(n: usize) -> u64 {
    slot_coarse(n) + 1
}
pub(super) const fn slot_finish(n: usize) -> u64 {
    slot_coarse(n) + 2
}
pub(super) const fn slot_count(n: usize) -> u64 {
    slot_finish(n) + 2
}
