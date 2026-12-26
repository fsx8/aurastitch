# Open work

What is not done yet. Finished work is described in `DECISIONS.md` and in the
git history; larger pieces have a brief in `epics/`.

## Image quality

- **Blown-out highlights turn grey.** An exposure gain (or tint) below one
  scales clipped white down, so a blown sky shows grey patches next to white
  ones (`real-library`, `real-lookout`). Clipped samples should stay white,
  with a smooth transition below the clip level, in every place that applies
  gains: quality warp, preview, GPU warp, seam costs, deghosting. RAW sources
  with highlight recovery have their own path (ADR-0046).
- **Level.** Sets without gravity metadata are levelled from the solved
  cameras (ADR-0039). Two corpus sets still roll by 1 to 3 degrees.
- **Near and far objects in one overlap** (`dachterasse`). Where a near wall
  and a far street share an overlap, every seam across the wall shows a step.
  Tried without success: other seam weights, a wider min-cut band, mesh
  warping, automatic deghosting, one owner per misaligned region. Next to
  try: warp the losing image toward the seam owner in a band around the final
  seam. It must stay independent of tile size and resume order.
- **Seams through objects seen in one frame only.** The seam can cut such an
  object in half. Try a cost for cutting through a connected region of
  disagreement. The min-cut also refines only the first 64 label pairs
  (`seam/optimum.rs`).
- **Known flaws in accepted corpus outputs** (`known_flaws` in
  `corpus/manifest.json`): exposure steps in clear sky and sand, a blotchy
  building front, half-transparent or cut moving objects.
- **Exposure fusion of HDR blend planes** and the untested parameter ranges of
  the fusion recipe need a reference to compare with.
- **Automatic lens calibration** needs tests on independent lenses before
  geometry defaults change.
- **EMoR response fit** stays opt-in: some TIFF sets lose local contrast
  (`epics/EMOR_FITTING.md`).

## Alignment

- No centre-shift (principal point) solve.
- The focal length prior ignores EXIF.
- The project pipeline's fresh solve refines the cameras but does not run the
  overlap-guided pair expansion of `align`.
- `align --template` ignores locked `k1`/`k2`, and the pipeline refinement
  ignores `optimize_distortion = false`.
- The radial prior does not grow with the number of points, and nothing checks
  that the fitted curve stays monotone up to the frame corner.
- Pair expansion accepts any error increase below 10 px.
- Two sets moved away from the focal length other programs find
  (`dachterasse`, `vv-024`); find out which solution is right.

## RAW and formats

- DNG layouts that no test covers: black level stored by position but read by
  colour, a CFA phase relative to the active area, truncated lossless-JPEG
  data that decodes as zeros without an error, embedded JPEG XL.
- Highlight recovery with a negative exposure offset.
- 16-bit PSD in the desktop Create panel; PSD from the headless engine; XMP
  for JP2 in desktop batch jobs; EXIF in EXR.
- Exposure-fusion boost controls for shadows and highlights.
- `export-ptgui`: exposure is not written, tangential and `k3` distortion are
  refused, and masks are written but were not checked in PTGui Pro.

## Speed

- A work tile allocates buffers for images it never samples.
- The capture-pass blend samples every image over the whole tile.
- The wide filters of the RAW view could run at reduced resolution (output
  would change slightly).
- Preview: measure cancellation and refinement of the affected region before
  changing the scheduling.
- GPU: out-of-core spill, planar mosaics and 32-bit float warps run on the
  CPU.

Compare stitch with stitch and align with align, at the same output size, on a
quiet machine, with cold caches.

## Platforms and release

- Windows and Linux: atomic file replacement, lock contention and process
  death are only tested on macOS.
- Windows has low priority: nobody develops on it. The last test run there
  (2026-12-26) had 176 failures; the fixes since then have not run on Windows.
- Signing, notarization and the updater have not been used in production.
- Batch: queue snapshots that lose their queue are kept forever; they need a
  way to be released.
- CI: the sharded workflow has only run in part. Run `scope=all` once the
  repository is public, then turn the weekly timers back on.

## Code

- Split `aurastitch-core` into smaller crates (`epics/CORE_SPLIT.md`), and
  split `ba.rs` and `aurastitch-project/src/lib.rs`.
- Collapse long parameter lists of the render and SDK entry points into one
  typed input struct.
- Derive the cache keys from one typed stage input instead of hand-written key
  structs (`aurastitch-pipeline/src/cache_keys.rs`).
- The projection maths exists three times (Rust, TypeScript, WGSL/GLSL). Use
  one source or shared golden tables.
- Derive the shapes of the browser mock from the Rust types.
- At the next schema version: unify the two `FeatureDetector` enums, rename
  one of the two `excluded_images` fields, and make `orb_rust` the library
  default.
- Validate the project at every mutation and replay edits, undo and autosave
  deterministically in tests.
- Audit the crates that still use `unsafe`.
- Use typed paths beyond the cache and pipeline crates.
- Bundle adjustment: fewer allocations in the hot loop, a joint lens and pose
  search, and sub-grid focal precision.
- Preview renderer: float precision of the ray generation in the shaders.

## Desktop app

- Hooks and external tools: a panel to approve and revoke, and an audit log.
- Translate the colour-management warnings that come from the backend.
- Redact paths in the command line echo of the CLI.
- File and folder pickers instead of typed paths.
- Empty states and layouts for small windows.
