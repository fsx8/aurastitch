# Roadmap

What is planned, what is open, and what this project will not do. Finished
work is recorded in [DECISIONS.md](DECISIONS.md) and in the git history;
larger briefs live in [epics/](epics/README.md).

## Now

- **Sky brightness steps.** Where one frame clips the sky and the next
  resolves it just below white, a faint step stays (`real-library`). In strong
  brackets without seams or fusion, clipped midtones brighten the blend. Next
  to try: less blend weight for clipped samples where another frame resolves
  the place, and comparing the default blend with `gradient` across all sets.
  EMoR baking still scales clipped white by its own gains.
- **First release polish (macOS).** `0.1.0` for Apple silicon with Homebrew
  cask and formula. The app is signed ad hoc and not notarized
  (`docs/release/RELEASING.md`).
- **Camera RAW support.** Only DNG is read directly. Until native CR3, NEF,
  ARW and RAF decoding exists, explain clearly how to convert to DNG first.
- **Clearer first start and errors.** Sample photos in an empty window, and
  clearer guidance when photos fail to connect (which images, why, and what
  to try next).
- **Missing CLI error handling.** Missing input files in `validate` and
  `qtvr-convert` report `AS-INTERNAL` instead of `AS-IO-READ`.

## Next

### Image quality

- **Level.** Sets without gravity metadata are levelled from the solved
  cameras (ADR-0039). Two test sets still roll by 1 to 3 degrees.
- **Alignment along the seams** (ADR-0061). Steps larger than 48 units stay;
  such stretches should receive no bend at all. Vegetation is bent for little
  visible gain on some landscape sets. `export-layers` does not bend. No test
  covers bends together with masks, seam pins, out-of-core rendering,
  `gradient` blend, 16-bit or float output.
- **Seams that still cut objects.** Min-cut goes around most of them
  (ADR-0057). Remaining cases include sky behind a tree seen in only one frame
  and moving passers-by in a crowd scene.
- **Cut waves.** Moving water in coastal wave sets lies under 5 to 13 frames:
  revisit evidence and donor choice in the three-view analysis (ADR-0060).
- **Dark places beside clipped sky** can turn teal where frames do not line
  up. `limit_blend_shadow_undershoot` only runs for capture passes.
- **Known flaws in accepted corpus outputs:** exposure steps in clear sky and
  sand, a blotchy building front, and half-transparent or cut moving objects.
- **Exposure fusion of HDR blend planes** and untested parameter ranges of
  the fusion recipe need a reference to compare with.
- **Automatic lens calibration** needs tests on independent lenses before
  geometry defaults change.
- **EMoR response fit** stays opt-in: some TIFF sets lose local contrast
  (`epics/EMOR_FITTING.md`).

### Alignment

- No centre-shift (principal point) solve.
- The focal length prior ignores EXIF.
- The project pipeline's fresh solve refines the cameras but does not run the
  overlap-guided pair expansion of `align`.
- `align --template` ignores locked `k1`/`k2`, and the pipeline refinement
  ignores `optimize_distortion = false`.
- The radial prior does not grow with the number of points, and nothing checks
  that the fitted curve stays monotone up to the frame corner.
- Pair expansion accepts any error increase below 10 px.
- Two test sets moved away from the focal length found by another stitcher;
  determine which solution is right.
- Auto-level from gravity data is not confirmed on a real capture; none of the
  current test photos carries tilt data. Projects saved with a wrong level
  stay tilted until aligned again.
- The joint polish may break a locked rig when it also fits distortion (read
  in the code, not reproduced).
- The solvers report `converged: true` even when they use up their iterations.
- `compute_track_diagnostics_v2` drops rolling shutter, so its per-point
  errors can differ from the solver's own.
- Pinned images that are not the first ones are ignored by the normal solve.
- The "not a flat plane" warning compares an image with a mean that includes
  that image.
- A solution solved with straighten lines stays as it is after they are
  removed.

### Platforms and release

- **Linux packages.** AppImage, `.deb` and `.rpm` for x64 and ARM, plus a CLI
  tarball and clean-container startup tests.
- **Windows.** Run the full test suite on GitHub again and fix failures by
  area (paths, atomic file replacement, locks, process end). Windows has low
  priority: nobody develops on it. The last test run (2026-12-26) had 176
  failures; fixes since then have not run on Windows.
- **Atomic file replacement, lock contention and process death** are only
  tested on macOS.
- **Release trust.** Checksums for all systems and an SBOM with each release.
- **Batch.** Queue snapshots that lose their queue are kept forever; they need
  a way to be released.

### RAW and formats

- DNG layouts that no test covers: black level stored by position but read by
  colour, a CFA phase relative to the active area, truncated lossless-JPEG
  data that decodes as zeros without an error, embedded JPEG XL.
- Highlight recovery with a negative exposure offset.
- 16-bit PSD in the desktop Create panel; PSD from the headless engine; XMP
  for JP2 in desktop batch jobs; EXIF in EXR.
- Exposure-fusion boost controls for shadows and highlights.
- `export-ptgui`: exposure is not written, tangential and `k3` distortion are
  refused, and masks are written but were not checked in PTGui Pro.

### Caching and security

- Stereo export and exclude-mask suggestions never apply the EMoR stage.
- `checkpoint_job_key` ignores edits of external layers or the OCIO config
  between an interruption and the resume.
- Limit the expansion of compressed JPEG XL metadata boxes.
- The 512 MiB limit for TIFF inputs could rise with the announced-size check.
- Optional SHA-256 pin for adapter tools.
- Weekly fuzzing for file readers (TIFF, DNG, EXR, project files).

### Tests

- GPU tests return early and count as passed on a machine without a GPU, and
  so does the ffmpeg test without ffmpeg. `PANOBELLA_REQUIRE_GPU=1` makes the
  GPU tests fail instead.
- The GL parity check draws in software. On an Apple graphics chip 8 of its 45
  cases miss the limits (transverse and downward stereographic projections,
  and the edges of clipped areas; under 1 % of the pixels).
- GPU preview tools (`panobella-wgpu-preview blend` and `fisheye-to-equirect`)
  crash on Apple M1 adapters because the requested storage texture limit is
  too low.

### Desktop app

- Finish switching the new main window over after real-world testing, then
  remove the old window.
- Hooks and external tools: a panel to approve and revoke, and an audit log.
- Translate the colour-management warnings that come from the backend.
- Redact paths in the command line echo of the CLI.
- File and folder pickers instead of typed paths.
- Empty states and layouts for small windows.
- Accessibility pass (VoiceOver, contrast, text sizing) and more translations.
- Drive UI lint warnings down to zero.

## Later

### Product ideas

- Detect multiple panoramas in a single folder by time and overlap.
- Edge fill (stretching borders instead of cropping).
- External-editor integration ("Edit in Panobella") for Lightroom, darktable
  and RapidRAW.
- 360 degree finishing (straighten, tripod retouch, viewer metadata checks).
- Batch queue in the desktop app.
- Public test page tracking results, timing and memory across releases.
- Nightly or weekly test builds with their own settings folder.
- Opt-in update check (off until the user agrees).

### Speed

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

### Code and architecture

- Split `panobella-core` into smaller crates (`epics/CORE_SPLIT.md`).
- `kabsch_rotation` and `kabsch_rotation_weighted` are near copies, and so is
  the pose chaining in the two V1 solvers.
- Collapse long parameter lists of the render and SDK entry points into one
  typed input struct.
- Derive the cache keys from one typed stage input instead of hand-written
  key structs (`panobella-pipeline/src/cache_keys.rs`).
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

## Not planned

- Cloud service, accounts, tracking or advertising.
- A phone app.
- Generated picture content.
- A general photo editor.

Each would work against keeping Panobella simple: photos in, panorama out.
