# Architecture

This document captures the implemented crate boundaries and the core pipeline shape.
Open epic briefs are in `epics/`.

## Crates

Core stitching:

- `crates/aurastitch-core`: stitching engine (alignment, bundle adjustment, warp, seam,
  blend, photometric, HDR, color, export) — CPU reference path with an optional `gpu`
  (WGPU compute acceleration) feature. Also hosts the
  `aurastitch-ba-proto` example binary (external bundle-adjuster protocol).
- `crates/aurastitch-gpu`: WGPU compute kernels (acceleration only; CPU remains
  reference): warp (pinhole + equidistant fisheye), multiband blend, fill/tonemap/
  dither pixel stages, fused sRGB encode, and the measured-not-wired `deghost_bias`
  library — each quality-render stage carries per-stage telemetry + CPU fallback.
- `crates/aurastitch-wgpu-plugin`, `crates/aurastitch-wgpu-preview`: GPU preview utilities.

Projects, interop, data:

- `crates/aurastitch-project`: project schema + migrations, lens/camera databases,
  templates, review/support bundles, managed config.
- `crates/aurastitch-roundtrip`: layered round-trip manifests + Photoshop bridge.
- `crates/aurastitch-paths`: type-level path-provenance policy shared across
  crates (`ProvenancePath<P>` + `AutoDeletableMarker`); used by cache/pipeline
  and the Tauri IPC intake.
- `crates/aurastitch-storage`: disk-backed tile/scratch primitives (out-of-core):
  tile stores, `scratch` file pool, `vchunk` virtual chunk descriptors.
- `crates/aurastitch-cache`: on-disk cache store + stats/pruning.

Orchestration and entrypoints:

- `crates/aurastitch-pipeline`: cached preview + final render orchestration
  (invalidation, checkpoints, preflight, support bundles).
- `crates/aurastitch-engine`: headless engine/daemon entrypoints.
- `crates/aurastitch-batch`: batch runner, queue, watch folders.
- `crates/aurastitch-cli`: CLI entry point + project/cache/batch/export utilities
  (includes web viewer assets).
- `crates/aurastitch-tauri`: React UI + Tauri v2 backend (`src-tauri/`).
- `crates/aurastitch-preview`: preview scheduler (headless).

Extensibility and outputs:

- `crates/aurastitch-plugins`: plugin interfaces/registry hooks.
- `crates/aurastitch-diagnostics`: diagnostic artifacts (reports, overlays, support bundles).
- `crates/aurastitch-metrics`: metrics schemas/helpers.
- `crates/aurastitch-sdk`: stable Rust SDK; `crates/aurastitch-cabi`: C ABI;
  `crates/aurastitch-py`: Python bindings (maturin).

Quality and tooling:

- `crates/aurastitch-tests`: baseline-driven dataset runner + SSIM regression checks
  (datasets gated behind `AURASTITCH_RUN_DATASETS=1`).

## Backends

`aurastitch-core::stitch_images_mock_only(...)` is the deterministic mock compositor
(side-by-side, no detection/matching/BA/warping) for tests and placeholder previews —
it is NOT a real stitch and must not be presented as one. Real stitching is:

- the alignment pipeline: pure-Rust ORB detector + Rust bundle adjustment (single
  detector path; alternative detectors route through the `cpgen:*` adapters)
- final renders via the quality pipeline in `final_render_baseline.rs` /
  `final_render_quality.rs` (CLI selects via `--final-render-profile baseline|quality`)

Bundle adjustment goes through the `BundleAdjuster` trait
(`BaBackend::InProcess | Noop | ExternalProcess { cmd, timeout_ms }`); the
`aurastitch-ba-proto` binary is a protocol echo implementation for tests/fixtures,
keeping a stable boundary for a future Ceres-backed process.

## Quality render pipeline shape

`final_render_quality.rs` renders in tiles scheduled by
`render::RenderChunkSchedule` (built on `aurastitch-storage::vchunk::ChunkPlan`):
row-band chunks with halo-expanded work rects; per tile it samples sources, applies
vignetting/gain, computes seam/feather weights, and blends via
`blend::FeatherBlender` or `blend::MultiBandBlender` (optional exposure-fusion
score channels; feather radius = weight softening radius). Seams come from
`seam::OptimumSeamFinder` with optional band-limited graph-cut refinement
(`SeamParams::mincut_band`, using `seam::graphcut::GridGraph`). Out-of-core scratch
files go through `aurastitch_storage::scratch::ScratchPool`.

## Historic notes

Phase C surfaces (manual control points via `ControlPointsV1`, heuristic
`allow_fisheye` undistortion, `hdr::merge_hdr_images` for `--hdr-merge`) are still the
implemented behavior; later milestones (M1–M27) extend on top
of them.
