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

mod encode;
mod layout;
mod setup;
#[cfg(test)]
pub mod tests;

use crate::blend::{read_back, PreparedTileInputs};
use crate::shaders;
use layout::*;
use wgpu::util::DeviceExt as _;

pub use setup::GpuFusionMultiResBlender;
