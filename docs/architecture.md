# Architecture

This page first follows a photo through the program, then says where to look for
what, and then lists every crate.

## The way from photos to a panorama

```mermaid
flowchart LR
  A[Photos] --> B[Align]
  B --> C[(Project file)]
  C --> D[Exposure and vignetting]
  D --> E[Deghosting and seams]
  E --> F[Warp and blend, tile by tile]
  F --> G[Panorama]
```

1. **Read.** `input.rs` decodes the photos (RAW in `raw/`), `exif.rs` reads their
   metadata.
2. **Align.** `alignment/` finds corners in each photo, matches them between
   photos, and throws out matches that do not fit one camera movement. `ba/`
   (bundle adjustment) then solves for the direction and focal length of every
   photo at once. `panorama.rs` picks the projection and the crop.
3. **Save.** The result is a project file: the photos, all settings and the solved
   cameras. Everything after this point can run again without a new alignment.
4. **Even out the light.** `photometric/` measures exposure, white balance and dark
   corners where photos overlap.
5. **Choose which photo to show where.** `deghost/` finds places where something
   moved. `seam/` draws the borders between photos so that they go around those
   places and are hard to see.
6. **Render.** `final_render_quality/` works on one tile at a time, so that a large
   panorama does not have to fit in memory. For each tile, `render/` bends the
   photos into place and `blend/` joins them.
7. **Write.** `export/` writes the file with its colour profile and metadata.

All of these folders are in `crates/aurastitch-core/src/`.

Steps 4 to 7 run through `crates/aurastitch-pipeline`, which stores the result of
each stage and only repeats the ones whose input changed. The command line tool,
the desktop app and the batch runner all use this pipeline.

Two rules shape the code:

- **The same input gives the same picture.** Random sampling uses fixed
  seeds, and the result does not depend on the tile size.
- **The CPU result is the reference.** The GPU only makes some stages faster, and
  each stage falls back to the CPU.

The reasons behind larger choices are in [DECISIONS.md](../DECISIONS.md). Read
ADR-0001 to ADR-0005 before you work on alignment.

## Where to look

| You want to change | Start in |
| --- | --- |
| Matching and solving | `crates/aurastitch-core/src/alignment/`, `ba/` |
| Seams, ghosts | `crates/aurastitch-core/src/seam/`, `deghost/` |
| Exposure, white balance, vignetting | `crates/aurastitch-core/src/photometric/` |
| Blending | `crates/aurastitch-core/src/blend/` |
| File formats | `crates/aurastitch-core/src/export/`, `input.rs`, `raw/` |
| A project setting | `crates/aurastitch-project/src/`, and its cache key in `crates/aurastitch-pipeline/src/cache_keys.rs` |
| A command or an option | `crates/aurastitch-cli/src/args/` and the `*_cmd.rs` file of the command |
| The interface | `crates/aurastitch-tauri/src/` |
| What the interface calls | `crates/aurastitch-tauri/src-tauri/src/commands/` |
| A translation | `crates/aurastitch-tauri/src/i18n/locales/`, see `LOCALIZATION.md` in the app folder |
| Test pictures | `crates/aurastitch-tests/` |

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
  `final_render_quality/` (CLI selects via `--final-render-profile baseline|quality`)

Bundle adjustment goes through the `BundleAdjuster` trait
(`BaBackend::InProcess | Noop | ExternalProcess { cmd, timeout_ms }`); the
`aurastitch-ba-proto` binary is a protocol echo implementation for tests/fixtures,
keeping a stable boundary for a future Ceres-backed process.

## Quality render pipeline shape

`final_render_quality/` renders in tiles scheduled by
`render::RenderChunkSchedule` (built on `aurastitch-storage::vchunk::ChunkPlan`):
row-band chunks with halo-expanded work rects; per tile it samples sources, applies
vignetting/gain, computes seam/feather weights, and blends via
`blend::FeatherBlender` or `blend::MultiBandBlender` (optional exposure-fusion
score channels; feather radius = weight softening radius). Seams come from
`seam::OptimumSeamFinder` with optional band-limited graph-cut refinement
(`SeamParams::mincut_band`, using `seam::graphcut::GridGraph`). Out-of-core scratch
files go through `aurastitch_storage::scratch::ScratchPool`.

## Older entry points that still work

Manual control points (`ControlPointsV1`), the approximate `allow_fisheye`
undistortion, and `hdr::merge_hdr_images` behind `--hdr-merge`.
